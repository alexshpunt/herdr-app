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
            self.assertEqual(set(settings['packages']), {str(extensions[name] / 'linux') for name in snapshot.PACKAGES})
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
