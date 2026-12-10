import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from tools.stand.profile import create, revisions


class StereoRevisionContract(unittest.TestCase):
    def test_default_and_explicit_revision(self):
        candidate = 'a' * 40
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(revisions.stereo_revision(), revisions.DEFAULT_STEREO_REVISION)
            self.assertEqual(revisions.stereo_revision(candidate), candidate)
        with patch.dict(os.environ, {'STAND_STEREO_REVISION': candidate}):
            self.assertEqual(revisions.stereo_revision(), candidate)
            self.assertEqual(revisions.stereo_revision('b' * 40), 'b' * 40)

    def test_rejects_non_full_or_unsafe_revision(self):
        for invalid in ('', 'main', 'a' * 39, 'A' * 40, '../' + 'a' * 40):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                revisions.stereo_revision(invalid)

    def test_mismatched_bundle_fails_before_profile_creation(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            root = base / 'run-abcdef' / 'profile'
            root.parent.mkdir()
            (base / 'stereo-revision.txt').write_text('b' * 40 + '\n', encoding='ascii')
            (base / 'app-revision.txt').write_text('c' * 40 + '\n', encoding='ascii')
            with self.assertRaisesRegex(ValueError, 'Stereo source bundle'):
                create.create(root, base, 'c' * 40, base, 'short', 'a' * 40)
            self.assertFalse(root.exists())


class ScenarioDiscoveryContract(unittest.TestCase):
    def test_custom_scenario_is_discovered_and_path_traversal_is_rejected(self):
        source = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            _ = shutil.copyfile(source / 'stand.sh', root / 'stand.sh')
            (root / 'profile').mkdir()
            _ = shutil.copyfile(source / 'profile' / 'redact.py', root / 'profile' / 'redact.py')
            scenarios = root / 'scenarios'
            scenarios.mkdir()
            (scenarios / 'custom-example.ps1').write_text('', encoding='ascii')
            (scenarios / 'custom-example.provider.json').write_text('{}', encoding='ascii')
            env = {'PATH': os.environ['PATH'], 'HOME': directory}
            valid = subprocess.run(['bash', str(root / 'stand.sh'), 'run', 'run-abcdef', 'custom-example', 'main'],
                                   env=env, text=True, capture_output=True, check=False)
            self.assertEqual(valid.returncode, 64)
            self.assertNotIn('unknown scenario', valid.stderr)
            invalid = subprocess.run(['bash', str(root / 'stand.sh'), 'run', 'run-abcdef', '../custom-example', 'main'],
                                     env=env, text=True, capture_output=True, check=False)
            self.assertEqual(invalid.returncode, 64)
            self.assertIn('invalid scenario name', invalid.stderr)


if __name__ == '__main__':
    unittest.main()
