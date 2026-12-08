#!/usr/bin/env python3
"""Reports what a Linux release binary depends on, without needing `file`.

    python scripts/check-elf.py target/x86_64-unknown-linux-musl/release/nico-agents

Reads the ELF header and the program headers, then prints the machine, whether
the binary asks for an interpreter (a static binary must not), and whether it
carries a dynamic section. Exit code 1 if the binary is not static, so CI can
gate on it.
"""

from __future__ import annotations

import struct
import sys

MACHINES = {0x3E: "x86_64", 0xB7: "aarch64"}
PT_INTERP = 3
PT_DYNAMIC = 2


def main() -> int:
    if len(sys.argv) != 2:
        print("usage: check-elf.py <binary>", file=sys.stderr)
        return 2
    data = open(sys.argv[1], "rb").read()
    if data[:4] != b"\x7fELF":
        print("not an ELF file", file=sys.stderr)
        return 2
    if data[4] != 2:
        print("not a 64-bit ELF file", file=sys.stderr)
        return 2
    e_type, e_machine = struct.unpack_from("<HH", data, 16)
    phoff, = struct.unpack_from("<Q", data, 32)
    phentsize, phnum = struct.unpack_from("<HH", data, 54)
    kind = {1: "relocatable", 2: "executable", 3: "shared object", 4: "core"}.get(e_type, "?")
    interpreter = None
    has_dynamic = False
    for index in range(phnum):
        offset = phoff + index * phentsize
        p_type, = struct.unpack_from("<I", data, offset)
        if p_type == PT_INTERP:
            p_offset, = struct.unpack_from("<Q", data, offset + 8)
            p_filesz, = struct.unpack_from("<Q", data, offset + 32)
            interpreter = data[p_offset : p_offset + p_filesz].split(b"\0")[0].decode()
        elif p_type == PT_DYNAMIC:
            has_dynamic = True
    machine = MACHINES.get(e_machine, f"unknown (0x{e_machine:x})")
    dynamic = "no PT_DYNAMIC" if not has_dynamic else "has PT_DYNAMIC"
    print(f"machine:     {machine}")
    print(f"type:        {kind}")
    print(f"interpreter: {interpreter or 'none (statically linked)'}")
    print(f"dynamic:     {dynamic}")
    print(f"size:        {len(data)} bytes")
    if interpreter or has_dynamic:
        print("the Linux release binary must be static", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
