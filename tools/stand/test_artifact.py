import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from typing import TypedDict, final

from tools.stand.artifact import stage


class Manifest(TypedDict):
    repo: str
    commit: str
    branch: str
    run_id: str
    files: dict[str, str]


@final
class ArtifactTests(unittest.TestCase):
    # unittest initializes these in setUp, before each test method.
    tmp: tempfile.TemporaryDirectory[str]  # pyright: ignore[reportUninitializedInstanceVariable]
    root: Path  # pyright: ignore[reportUninitializedInstanceVariable]
    source: Path  # pyright: ignore[reportUninitializedInstanceVariable]
    destination: Path  # pyright: ignore[reportUninitializedInstanceVariable]
    data: bytes  # pyright: ignore[reportUninitializedInstanceVariable]
    manifest: Manifest  # pyright: ignore[reportUninitializedInstanceVariable]

    def setUp(self):  # pyright: ignore[reportImplicitOverride]
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.source = self.root / 'input'
        self.source.mkdir()
        self.destination = self.root / 'output'
        self.data = b'core binary'
        _ = (self.source / 'herdr-core').write_bytes(self.data)
        self.manifest = {'repo': 'alexshpunt/herdr-core', 'commit': 'a' * 40,
                         'branch': 'develop', 'run_id': '42',
                         'files': {'herdr-core': hashlib.sha256(self.data).hexdigest()}}
        self.save_manifest()

    def save_manifest(self):
        _ = (self.source / 'manifest.json').write_text(json.dumps(self.manifest))

    def stage(self):
        stage(self.source, self.destination, 'alexshpunt/herdr-core', 'herdr-core')

    def test_valid_artifact_is_copied(self):
        self.stage()
        _ = (self.source / 'herdr-core').write_bytes(b'changed')
        self.assertEqual((self.destination / 'herdr-core').read_bytes(), self.data)

    def test_changed_binary_is_rejected_without_partial_copy(self):
        _ = (self.source / 'herdr-core').write_bytes(self.data + b'!')
        with self.assertRaises(ValueError):
            self.stage()
        self.assertFalse(self.destination.exists())

    def test_missing_manifest_is_rejected(self):
        (self.source / 'manifest.json').unlink()
        with self.assertRaises(ValueError):
            self.stage()
        self.assertFalse(self.destination.exists())

    def test_extra_file_and_unsafe_names_are_rejected(self):
        _ = (self.source / 'extra').write_text('extra')
        with self.assertRaises(ValueError):
            self.stage()
        (self.source / 'extra').unlink()
        self.manifest['files']['../escape'] = 'a' * 64
        self.save_manifest()
        with self.assertRaises(ValueError):
            self.stage()

    def test_symlink_is_rejected(self):
        (self.source / 'herdr-core').unlink()
        (self.source / 'herdr-core').symlink_to(self.root / 'other')
        with self.assertRaises(ValueError):
            self.stage()


if __name__ == '__main__':
    _ = unittest.main()
