#!/usr/bin/env python3
"""Synchronizes [installer] messages from locales/*.toml into install.sh.

Run without arguments to update install.sh in place, or with --check to fail if
install.sh is out of date with locales/*.toml.
"""

from __future__ import annotations

import pathlib
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
LOCALES = ROOT / "locales"
INSTALL_SH = ROOT / "install.sh"
LANGS = ["en", "zh-CN", "zh-TW", "ja"]

BEGIN = "# --- BEGIN GENERATED I18N (do not edit; run scripts/sync-installer-i18n.py) ---"
END = "# --- END GENERATED I18N ---"


def sh_quote(text: str) -> str:
    return "'" + text.replace("'", "'\"'\"'") + "'"


def generate_block() -> str:
    lines = [
        BEGIN,
        "i18n_raw() {",
        '    case "${INSTALL_LANG:-en}:$1" in',
    ]
    for lang in LANGS:
        data = tomllib.loads((LOCALES / f"{lang}.toml").read_text(encoding="utf-8"))
        installer = data.get("installer", {})
        for key in sorted(installer):
            val = installer[key]
            lines.append(f"        {lang}:installer.{key}) printf '%s' {sh_quote(val)} ;;")
    lines.extend([
        '        *) printf \'%s\' "$1" ;;',
        "    esac",
        "}",
        END,
    ])
    return "\n".join(lines)


def main() -> int:
    check_only = "--check" in sys.argv[1:]
    text = INSTALL_SH.read_text(encoding="utf-8")
    if BEGIN not in text or END not in text:
        print(f"missing {BEGIN!r} / {END!r} markers in {INSTALL_SH}", file=sys.stderr)
        return 1
    start = text.index(BEGIN)
    stop = text.index(END) + len(END)
    block = generate_block()
    updated = text[:start] + block + text[stop:]
    if check_only:
        if updated != text:
            print(
                "install.sh generated i18n block is out of date; run python3 scripts/sync-installer-i18n.py",
                file=sys.stderr,
            )
            return 1
        return 0
    if updated != text:
        INSTALL_SH.write_text(updated, encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
