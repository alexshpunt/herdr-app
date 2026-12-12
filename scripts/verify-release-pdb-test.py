#!/usr/bin/env python3
"""Synthetic format and failure-path tests for verify-release-pdb.py."""

import importlib.util
import struct
import tempfile
import unittest
import uuid
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("verify_release_pdb", Path(__file__).with_name("verify-release-pdb.py"))
verifier = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verifier)


def pe_fixture(identity: uuid.UUID, age: int) -> bytes:
    data = bytearray(2048)
    data[:2] = b"MZ"
    struct.pack_into("<I", data, 0x3c, 0x80)
    data[0x80:0x84] = b"PE\0\0"
    struct.pack_into("<H", data, 0x86, 1)
    struct.pack_into("<H", data, 0x94, 240)
    optional = 0x98
    struct.pack_into("<H", data, optional, 0x20b)
    struct.pack_into("<II", data, optional + 112 + 6 * 8, 0x1000, 28)
    struct.pack_into("<IIII", data, optional + 240 + 8, 1024, 0x1000, 1024, 0x400)
    struct.pack_into("<IIII", data, 0x400 + 12, 2, 24, 0x1040, 0x440)
    data[0x440:0x444] = b"RSDS"
    data[0x444:0x454] = identity.bytes_le
    struct.pack_into("<I", data, 0x454, age)
    return bytes(data)


def pdb_fixture(identity: uuid.UUID, age: int) -> bytes:
    size = 512
    data = bytearray(size * 6)
    data[:32] = b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0"
    struct.pack_into("<IIIIII", data, 32, size, 1, 6, 16, 0, 3)
    struct.pack_into("<I", data, 3 * size, 4)
    struct.pack_into("<IIII", data, 4 * size, 2, 0, 28, 5)
    struct.pack_into("<III", data, 5 * size, 20000404, 0, age)
    data[5 * size + 12:5 * size + 28] = identity.bytes_le
    return bytes(data)


class VerifyReleasePdbTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.exe = Path(self.temp.name) / "app.exe"
        self.pdb = Path(self.temp.name) / "app.pdb"
        self.guid = uuid.UUID("12345678-9abc-def0-1234-56789abcdef0")
        self.exe.write_bytes(pe_fixture(self.guid, 3))
        self.pdb.write_bytes(pdb_fixture(self.guid, 3))

    def test_matching_identities(self):
        self.assertEqual(verifier.exe_identity(self.exe), (self.guid, 3))
        self.assertEqual(verifier.pdb_identity(self.pdb), (self.guid, 3))

    def test_mismatch_fails_before_symbolization(self):
        for guid, age in [(uuid.uuid4(), 3), (self.guid, 4)]:
            with self.subTest(guid=guid, age=age):
                self.pdb.write_bytes(pdb_fixture(guid, age))
                with patch("sys.argv", ["verify", str(self.exe), str(self.pdb)]), \
                     patch.object(verifier.subprocess, "run") as run:
                    self.assertEqual(verifier.main(), 1)
                    run.assert_not_called()

    def test_missing_and_truncated_files_fail(self):
        self.exe.write_bytes(b"not an executable")
        with self.assertRaises(verifier.VerificationError):
            verifier.exe_identity(self.exe)
        self.pdb.write_bytes(pdb_fixture(self.guid, 3)[:512])
        with self.assertRaises(verifier.VerificationError):
            verifier.pdb_identity(self.pdb)

    def test_lookup_requires_addressable_main(self):
        tsv = Path(self.temp.name) / "symbols.tsv"
        tsv.write_text("4096\t42\therdr_app::main\n", encoding="utf-8")
        self.assertEqual(verifier.lookup_herdr_symbol(tsv), (4096, "herdr_app::main"))
        tsv.write_text("4096\t0\therdr_app::main\n", encoding="utf-8")
        with self.assertRaises(verifier.VerificationError):
            verifier.lookup_herdr_symbol(tsv)


if __name__ == "__main__":
    unittest.main()
