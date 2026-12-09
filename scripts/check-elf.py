#!/usr/bin/env python3
"""Check a 64-bit little-endian ELF has no external dynamic dependencies.

Static PIE may contain PT_DYNAMIC for self-relocation; it must not request an
interpreter or contain DT_NEEDED entries. Malformed files fail closed.
"""
import struct
import sys
from pathlib import Path

MACHINES = {0x3E: "x86_64", 0xB7: "aarch64"}


def inspect(data):
    if len(data) < 64 or data[:6] != b"\x7fELF\x02\x01":
        raise ValueError("not a 64-bit little-endian ELF")
    kind, machine = struct.unpack_from("<HH", data, 16)
    if kind not in (2, 3):
        raise ValueError("not an executable or PIE")
    phoff, = struct.unpack_from("<Q", data, 32)
    entsize, count = struct.unpack_from("<HH", data, 54)
    if entsize < 56 or not count or phoff + entsize * count > len(data):
        raise ValueError("invalid program header table")
    interpreter = False
    dynamic = False
    needed = 0
    for index in range(count):
        off = phoff + index * entsize
        typ, = struct.unpack_from("<I", data, off)
        pos, = struct.unpack_from("<Q", data, off + 8)
        size, = struct.unpack_from("<Q", data, off + 32)
        if typ not in (2, 3):
            continue
        if pos + size > len(data):
            raise ValueError("program segment outside file")
        if typ == 3:
            interpreter = True
        else:
            if dynamic or not size or size % 16:
                raise ValueError("invalid dynamic segment")
            dynamic = True
            terminated = False
            for entry in range(pos, pos + size, 16):
                tag, _ = struct.unpack_from("<qQ", data, entry)
                if tag == 0:
                    terminated = True
                    break
                if tag == 1:
                    needed += 1
            if not terminated:
                raise ValueError("unterminated dynamic segment")
    return machine, interpreter, dynamic, needed


def main():
    if len(sys.argv) != 2:
        print("usage: check-elf.py <binary>", file=sys.stderr)
        return 2
    try:
        data = Path(sys.argv[1]).read_bytes()
        machine, interp, dynamic, needed = inspect(data)
    except (OSError, ValueError, struct.error) as error:
        print(f"invalid ELF: {error}", file=sys.stderr)
        return 2
    print(f"machine: {MACHINES.get(machine, hex(machine))}\nPT_INTERP: {interp}\nPT_DYNAMIC: {dynamic}\nDT_NEEDED: {needed}\nsize: {len(data)} bytes")
    if interp or needed:
        print("external dynamic dependencies are not allowed", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
