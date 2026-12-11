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
    masters: dict[str, str] = {}
    pushes: list[str] = []
    fail_app: bool = False

    def setUp(self):
        self.pair = {'core': {'sha': 'c' * 40, 'master': 'd' * 40, 'source': {'kind': 'ci', 'run': {'id': 1}}},
                     'app': {'sha': 'a' * 40, 'master': 'b' * 40, 'source': {'kind': 'ci', 'run': {'id': 2}}}}
        self.masters = {release.CORE: 'd' * 40, release.APP: 'b' * 40}
        self.pushes = []

    def commit(self, repo, ref):
        return self.masters[repo] if ref == 'master' else 'e' * 40

    def run_command(self, *args, **kwargs):
        if 'push' in args:
            repo = release.CORE if release.CORE in args[-2] else release.APP
            self.pushes.append(repo)
            if repo == release.APP and self.fail_app:
                raise RuntimeError('push rejected')
            self.masters[repo] = self.pair['core' if repo == release.CORE else 'app']['sha']
        return ''

    def test_baselines_and_candidates_are_distinct(self):
        baseline = {'sha': 'c' * 40, 'source': {'kind': 'release', 'tag': 'fork-42-1', 'hashes': {'windows-x86_64': '1' * 64, 'linux-x86_64': '2' * 64}}}
        with patch.object(release, 'published_release', return_value=baseline) as published, \
             patch.object(release, 'commit', return_value='a' * 40), \
             patch.object(release, 'ancestor', return_value=True), \
             patch.object(release, 'check_ci', return_value={'id': 42}):
            pair = release.resolve_pair('a' * 40, None)
            self.assertEqual(pair['core'], baseline)
            self.assertEqual(pair['app']['source']['kind'], 'ci')
            published.assert_called_once_with(release.CORE, ('windows-x86_64', 'linux-x86_64'))
            with self.assertRaises(RuntimeError):
                release.resolve_pair('develop', None)

    def test_receipt_requires_release_identity_and_mode(self):
        self.pair['core']['source'] = {'kind': 'release', 'tag': 'fork-42-1', 'hashes': {'windows-x86_64': '1' * 64, 'linux-x86_64': '2' * 64}}
        self.pair['app']['source'] = {'kind': 'ci', 'run': {'id': 5}}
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
                                       ('linux-x86_64', 'herdr-core', '.tar.gz'),
                                       ('windows-x86_64', 'herdr-app.exe', '.tar.gz')]:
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

    def test_baseline_is_not_promoted_and_change_is_refused(self):
        self.pair['core']['source'] = {'kind': 'release', 'tag': 'fork-42-1', 'hashes': {'windows-x86_64': '1' * 64}}
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, 'commit', side_effect=self.commit), \
             patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command), \
             patch.object(release, 'check_ci', side_effect=lambda repo, sha: self.pair['core' if repo == release.CORE else 'app']['source']['run']), \
             patch.object(release, 'published_release', return_value=self.pair['core']) as published:
            release.promote(self.pair, Path(tmp))
            self.assertEqual(self.pushes, [release.APP])
            published.return_value = {'sha': '0' * 40, 'source': self.pair['core']['source']}
            with self.assertRaises(RuntimeError):
                release.promote(self.pair, Path(tmp))
            self.assertEqual(self.pushes, [release.APP])

    def test_partial_failure_and_rerun(self):
        self.fail_app = True
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, 'commit', side_effect=self.commit), \
             patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command), \
             patch.object(release, 'check_ci', side_effect=lambda repo, sha: self.pair['core' if repo == release.CORE else 'app']['source']['run']):
            with self.assertRaisesRegex(RuntimeError, 'Core released at .*unknown outcome'):
                release.promote(self.pair, Path(tmp))
            self.assertEqual(self.pushes, [release.CORE, release.APP])
            self.pair['core']['master'] = self.masters[release.CORE]
            self.fail_app = False
            release.promote(self.pair, Path(tmp))
            self.assertEqual(self.pushes, [release.CORE, release.APP, release.APP])
            self.assertEqual(self.masters[release.APP], self.pair['app']['sha'])

    def test_refusal_precedes_any_push(self):
        self.fail_app = False
        self.masters[release.APP] = 'f' * 40
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, 'commit', side_effect=self.commit), \
             patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command), \
             patch.object(release, 'check_ci', side_effect=lambda repo, sha: self.pair['core' if repo == release.CORE else 'app']['source']['run']):
            with self.assertRaisesRegex(RuntimeError, 'master changed'):
                release.promote(self.pair, Path(tmp))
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

    def test_dry_run_checks_both_without_pushing(self):
        self.fail_app = False
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, 'commit', side_effect=self.commit), \
             patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command), \
             patch.object(release, 'check_ci', side_effect=lambda repo, sha: self.pair['core' if repo == release.CORE else 'app']['source']['run']):
            release.promote(self.pair, Path(tmp), dry_run=True)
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

    def test_partial_promotion_reruns_from_receipt_with_new_core_push_ci(self):
        plugins = 'f' * 40
        for name, run_id in [('core', 1), ('app', 2)]:
            self.pair[name]['source']['run']['url'] = f'https://example.test/{run_id}'
        self.masters[release.CORE] = self.pair['core']['sha']
        receipt = {'app': self.pair['app']['sha'], 'core': self.pair['core']['sha'],
                   'sources': {name: entry['source'] for name, entry in self.pair.items()},
                   'plugins': plugins, 'standSource': 'e' * 40,
                   'smoke': {'code': 0, 'scenario': 'smoke',
                             'app': {'commit': self.pair['app']['sha']},
                             'core': {'commit': self.pair['core']['sha']}}}
        def api(endpoint):
            name = 'core' if release.CORE in endpoint else 'app'
            entry = self.pair[name]
            run_id = entry['source']['run']['id']
            run = {'id': run_id, 'head_sha': entry['sha'], 'event': 'push', 'workflow_id': 12,
                   'status': 'completed', 'conclusion': 'success', 'html_url': f'https://example.test/{run_id}'}
            if '/actions/workflows/ci.yml/runs?' in endpoint:
                return {'workflow_runs': [run, {**run, 'id': 99, 'status': 'queued', 'conclusion': None}]}
            if endpoint.endswith('/actions/workflows/ci.yml'):
                return {'id': 12}
            return run
        def resolve_commit(repo, ref):
            if repo == release.PLUGINS:
                return '9' * 40  # main advanced after the checked partial release
            if ref == 'master':
                return self.masters[repo]
            return self.pair['core' if repo == release.CORE else 'app']['sha']
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'receipt.json'
            path.write_text(json.dumps(receipt))
            argv = ['release-check', '--app', receipt['app'], '--core', receipt['core'], '--promote', '--receipt', str(path)]
            with patch.object(sys, 'argv', argv), patch.object(release, 'gh', side_effect=api), \
                 patch.object(release, 'commit', side_effect=resolve_commit), \
                 patch.object(release, 'ancestor', return_value=True), patch.object(release, 'run', side_effect=self.run_command):
                self.fail_app = False
                self.assertEqual(release.main(), 0)
                self.assertEqual(self.pushes, [release.APP])
                with self.assertRaises(RuntimeError):
                    release.resolve_pair(receipt['app'], receipt['core'])

    def test_smoke_refuses_inherited_stereo_override(self):
        with tempfile.TemporaryDirectory() as tmp, patch.dict('os.environ', {'STAND_STEREO_REVISION': 'old-pin'}), \
             patch.object(release, 'staged_build') as staged:
            with self.assertRaisesRegex(RuntimeError, 'STAND_STEREO_REVISION'):
                release.smoke(self.pair, 'f' * 40, 'e' * 40, Path(tmp), Path(tmp), Path(tmp), Path(tmp))
            staged.assert_not_called()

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
                release.resolve_pair('a' * 40, None)
            ci.assert_not_called()


if __name__ == '__main__':
    unittest.main()
