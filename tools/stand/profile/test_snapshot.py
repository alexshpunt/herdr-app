import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import snapshot  # pyright: ignore[reportImplicitRelativeImport]


class SnapshotProfileTest(unittest.TestCase):
    def test_linux_profile_points_at_cached_platform_without_copying(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            names = snapshot.PACKAGES | {'pierdr-target', 'herdr-orchestration'}
            extensions = {name: base / 'cache' / name / ('a' * 40) for name in names}
            for name in snapshot.PACKAGES:
                platform = extensions[name] / 'linux'
                platform.mkdir(parents=True)
                (platform / 'package.json').write_text(json.dumps({'name': name, 'version': '1.0.0'}))
            pins = {'piVersion': '1.8.0', 'pierdrRevision': 'b' * 40, 'pierdrStereoRevision': 'd' * 40,
                    'extensions': {name: 'a' * 40 for name in snapshot.PACKAGES}}
            root = base / 'run' / 'profile'
            snapshot.assemble(root, 'linux', base / 'cache/pi/1.8.0', extensions, pins, 'c' * 40)
            settings = json.loads((root / 'agent/settings.json').read_text())
            self.assertEqual(set(settings['packages']), {str(root / 'agent/pierdr-packages' / name) for name in snapshot.PACKAGES})
            receipt = json.loads((root / 'receipt.json').read_text())
            self.assertEqual(receipt['orchestrationRevision'], 'c' * 40)
            self.assertEqual(receipt['piBinDir'], str(base / 'cache/pi/1.8.0/linux/node_modules/.bin'))
            self.assertTrue(Path(receipt['piEntrypoint']).is_absolute())
            self.assertEqual(receipt['curated']['pi-agent-paste']['revision'], 'a' * 40)
            self.assertTrue(Path(receipt['session']['path']).is_file())
            self.assertIn((extensions['herdr-orchestration'] / 'linux/index.ts').as_uri(),
                          (root / 'agent/extensions/herdr-orchestration/index.ts').read_text())
            with self.assertRaises(FileExistsError):
                snapshot.assemble(root, 'linux', base / 'cache/pi/1.8.0', extensions, pins, 'c' * 40)

    def test_stages_app_mods_from_selected_package_snapshots(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            stereo = base / 'selected-stereo/linux'
            paste = base / 'selected-paste/linux'
            (stereo / 'scripts').mkdir(parents=True)
            (stereo / 'scripts/install-herdr-mod.mjs').write_text(
                "import fs from 'node:fs'; import path from 'node:path'; "
                "const out = path.join(process.argv[2], 'mods/stereo-view'); "
                "fs.mkdirSync(out, {recursive:true}); fs.writeFileSync(path.join(out, 'mod.json'), '{}');")
            composer = paste / 'herdr/mods/paste-composer'
            composer.mkdir(parents=True)
            (composer / 'mod.json').write_text('{"selected":"pinned paste"}')
            (composer / 'main.js').write_text('selected source')
            mods = base / 'run/snapshots/app-mods'
            snapshot.stage_app_mods(mods, stereo, paste)
            self.assertTrue((mods / 'mods/stereo-view/mod.json').is_file())
            self.assertEqual((mods / 'mods/paste-composer/main.js').read_text(), 'selected source')
            self.assertEqual(json.loads((mods / 'mods/paste-composer/mod.json').read_text())['selected'], 'pinned paste')

    def test_installer_uses_selected_pi_and_disposable_profile(self):
        root = Path('/scratch/run/profile')
        bin_dir = Path('/cache/pi/windows/node_modules/.bin')
        with mock.patch.dict('os.environ', {'PI_BIN': '/real/pi', 'PI_CODING_AGENT_DIR': '/real/agent',
                                           'HOME': '/real/home', 'SECRET_TOKEN': 'secret'}):
            env = snapshot.installer_environment(root, bin_dir, 'pi.cmd')
        self.assertEqual(env['PI_BIN'], str(bin_dir / 'pi.cmd'))
        self.assertEqual(env['PATH'].split(snapshot.os.pathsep)[0], str(bin_dir))
        self.assertEqual(env['PI_CODING_AGENT_DIR'], str(root / 'agent'))
        self.assertEqual(env['HOME'], str(root / 'home'))
        self.assertNotIn('SECRET_TOKEN', env)

    def test_installer_applies_effective_pins_without_changing_other_pin_fields(self):
        pins = {name: {'branch': 'main', 'revision': 'a' * 40} for name in snapshot.PACKAGES}
        effective = {name: 'b' * 40 for name in snapshot.PACKAGES}
        selected = snapshot.effective_curated_pins(pins, effective)
        for name in snapshot.PACKAGES:
            self.assertEqual(selected[name], {'branch': 'main', 'revision': 'b' * 40})
            self.assertEqual(pins[name]['revision'], 'a' * 40)
        with self.assertRaises(ValueError):
            snapshot.effective_curated_pins(pins, {'pi-stereo-view': 'b' * 40})

    def test_requested_session_size_reaches_both_platforms(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            names = snapshot.PACKAGES | {'pierdr-target', 'herdr-orchestration'}
            extensions = {name: base / 'cache' / name for name in names}
            for name in snapshot.PACKAGES:
                for platform in ('linux', 'windows'):
                    folder = extensions[name] / platform
                    folder.mkdir(parents=True)
                    (folder / 'package.json').write_text('{}')
            pins = {'piVersion': '1.8.0', 'pierdrRevision': 'b' * 40, 'pierdrStereoRevision': 'd' * 40,
                    'extensions': {name: 'a' * 40 for name in snapshot.PACKAGES}}
            def session(root, _stereo, _runtime, _env, size):
                (root / 'synthetic-session.jsonl').write_text('{"cwd":""}\n')
                return {'size': size}
            with mock.patch.object(snapshot, 'make_session', side_effect=session) as create, \
                 mock.patch.object(snapshot, 'windows_path', side_effect=lambda path: 'C:\\fixture' + str(path).replace('/', '\\')):
                for platform in ('linux', 'windows'):
                    snapshot.assemble(base / platform, platform, base / 'pi', extensions, pins, 'c' * 40, 'small')
                    receipt = json.loads((base / platform / 'receipt.json').read_text())
                    self.assertEqual(receipt['session']['size'], 'small')
                    self.assertEqual(receipt['stereoOverride'], {'pierdrRevision': 'd' * 40, 'effectiveRevision': 'a' * 40})
                self.assertEqual([call.args[-1] for call in create.call_args_list], ['small', 'small'])


if __name__ == '__main__':
    unittest.main()
