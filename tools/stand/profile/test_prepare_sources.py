import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).parent))
spec = importlib.util.spec_from_file_location('prepare_sources', Path(__file__).with_name('prepare-sources.py'))
assert spec and spec.loader
prepare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(prepare)


def git(*args):
    return subprocess.check_output(['git', *map(str, args)], text=True, stderr=subprocess.PIPE).strip()


class BundleTest(unittest.TestCase):
    def test_bundle_clones_without_source_repository(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / 'source'
            git('init', '-q', source)
            for version in ('first', 'second'):
                (source / 'fixture.txt').write_text(version)
                git('-C', source, 'add', 'fixture.txt')
                git('-C', source, '-c', 'user.name=Test', '-c', 'user.email=test@example.invalid',
                    'commit', '-qm', version)
            revision = git('-C', source, 'rev-parse', 'HEAD')
            work = root / 'work'
            work.mkdir()
            bundle = root / 'source.bundle'
            prepare.bundle(source, revision, bundle, work)
            clone = root / 'clone'
            git('clone', '-q', '--branch', 'snapshot', bundle, clone)
            self.assertEqual(git('-C', clone, 'rev-parse', 'HEAD'), revision)
            self.assertEqual((clone / 'fixture.txt').read_text(), 'second')


if __name__ == '__main__':
    unittest.main()
