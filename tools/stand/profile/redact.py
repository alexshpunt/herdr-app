#!/usr/bin/env python3
"""Remove stand routing credentials before text artifacts leave the run scratch."""
import argparse
import re
from pathlib import Path


# Core labels are JSON strings inside JSON records, so quotes may be escaped
# more than once. Routing tokens themselves are ASCII and contain no escapes.
JSON_SECRET = re.compile(
    r'(?i)(\\*"(?:[a-z0-9_.-]*token|password|secret|credential|api[_-]?key)\\*"\s*:\s*\\*")([^"\\]*)(?=\\*")'
)
# Text logs commonly use either delimiter and either quote style.
FIELD = r'(?:[a-z0-9_.-]*token|password|secret|credential|api[_-]?key)'
QUOTED_SECRET = re.compile(
    rf'''(?i)(\b{FIELD}\s*[:=]\s*["'])([^"'\r\n]*)(?=["'])'''
)
ASSIGNMENT_SECRET = re.compile(
    rf'''(?i)(\b{FIELD}\s*[:=]\s*)([^\s,;"'\\]+)'''
)
BEARER_SECRET = re.compile(r'''(?i)(\bauthorization\s*[:=]\s*["']?bearer\s+)([^\s,;"'\\]+)''')
PATTERNS = (JSON_SECRET, QUOTED_SECRET, ASSIGNMENT_SECRET, BEARER_SECRET)
WINDOWS_PIPE = re.compile(r'(?i)herdr-agent-\d+-([a-f0-9]{64})')
REDACTED = '[redacted]'


def decode_text(path: Path) -> str:
    data = path.read_bytes()
    text = data.decode('utf-16') if data.startswith((b'\xff\xfe', b'\xfe\xff')) else data.decode('utf-8-sig')
    if '\0' in text:
        raise UnicodeError(f'Cannot safely redact non-text artifact: {path.name}')
    return text


def redact_directory(source: Path, target: Path, known_secrets: list[str]) -> None:
    files = [path for path in source.iterdir() if path.is_file()]
    secrets = {value for value in known_secrets if len(value) >= 8 and value != REDACTED}
    for path in files:
        text = decode_text(path)
        for pattern in PATTERNS:
            secrets.update(match.group(2) for match in pattern.finditer(text) if len(match.group(2)) >= 8)
        secrets.update(match.group(1) for match in WINDOWS_PIPE.finditer(text))
    secrets.discard(REDACTED)
    target.mkdir(parents=True, exist_ok=True)
    for path in files:
        text = decode_text(path)
        # Longer values first so overlapping secrets cannot leave a suffix behind.
        for secret in sorted(secrets, key=len, reverse=True):
            text = text.replace(secret, REDACTED)
        for pattern in PATTERNS:
            text = pattern.sub(lambda match: match.group(1) + REDACTED, text)
        _ = (target / path.name).write_text(text, encoding='utf-8')


class Arguments(argparse.Namespace):
    source: Path = Path()
    target: Path = Path()
    secrets: Path | None = None


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    _ = parser.add_argument('source', type=Path)
    _ = parser.add_argument('target', type=Path)
    _ = parser.add_argument('--secrets', type=Path)
    args = parser.parse_args(namespace=Arguments())
    secrets = args.secrets.read_text(encoding='utf-8').splitlines() if args.secrets and args.secrets.exists() else []
    redact_directory(args.source, args.target, secrets)


if __name__ == '__main__':
    main()
