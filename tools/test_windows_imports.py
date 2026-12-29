"""The Windows import check (windows-imports.py) reads both import tables of a program made here."""

import importlib.util
import pathlib
import struct
import unittest

SPEC = importlib.util.spec_from_file_location("windows_imports", pathlib.Path(__file__).with_name("windows-imports.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)

START, RAW = 0x1000, 0x400  # the one section: its address when loaded, its place in the file


def program(imported, delayed, plus=True):
    """A 64-bit (or 32-bit) PE file of one section with these DLL names in its two tables."""
    names, body = b"", b""
    size = 20 * (len(imported) + 1) + 32 * (len(delayed) + 1)

    def address(name):
        nonlocal names
        names += name.encode() + b"\0"
        return START + size + len(names) - len(name) - 1

    for n in imported:
        body += struct.pack("<5I", 1, 0, 0, address(n), 1)
    body += bytes(20)
    for n in delayed:
        body += struct.pack("<8I", 1, address(n), 0, 0, 0, 0, 0, 0)
    body += bytes(32) + names
    directories = [(0, 0)] * 16
    directories[1] = (START, 1)
    directories[13] = (START + 20 * (len(imported) + 1), 1)
    fixed = 112 if plus else 96
    opt = struct.pack("<H", 0x20B if plus else 0x10B).ljust(fixed - 4, b"\0") + struct.pack("<I", 16)
    opt += b"".join(struct.pack("<2I", *d) for d in directories)
    head = b"MZ".ljust(60, b"\0") + struct.pack("<I", 64) + b"PE\0\0"
    head += struct.pack("<2H3I2H", 0x8664, 1, 0, 0, 0, len(opt), 0) + opt
    head += b".rdata\0\0" + struct.pack("<4I16x", len(body), START, len(body), RAW)
    return head.ljust(RAW, b"\0") + body


class Imports(unittest.TestCase):
    def test_both_tables_are_read(self):
        for plus in (True, False):
            data = program(["KERNEL32.dll", "MSVCP140.dll"], ["VCRUNTIME140_1.dll"], plus)
            names = check.imports(data)
            self.assertEqual(names, {"KERNEL32.dll", "MSVCP140.dll", "VCRUNTIME140_1.dll"})
            self.assertEqual(check.missing(names), ["MSVCP140.dll", "VCRUNTIME140_1.dll"])

    def test_what_windows_has_passes(self):
        names = {"kernel32.dll", "WS2_32.dll", "api-ms-win-crt-heap-l1-1-0.dll", "api-ms-win-core-synch-l1-2-0.dll"}
        self.assertEqual(check.missing(names), [])
        self.assertEqual(check.missing({"api-ms-win-core-new-l9-1-0.dll"}), ["api-ms-win-core-new-l9-1-0.dll"])

    def test_a_file_that_is_no_program(self):
        self.assertIsNone(check.imports(b"MZ, a text"))


if __name__ == "__main__":
    unittest.main()
