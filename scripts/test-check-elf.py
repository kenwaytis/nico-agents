#!/usr/bin/env python3
"""Tests of static, static PIE, dynamic and malformed ELF handling."""
import importlib.util
import struct
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("check_elf", Path(__file__).with_name("check-elf.py"))
elf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(elf)


def fixture(interp=False, dynamic=False, needed=False):
    headers = []
    payload = bytearray()
    base = 64 + 3 * 56
    if interp:
        content = b"/lib/ld.so\0"
        headers.append((3, base + len(payload), len(content)))
        payload.extend(content)
    if dynamic:
        content = (struct.pack("<qQ", 1, 1) if needed else struct.pack("<qQ", 7, 0)) + struct.pack("<qQ", 0, 0)
        headers.append((2, base + len(payload), len(content)))
        payload.extend(content)
    headers.append((1, 0, 0))
    data = bytearray(base) + payload
    data[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<HH", data, 16, 3 if dynamic else 2, 0x3E)
    struct.pack_into("<Q", data, 32, 64)
    struct.pack_into("<HH", data, 54, 56, len(headers))
    for i, (typ, pos, size) in enumerate(headers):
        struct.pack_into("<I", data, 64 + 56*i, typ)
        struct.pack_into("<Q", data, 64 + 56*i + 8, pos)
        struct.pack_into("<Q", data, 64 + 56*i + 32, size)
    return data


class CheckElf(unittest.TestCase):
    def test_static(self):
        self.assertEqual(elf.inspect(fixture()), (0x3e, False, False, 0))

    def test_static_pie(self):
        self.assertEqual(elf.inspect(fixture(dynamic=True)), (0x3e, False, True, 0))

    def test_dynamic_loader(self):
        self.assertTrue(elf.inspect(fixture(interp=True, dynamic=True, needed=True))[1])

    def test_needed_without_loader(self):
        self.assertEqual(elf.inspect(fixture(dynamic=True, needed=True))[3], 1)

    def test_malformed_fails_closed(self):
        with self.assertRaises(ValueError):
            elf.inspect(fixture(dynamic=True)[:-1])


if __name__ == "__main__":
    unittest.main()
