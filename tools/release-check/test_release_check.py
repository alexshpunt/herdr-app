import hashlib
import importlib.util
import io
import json
import sys
import tarfile
from typing import Any
import zipfile
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('release_check', Path(__file__).with_name('release-check.py'))
assert spec and spec.loader
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseCheckTests(unittest.TestCase):
    pair: dict[str, dict[str, Any]] = {}
    master: str = ''
    pushes: list[str] = []

    def setUp(self):
        hashes = {'windows-x86_64': '1' * 64, 'linux-x86_64': '2' * 64}
        self.pair = {'core': {'sha': 'c' * 40, 'source': {'kind': 'release', 'tag': 'fork-42-1', 'hashes': hashes}},
                     'app': {'sha': 'a' * 40, 'master': 'b' * 40, 'source': {'kind': 'ci', 'run': {'id': 2}}}}
        self.master = 'b' * 40
        self.pushes = []
        # No test may touch the real machine-wide ledger.
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.ledger = Path(tmp.name) / 'state/runs.jsonl'
        patcher = patch.object(release, 'LEDGER', self.ledger)
        patcher.start()
        self.addCleanup(patcher.stop)

    def commit(self, repo, ref):
        self.assertEqual(repo, release.APP)
        return self.master if ref == 'master' else 'e' * 40

    def run_command(self, *args, **kwargs):
        if 'push' in args:
            self.pushes.append(args[-2])
            self.master = self.pair['app']['sha']
        return ''

    def promote(self, **options):
        """A promotion where GitHub answers as the pair says. Returns what it pushed to."""
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, 'commit', side_effect=self.commit), \
             patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command), \
             patch.object(release, 'check_ci', return_value=self.pair['app']['source']['run']), \
             patch.object(release, 'published_release', return_value=options.pop('published', self.pair['core'])):
            release.promote(self.pair, Path(tmp), **options)
        return self.pushes

    def test_the_app_is_checked_with_the_published_core(self):
        core = self.pair['core']
        with patch.object(release, 'published_release', return_value=core) as published, \
             patch.object(release, 'commit', return_value='a' * 40), \
             patch.object(release, 'ancestor', return_value=True), \
             patch.object(release, 'check_ci', return_value={'id': 42}):
            pair = release.resolve_pair('a' * 40)
            self.assertEqual(pair['core'], core)
            self.assertEqual(pair['app']['source']['kind'], 'ci')
            published.assert_called_once_with(release.CORE, ('windows-x86_64', 'linux-x86_64'))
            with self.assertRaises(RuntimeError):
                release.resolve_pair('develop')

    def test_receipt_requires_release_identity_and_mode(self):
        plugins = 'f' * 40
        smoke = {'code': 0, 'scenario': 'smoke', 'app': {'commit': self.pair['app']['sha']}, 'core': {'commit': self.pair['core']['sha']}}
        good = {'app': self.pair['app']['sha'], 'core': self.pair['core']['sha'], 'sources': {k: v['source'] for k, v in self.pair.items()}, 'plugins': plugins, 'standSource': 'e' * 40, 'smoke': smoke}
        release.validate_receipt(good, self.pair, plugins)
        changed = {**good, 'sources': {'app': self.pair['app']['source'], 'core': {**self.pair['core']['source'], 'tag': 'other'}}}
        with self.assertRaises(RuntimeError):
            release.validate_receipt(changed, self.pair, plugins)

    def test_no_candidate_is_rejected(self):
        with patch.object(sys, 'argv', ['release-check', '--results', '/tmp/unused']), self.assertRaises(SystemExit) as exc:
            release.main()
        self.assertEqual(exc.exception.code, 2)

    def test_release_archive_staging_and_hash_verification(self):
        for target, binary, suffix in [('windows-x86_64', 'herdr-core.exe', '.zip'),
                                       ('linux-x86_64', 'herdr-core', '.tar.gz')]:
            data = io.BytesIO()
            if suffix == '.zip':
                with zipfile.ZipFile(data, 'w') as archive:
                    archive.writestr('folder/' + binary, b'executable')
            else:
                with tarfile.open(fileobj=data, mode='w:gz') as archive:
                    member = tarfile.TarInfo('folder/' + binary)
                    member.size = len(b'executable')
                    archive.addfile(member, io.BytesIO(b'executable'))
            raw = data.getvalue()
            hashes = {target: hashlib.sha256(raw).hexdigest()}
            source = {'kind': 'release', 'tag': 'fork-42-1', 'version': '1', 'hashes': hashes}
            entry = {'sha': 'c' * 40, 'source': source, 'urls': {target: 'https://example.test/a' + suffix}}
            with self.subTest(binary=binary), tempfile.TemporaryDirectory() as tmp, patch.object(release, 'download', return_value=raw):
                directory = release.release_build(entry, target, binary, Path(tmp))
                self.assertEqual((directory / binary).read_bytes(), b'executable')
                manifest = json.loads((directory / 'manifest.json').read_text())
                self.assertEqual(manifest['commit'], entry['sha'])
                self.assertEqual(manifest['release']['hashes'], source['hashes'])
                self.assertNotIn('run_id', manifest)
                hashes[target] = '0' * 64
                with self.assertRaises(RuntimeError):
                    release.release_build(entry, target, binary, Path(tmp))

    def test_only_the_app_is_promoted(self):
        self.assertEqual(self.promote(), [f'https://github.com/{release.APP}.git'])

    def test_a_promotion_is_refused_before_the_push(self):
        with self.assertRaisesRegex(RuntimeError, 'published Core changed'):
            self.promote(published={**self.pair['core'], 'sha': '0' * 40})
        self.master = 'f' * 40
        with self.assertRaisesRegex(RuntimeError, 'master changed'):
            self.promote()
        self.assertEqual(self.pushes, [])

    def test_missing_failed_and_mismatched_receipts_refused(self):
        plugins = 'f' * 40
        smoke = {'code': 0, 'scenario': 'smoke',
                 'app': {'commit': self.pair['app']['sha']},
                 'core': {'commit': self.pair['core']['sha']}}
        good = {'app': self.pair['app']['sha'], 'core': self.pair['core']['sha'],
                'plugins': plugins, 'standSource': 'e' * 40, 'sources': {k: v['source'] for k, v in self.pair.items()}, 'smoke': smoke}
        release.validate_receipt(good, self.pair, plugins)
        for bad in [None, {}, {**good, 'app': '0' * 40},
                    {**good, 'plugins': '0' * 40}, {**good, 'smoke': {**smoke, 'code': 1}},
                    {**good, 'smoke': {**smoke, 'core': {'commit': '0' * 40}}}]:
            with self.subTest(receipt=bad), self.assertRaises(RuntimeError):
                release.validate_receipt(bad, self.pair, plugins)

    def test_dry_run_pushes_nothing(self):
        self.assertEqual(self.promote(dry_run=True), [])

    def test_promotion_rechecks_exact_ci_before_the_push(self):
        app = self.pair['app']
        app['source']['run']['url'] = 'https://example.test/2'
        for reuse in (False, True):
            for status, conclusion in [('completed', 'failure'), ('in_progress', None), ('completed', 'success')]:
                run = {'id': 2, 'head_sha': app['sha'], 'event': 'push', 'workflow_id': 12,
                       'status': status, 'conclusion': conclusion, 'html_url': 'https://example.test/2'}
                def api(endpoint):
                    if '/actions/workflows/ci.yml/runs?' in endpoint:
                        return {'workflow_runs': [run]}
                    return {'id': 12} if endpoint.endswith('/actions/workflows/ci.yml') else run

                with self.subTest(reuse=reuse, status=status, conclusion=conclusion), \
                     tempfile.TemporaryDirectory() as tmp, patch.object(release, 'gh', side_effect=api), \
                     patch.object(release, 'commit', side_effect=self.commit), \
                     patch.object(release, 'published_release', return_value=self.pair['core']), \
                     patch.object(release, 'ancestor', return_value=True), \
                     patch.object(release, 'run', side_effect=self.run_command):
                    if conclusion == 'success':
                        release.promote(self.pair, Path(tmp), dry_run=True, reuse_receipt=reuse)
                    else:
                        with self.assertRaises(RuntimeError):
                            release.promote(self.pair, Path(tmp), reuse_receipt=reuse)
                    self.assertEqual(self.pushes, [])

    def test_receipt_reuses_exact_ci_run_despite_new_push(self):
        sha = 'a' * 40
        old = {'id': 5, 'head_sha': sha, 'event': 'push', 'workflow_id': 12,
               'status': 'completed', 'conclusion': 'success', 'html_url': 'https://example.test/5'}
        new = {**old, 'id': 6, 'status': 'in_progress', 'conclusion': None}
        def api(endpoint):
            if endpoint.endswith('/actions/workflows/ci.yml'):
                return {'id': 12}
            if endpoint.endswith('/actions/runs/5'):
                return old
            return {'workflow_runs': [old, new]}
        with patch.object(release, 'gh', side_effect=api):
            with self.assertRaises(RuntimeError):
                release.check_ci(release.APP, sha)
            self.assertEqual(release.check_ci(release.APP, sha, {'id': 5, 'url': old['html_url']}),
                             {'id': 5, 'url': old['html_url']})
            for change in ({'head_sha': 'b' * 40}, {'event': 'pull_request'},
                           {'workflow_id': 13}, {'conclusion': 'failure'}, {'status': 'in_progress'}):
                with self.subTest(change=change), patch.object(release, 'gh', side_effect=lambda endpoint: {'id': 12} if endpoint.endswith('/actions/workflows/ci.yml') else {**old, **change}):
                    with self.assertRaises(RuntimeError):
                        release.check_ci(release.APP, sha, {'id': 5, 'url': old['html_url']})

    def test_smoke_refuses_inherited_stereo_override(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict('os.environ', {'STAND_STEREO_REVISION': 'old-pin'}), \
             patch.object(release, 'fetch_build') as fetched:
            with self.assertRaisesRegex(RuntimeError, 'STAND_STEREO_REVISION'):
                release.smoke(self.pair, 'f' * 40, 'e' * 40, Path(tmp), Path(tmp), Path(tmp), Path(tmp))
            fetched.assert_not_called()

    def test_served_core_must_be_the_staged_core(self):
        with tempfile.TemporaryDirectory() as tmp:
            windows, linux = Path(tmp) / 'herdr-core.exe', Path(tmp) / 'herdr-core'
            windows.write_bytes(b'candidate windows')
            linux.write_bytes(b'candidate linux')
            digest = lambda data: hashlib.sha256(data).hexdigest()
            served = {'core': {'windows': {'sha256': digest(b'candidate windows')},
                               'linux': {'sha256': digest(b'candidate linux')}}}
            release.check_served_core(served, windows, linux)
            for side, replaced in [('windows', {'sha256': digest(b'latest release')}), ('linux', {}),
                                   ('windows', None)]:
                changed = {'core': {**served['core'], side: replaced}}
                with self.subTest(side=side, replaced=replaced), self.assertRaisesRegex(RuntimeError, f'{side} Core that served'):
                    release.check_served_core(changed, windows, linux)
            with self.assertRaisesRegex(RuntimeError, 'windows Core that served'):
                release.check_served_core({}, windows, linux)

    def records(self):
        return [json.loads(line) for line in self.ledger.read_text().splitlines()]

    def run_main(self, *extra, app='a' * 40, smoke_error=None):
        """One smoke run of main with everything but the gate and the ledger stubbed; returns (exit code, smoke mock)."""
        pair = {**self.pair, 'app': {**self.pair['app'], 'sha': app}}
        result = {'code': 0, 'scenario': 'smoke', 'app': {'commit': app}, 'core': {'commit': pair['core']['sha']}}
        def fake_smoke(pair, plugins, source, evidence, *rest):
            if smoke_error:
                raise smoke_error
            evidence.mkdir()
            return result
        with tempfile.TemporaryDirectory() as tmp:
            argv = ['release-check', '--app', app, '--results', str(Path(tmp) / 'evidence'), *extra]
            with patch.object(sys, 'argv', argv), patch.object(release, 'resolve_pair', return_value=pair), \
                 patch.object(release, 'commit', return_value='f' * 40), \
                 patch.object(release, 'run', return_value='e' * 40), \
                 patch.object(release, 'smoke', side_effect=fake_smoke) as smoke:
                return release.main(), smoke

    def test_every_run_appends_one_record(self):
        code, _ = self.run_main()
        self.assertEqual(code, 0)
        code, _ = self.run_main(app='9' * 40, smoke_error=RuntimeError('boom'))
        self.assertEqual(code, 1)
        first, second = self.records()
        self.assertEqual(first['check'], 'smoke')
        core = {key: self.pair['core']['source'][key] for key in ('tag', 'hashes')}
        self.assertEqual(first['identity'], {'app': 'a' * 40, 'core': core, 'plugins': 'f' * 40})
        self.assertEqual((first['result'], first['exit_code'], first['defect']), ('pass', 0, None))
        self.assertTrue(first['evidence'].endswith('/evidence'))
        self.assertRegex(first['time'], r'^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$')
        self.assertEqual((second['result'], second['exit_code'], second['identity']['app']), ('fail', 1, '9' * 40))

    def test_repeat_of_a_failed_run_is_refused_before_it_starts(self):
        code, _ = self.run_main(smoke_error=RuntimeError('boom'))
        self.assertEqual(code, 1)
        evidence = self.records()[0]['evidence']
        with patch.object(sys, 'stderr', new_callable=io.StringIO) as stderr:
            code, smoke = self.run_main()
        self.assertEqual(code, 1)
        smoke.assert_not_called()
        self.assertIn(evidence, stderr.getvalue())
        self.assertIn('--defect LPT-', stderr.getvalue())
        self.assertEqual(len(self.records()), 1)

    def test_release_manifest_may_keep_the_former_name_of_the_core(self):
        def published(manifest_repo):
            raw = json.dumps({'version': '1', 'targets': {'linux-x86_64': {
                'url': f'https://github.com/{manifest_repo}/releases/download/fork-1-1/core.tar.gz', 'sha256': '1' * 64}}}).encode()
            assets = [{'name': name, 'state': 'uploaded',
                       'browser_download_url': f'https://github.com/{release.CORE}/releases/download/fork-1-1/{name}'}
                      for name in ('manifest.json', 'core.tar.gz')]
            with patch.object(release, 'gh', return_value={'tag_name': 'fork-1-1', 'assets': assets}), \
                 patch.object(release, 'download', return_value=raw), patch.object(release, 'commit', return_value='c' * 40):
                return release.published_release(release.CORE, ('linux-x86_64',))

        for name in ('alexshpunt/herdr-core', release.CORE):
            with self.subTest(name=name):
                self.assertEqual(published(name)['source']['hashes'], {'linux-x86_64': '1' * 64})
        with self.assertRaisesRegex(RuntimeError, 'invalid linux-x86_64 release asset'):
            published('somebody/herdr-core')

    def test_a_pass_does_not_block_a_repeat(self):
        self.assertEqual(self.run_main()[0], 0)
        code, smoke = self.run_main()
        self.assertEqual(code, 0)
        smoke.assert_called_once()

    def test_defect_flag_lets_a_repeat_start_and_is_recorded(self):
        self.run_main(smoke_error=RuntimeError('boom'))
        code, smoke = self.run_main('--defect', 'LPT-2643')
        self.assertEqual(code, 0)
        smoke.assert_called_once()
        self.assertEqual(smoke.call_args.args[-1], 'LPT-2643')
        self.assertEqual([r['defect'] for r in self.records()], [None, 'LPT-2643'])

    def test_defect_must_be_an_issue_id(self):
        for bad in ['', 'lpt-1', 'LPT-', 'LPT-1x', 'ABC-3', 'LPT-1 ', '1']:
            with self.subTest(defect=bad), patch.object(sys, 'stderr', new_callable=io.StringIO), \
                 self.assertRaises(SystemExit) as exc:
                self.run_main('--defect', bad)
            self.assertEqual(exc.exception.code, 2)
        self.assertFalse(self.ledger.exists())

    def test_a_different_sha_of_any_side_starts_without_the_flag(self):
        self.run_main(smoke_error=RuntimeError('boom'))
        self.assertEqual(self.run_main(app='9' * 40)[0], 0)  # App fix
        identity = release.run_identity(self.pair, 'f' * 40)
        for side, value in [('core', {'tag': 't', 'hashes': {}}), ('plugins', '9' * 40)]:
            with self.subTest(side=side):
                release.refuse_repeat_failure({**identity, side: value}, None)
        with self.assertRaises(RuntimeError):
            release.refuse_repeat_failure(identity, None)

    def test_torn_ledger_line_does_not_disable_the_gate(self):
        self.run_main(smoke_error=RuntimeError('boom'))
        with self.ledger.open('a') as ledger:
            ledger.write('{"check": "smo\n')
        with self.assertRaisesRegex(RuntimeError, 'already failed'):
            release.refuse_repeat_failure(release.run_identity(self.pair, 'f' * 40), None)

    def test_promote_is_unaffected_by_a_failed_run(self):
        plugins = 'f' * 40
        identity = release.run_identity(self.pair, plugins)
        release.LEDGER.parent.mkdir(parents=True)
        release.record_run(identity, 'fail', '/evidence', None)
        smoke = {'code': 0, 'scenario': 'smoke', 'app': {'commit': 'a' * 40}, 'core': {'commit': 'c' * 40}}
        receipt = {'app': 'a' * 40, 'core': 'c' * 40, 'plugins': plugins, 'standSource': 'e' * 40,
                   'sources': {k: v['source'] for k, v in self.pair.items()}, 'smoke': smoke}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'receipt.json'
            path.write_text(json.dumps(receipt))
            argv = ['release-check', '--app', 'a' * 40, '--promote', '--receipt', str(path)]
            with patch.object(sys, 'argv', argv), patch.object(release, 'resolve_pair', return_value=self.pair), \
                 patch.object(release, 'run', return_value='e' * 40), patch.object(release, 'promote') as promote:
                self.assertEqual(release.main(), 0)
            promote.assert_called_once()
            # With a receipt the gate is not consulted, and --defect has nothing to apply to.
            with patch.object(sys, 'argv', [*argv, '--defect', 'LPT-1']), \
                 patch.object(sys, 'stderr', new_callable=io.StringIO), self.assertRaises(SystemExit):
                release.main()

    def test_smoke_passes_the_defect_on_to_native_check(self):
        for defect in ('LPT-7', None):
            commands = []
            def fake_run(*command, cwd=None):
                commands.append([str(x) for x in command])
                if any(x.endswith('native-check.mjs') for x in map(str, command)):
                    (evidence / 'stand').mkdir(parents=True)
                    (evidence / 'stand/result.json').write_text(json.dumps(
                        {'code': 0, 'scenario': 'smoke', 'app': {'commit': 'a' * 40}, 'core': {'commit': 'c' * 40,
                         'windows': {'sha256': hashlib.sha256(b'w').hexdigest()},
                         'linux': {'sha256': hashlib.sha256(b'l').hexdigest()}}}))
                return ''
            with self.subTest(defect=defect), tempfile.TemporaryDirectory() as tmp:
                tmp = Path(tmp)
                evidence = tmp / 'evidence'
                build = tmp / 'build'
                build.mkdir()
                (build / 'herdr-core.exe').write_bytes(b'w')
                (build / 'herdr-core').write_bytes(b'l')
                (build / 'herdr-app.exe').write_bytes(b'a')
                (tmp / 'work').mkdir()
                with patch.object(release, 'run', side_effect=fake_run), \
                     patch.object(release, 'fetch_build', return_value=build), \
                     patch.object(release, 'release_build', return_value=build), \
                     patch.object(release, 'artifact_args', return_value=[]):
                    release.smoke(self.pair, 'f' * 40, 'e' * 40, evidence, tmp / 'work', tmp, tmp, defect)
                native = next(c for c in commands if any(x.endswith('native-check.mjs') for x in c))
                if defect:
                    self.assertEqual(native[native.index('--defect') + 1], defect)
                else:
                    self.assertNotIn('--defect', native)

    def test_wrong_ci_or_pair_is_refused(self):
        runs = {'workflow_runs': [{'id': 5, 'head_sha': 'a' * 40, 'event': 'push',
                                    'status': 'completed', 'conclusion': 'failure'}]}
        with patch.object(release, 'gh', return_value=runs):
            with self.assertRaisesRegex(RuntimeError, 'CI completed/failure'):
                release.check_ci(release.APP, 'a' * 40)
        with patch.object(release, 'commit', return_value='a' * 40), \
             patch.object(release, 'ancestor', return_value=False), \
             patch.object(release, 'check_ci') as ci:
            with self.assertRaisesRegex(RuntimeError, 'not on develop'):
                release.resolve_pair('a' * 40)
            ci.assert_not_called()


if __name__ == '__main__':
    unittest.main()
