import json
import tempfile
import unittest
from pathlib import Path
from typing import TypedDict, cast

from redact import redact_directory  # pyright: ignore[reportImplicitRelativeImport]


class Record(TypedDict):
    pid: int
    labels: dict[str, str]


class RedactArtifactsTest(unittest.TestCase):
    def test_removes_routing_tokens_from_nested_labels_and_all_text_files(self):
        token = 'a' * 64
        other = 'b' * 32
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            label = json.dumps({'pid': 42, 'token': token, 'socket': 'herdr-agent-42-' + token})
            record = {'pid': 42, 'labels': {'herdr.pi': label, 'herdr.view': 'tui'}}
            _ = (source / 'record.json').write_text(json.dumps(record), encoding='utf-8')
            _ = (source / 'app.stdout.log').write_text('route=' + token + '\nprocessToken=' + other + '\n', encoding='utf-8')
            _ = (source / 'worker.stderr.txt').write_text('seen ' + other, encoding='utf-8')
            redact_directory(source, target, [])
            for path in target.iterdir():
                content = path.read_text(encoding='utf-8')
                self.assertNotIn(token, content)
                self.assertNotIn(other, content)
            redacted = cast(Record, json.loads((target / 'record.json').read_text(encoding='utf-8')))
            self.assertEqual(redacted['pid'], 42)
            self.assertEqual(redacted['labels']['herdr.view'], 'tui')
            nested = cast(dict[str, object], json.loads(redacted['labels']['herdr.pi']))
            self.assertEqual(nested['pid'], 42)

    def test_registry_redacts_tokens_printed_without_field_names(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            _ = (source / 'worker.txt').write_text('route: opaque-fixture-token', encoding='utf-8')
            redact_directory(source, target, ['opaque-fixture-token'])
            self.assertNotIn('opaque-fixture-token', (target / 'worker.txt').read_text(encoding='utf-8'))

    def test_short_token_is_masked_without_changing_unrelated_text(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            _ = (source / 'record.json').write_text('{"token":"yes","status":"yes"}', encoding='utf-8')
            redact_directory(source, target, [])
            self.assertEqual(json.loads((target / 'record.json').read_text(encoding='utf-8')),
                             {'token': '[redacted]', 'status': 'yes'})

    def test_redacts_common_log_credential_formats_and_bare_repetitions(self):
        samples = [
            ('token="sensitive-value-one"', 'sensitive-value-one'),
            ("token='sensitive-value-two'", 'sensitive-value-two'),
            ('Authorization: Bearer sensitive-value-three', 'sensitive-value-three'),
            ('api_key: sensitive-value-four', 'sensitive-value-four'),
            ('API-KEY = "sensitive-value-five"', 'sensitive-value-five'),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            _ = (source / 'app.log').write_text('\n'.join(item[0] for item in samples), encoding='utf-8')
            _ = (source / 'worker.log').write_text('\n'.join(item[1] for item in samples), encoding='utf-8')
            redact_directory(source, target, [])
            for path in target.iterdir():
                content = path.read_text(encoding='utf-8')
                for _, secret in samples:
                    self.assertNotIn(secret, content)

    def test_unmarked_utf16_is_not_mistaken_for_safe_utf8(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            _ = (source / 'bad.log').write_bytes('{"token":"private-token"}'.encode('utf-16-le'))
            with self.assertRaises(UnicodeError):
                redact_directory(source, target, [])
            self.assertFalse(target.exists())

    def test_invalid_text_fails_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            source, target = root / 'source', root / 'output'
            source.mkdir()
            _ = (source / 'bad.log').write_bytes(b'\xff\xfe\xff')
            with self.assertRaises(UnicodeError):
                redact_directory(source, target, [])
            self.assertFalse(target.exists())


if __name__ == '__main__':
    _ = unittest.main()
