import json
import os
from pathlib import Path
import tempfile
from typing import cast
import unittest
from unittest import mock

from tools.stand.profile import create as profile


class ProfileContract(unittest.TestCase):
    def test_synthetic_session_is_a_linked_pi_session(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            result = profile.make_session(root, root, root, profile.clean_environment(root), 'short')
            entries = [cast(dict[str, object], json.loads(line)) for line in Path(result['path']).read_text().splitlines()]
            self.assertEqual(entries[0]['id'], result['id'])
            self.assertEqual(entries[0]['version'], 3)
            self.assertEqual(entries[1]['parentId'], None)
            self.assertEqual(entries[2]['parentId'], entries[1]['id'])
            self.assertEqual([cast(dict[str, object], x['message'])['role'] for x in entries[1:3]], ['user', 'assistant'])

    def test_real_or_existing_profile_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with self.assertRaises(ValueError):
                profile.create(root / 'agent', root, 'a' * 40, root, 'short')
            run = root / 'run-abcdef'
            run.mkdir()
            (run / 'profile').mkdir()
            with self.assertRaises(FileExistsError):
                profile.create(run / 'profile', root, 'a' * 40, root, 'short')

    def test_source_must_match_the_app_artifact(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            run = root / 'run-abcdef'
            run.mkdir()
            (root / 'app-revision.txt').write_text('b' * 40, encoding='ascii')
            (root / 'stereo-revision.txt').write_text(profile.stereo_revision(), encoding='ascii')
            with self.assertRaisesRegex(ValueError, 'does not match'):
                profile.create(run / 'profile', root, 'a' * 40, root, 'short')

    def test_sensitive_environment_is_not_inherited(self):
        with tempfile.TemporaryDirectory() as directory:
            env = profile.clean_environment(Path(directory))
            self.assertNotIn('ANTHROPIC_API_KEY', env)
            self.assertNotIn('NODE_OPTIONS', env)
            self.assertEqual(env['PI_OFFLINE'], '1')
            self.assertEqual(env['PI_CODING_AGENT_DIR'], str(Path(directory) / 'agent'))

    def test_installer_cannot_reach_or_start_an_installed_core(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            core_dir = base / 'installed' / 'herdr-core'
            plain_dir = base / 'tools'
            for folder in (core_dir, plain_dir):
                folder.mkdir(parents=True)
            (core_dir / 'hc').write_text('')
            (core_dir / 'hc.exe').write_text('')
            (plain_dir / 'git').write_text('')
            root = base / 'run-abcdef' / 'profile'
            path = os.pathsep.join([str(core_dir), str(plain_dir), str(base / 'missing')])
            with mock.patch.dict(os.environ, {'PATH': path, 'HC_SESSION': 'user', 'HC_BIN': str(core_dir / 'hc'),
                                              'HC_SOCKET': '/user/core.sock', 'HERDR_CORE_DIRS': str(core_dir)}):
                env = profile.clean_environment(root)
            self.assertEqual(env['PATH'].split(os.pathsep), [str(plain_dir), str(base / 'missing')])
            self.assertEqual(env['HC_SESSION'], 'run-abcdef')
            self.assertEqual(Path(env['HC_BIN']).parent, root / 'no-core')
            self.assertFalse(Path(env['HC_BIN']).exists())
            self.assertNotIn('HC_SOCKET', env)
            self.assertNotIn('HERDR_CORE_DIRS', env)


if __name__ == '__main__':
    _ = unittest.main()
