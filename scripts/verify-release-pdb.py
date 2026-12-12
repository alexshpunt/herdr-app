#!/usr/bin/env python3
"""Verify a Windows release EXE/PDB pair and look up a Herdr function by RVA.

Usage: python scripts/verify-release-pdb.py path/to/herdr-app.exe path/to/herdr_app.pdb
Requires Cargo and the dependencies of scripts/profile-windows/pdbdump.
"""

import argparse
import ctypes
import mmap
import struct
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path


class VerificationError(Exception):
    pass


def unpack(fmt: str, data: bytes | mmap.mmap, offset: int) -> tuple[int, ...]:
    try:
        return struct.unpack_from(fmt, data, offset)
    except (struct.error, ValueError) as exc:
        raise VerificationError("truncated or malformed file") from exc


def exe_identity(path: Path) -> tuple[uuid.UUID, int]:
    with path.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
        if data[:2] != b"MZ":
            raise VerificationError("not a PE executable")
        pe = unpack("<I", data, 0x3C)[0]
        if data[pe:pe + 4] != b"PE\0\0":
            raise VerificationError("invalid PE signature")
        sections, optional_size = unpack("<H12xH", data, pe + 6)
        optional = pe + 24
        magic = unpack("<H", data, optional)[0]
        directory = optional + ({0x10B: 96, 0x20B: 112}.get(magic, 0))
        if magic not in (0x10B, 0x20B) or directory + 8 * 7 > optional + optional_size:
            raise VerificationError("missing PE debug directory")
        debug_rva, debug_size = unpack("<II", data, directory + 8 * 6)
        section_table = optional + optional_size

        def file_offset(rva: int, size: int) -> int:
            for i in range(sections):
                start = section_table + i * 40
                _, virtual_address, raw_size, raw_offset = unpack("<IIII", data, start + 8)
                delta = rva - virtual_address
                if 0 <= delta and delta + size <= raw_size:
                    if raw_offset + delta + size <= len(data):
                        return raw_offset + delta
            raise VerificationError(f"PE RVA {rva:#x} is not backed by file data")

        if not debug_rva or debug_size < 28 or debug_size % 28:
            raise VerificationError("missing or malformed PE debug directory")
        debug = file_offset(debug_rva, debug_size)
        identities = []
        for offset in range(debug, debug + debug_size, 28):
            kind, size, _, pointer = unpack("<IIII", data, offset + 12)
            if kind != 2:
                continue
            if size < 24 or pointer + size > len(data) or data[pointer:pointer + 4] != b"RSDS":
                raise VerificationError("unsupported or malformed CodeView record")
            identities.append((uuid.UUID(bytes_le=data[pointer + 4:pointer + 20]),
                               unpack("<I", data, pointer + 20)[0]))
        if len(identities) != 1:
            raise VerificationError(f"expected one CodeView record, found {len(identities)}")
        return identities[0]


