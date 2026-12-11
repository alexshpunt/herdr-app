import json
from pathlib import Path
import tempfile
from typing import cast
import unittest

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


if __name__ == '__main__':
    _ = unittest.main()