def pdb_identity(path: Path) -> tuple[uuid.UUID, int]:
    with path.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
        if data[:32] != b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\0\0\0":
            raise VerificationError("not an MSF 7 PDB")
        block_size, _, blocks, directory_size, _, block_map = unpack("<IIIIII", data, 32)
        if block_size not in (512, 1024, 2048, 4096) or blocks * block_size != len(data):
            raise VerificationError("invalid PDB block layout")

        def read_block(index: int) -> bytes:
            if index >= blocks:
                raise VerificationError("PDB block index outside file")
            return data[index * block_size:(index + 1) * block_size]

        directory_blocks = (directory_size + block_size - 1) // block_size
        if directory_blocks * 4 > block_size:
            raise VerificationError("PDB directory block map is too large")
        block_indices = read_block(block_map)
        directory = b"".join(read_block(unpack("<I", block_indices, i * 4)[0])
                             for i in range(directory_blocks))[:directory_size]
        count = unpack("<I", directory, 0)[0]
        if count < 2 or count > (len(directory) - 4) // 4:
            raise VerificationError("missing PDB info stream")
        sizes = unpack(f"<{count}I", directory, 4)
        if sizes[1] == 0xFFFFFFFF or sizes[1] < 28:
            raise VerificationError("missing PDB info stream")
        first_info_block = 4 + 4 * count
        if sizes[0] != 0xFFFFFFFF:
            first_info_block += 4 * ((sizes[0] + block_size - 1) // block_size)
        info = read_block(unpack("<I", directory, first_info_block)[0])
        age = unpack("<I", info, 8)[0]
        return uuid.UUID(bytes_le=info[12:28]), age


def lookup_herdr_symbol(tsv: Path) -> tuple[int, str]:
    rows = []
    with tsv.open(encoding="utf-8") as file:
        for line in file:
            fields = line.rstrip("\n").split("\t", 2)
            if len(fields) != 3:
                raise VerificationError("invalid pdbdump output")
            rows.append((int(fields[0]), int(fields[1]), fields[2]))
    candidates = [(rva, length, name) for rva, length, name in rows
                  if rva and length and (name == "herdr_app::main" or name.startswith("herdr_app::main::h"))]
    if not candidates:
        raise VerificationError("PDB has no addressable herdr_app::main procedure")
    rva, _, name = candidates[0]
    return rva, name


def symbolize_address(pdb: Path, rva: int) -> str:
    """Use Windows DbgHelp independently of pdbdump to resolve the PDB's RVA."""
    if sys.platform != "win32":
        raise VerificationError("address symbolization requires Windows DbgHelp")
    from ctypes import wintypes

    class SymbolInfo(ctypes.Structure):
        _fields_ = [("SizeOfStruct", wintypes.ULONG), ("TypeIndex", wintypes.ULONG),
                    ("Reserved", ctypes.c_ulonglong * 2), ("Index", wintypes.ULONG),
                    ("Size", wintypes.ULONG), ("ModBase", ctypes.c_ulonglong),
                    ("Flags", wintypes.ULONG), ("Value", ctypes.c_ulonglong),
                    ("Address", ctypes.c_ulonglong), ("Register", wintypes.ULONG),
                    ("Scope", wintypes.ULONG), ("Tag", wintypes.ULONG),
                    ("NameLen", wintypes.ULONG), ("MaxNameLen", wintypes.ULONG),
                    ("Name", ctypes.c_char * 1)]

    dbg = ctypes.WinDLL("dbghelp", use_last_error=True)
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.GetCurrentProcess.restype = wintypes.HANDLE
    process = kernel.GetCurrentProcess()
    dbg.SymInitializeW.argtypes = [wintypes.HANDLE, wintypes.LPCWSTR, wintypes.BOOL]
    dbg.SymInitializeW.restype = wintypes.BOOL
    dbg.SymLoadModuleExW.argtypes = [wintypes.HANDLE, wintypes.HANDLE, wintypes.LPCWSTR,
                                    wintypes.LPCWSTR, ctypes.c_ulonglong, wintypes.DWORD,
                                    ctypes.c_void_p, wintypes.DWORD]
    dbg.SymLoadModuleExW.restype = ctypes.c_ulonglong
    dbg.SymFromAddr.argtypes = [wintypes.HANDLE, ctypes.c_ulonglong,
                               ctypes.POINTER(ctypes.c_ulonglong), ctypes.POINTER(SymbolInfo)]
    dbg.SymFromAddr.restype = wintypes.BOOL
    dbg.SymCleanup.argtypes = [wintypes.HANDLE]
    dbg.SymCleanup.restype = wintypes.BOOL

    def failed(operation: str) -> VerificationError:
        return VerificationError(f"{operation} failed (Windows error {ctypes.get_last_error()})")

    if not dbg.SymInitializeW(process, str(pdb.resolve().parent), False):
        raise failed("SymInitializeW")
    try:
        base = 0x100000000
        if not dbg.SymLoadModuleExW(process, None, str(pdb.resolve()), None, base, 0xFFFFFFFF, None, 0):
            raise failed("SymLoadModuleExW")
        buffer = ctypes.create_string_buffer(ctypes.sizeof(SymbolInfo) + 4096)
        symbol = ctypes.cast(buffer, ctypes.POINTER(SymbolInfo))
        symbol.contents.SizeOfStruct = ctypes.sizeof(SymbolInfo)
        symbol.contents.MaxNameLen = 4096
        displacement = ctypes.c_ulonglong()
        if not dbg.SymFromAddr(process, base + rva, ctypes.byref(displacement), symbol):
            raise failed(f"SymFromAddr({rva:#x})")
        result = ctypes.string_at(ctypes.addressof(buffer) + SymbolInfo.Name.offset,
                                  symbol.contents.NameLen).decode("utf-8", errors="replace")
        if not result or displacement.value != 0:
            raise VerificationError(f"RVA {rva:#x} did not resolve to a symbol start: {result!r}, displacement {displacement.value}")
        if "herdr_app" not in result or "main" not in result:
            raise VerificationError(f"RVA {rva:#x} resolved to an unexpected symbol: {result!r}")
        return result
    finally:
        dbg.SymCleanup(process)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("pdb", type=Path)
    args = parser.parse_args()
    try:
        exe_id = exe_identity(args.exe)
        pdb_id = pdb_identity(args.pdb)
        if exe_id != pdb_id:
            raise VerificationError(f"EXE/PDB identity mismatch: {exe_id} != {pdb_id}")
        print(f"Matching CodeView/PDB identity: {exe_id[0]} age {exe_id[1]}", flush=True)
        manifest = Path(__file__).resolve().parent / "profile-windows" / "pdbdump" / "Cargo.toml"
        with tempfile.TemporaryDirectory(prefix="herdr-pdb-check-") as temp:
            tsv = Path(temp) / "symbols.tsv"
            subprocess.run(["cargo", "run", "--quiet", "--manifest-path", str(manifest),
                            "--", str(args.pdb.resolve()), str(tsv)], check=True)
            rva, name = lookup_herdr_symbol(tsv)
        resolved = symbolize_address(args.pdb, rva)
        print(f"Resolved RVA {rva:#x}: {resolved} (pdbdump: {name})")
        return 0
    except (VerificationError, OSError, ValueError, subprocess.CalledProcessError) as exc:
        print(f"PDB verification failed: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
