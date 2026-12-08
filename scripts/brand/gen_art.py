#!/usr/bin/env python3
"""Draws Nico's original character art and converts it to Unicode Braille.

The art is authored here: every contour and feature is an original set of
curves on a Braille dot canvas (one terminal column is 2 dots wide, one row is
4 dots tall). Nothing is traced from an existing image or character sheet. The
script rasterizes the shapes, maps dots to U+2800..U+28FF and writes the static
text assets that the Rust binary embeds.

    python scripts/brand/gen_art.py             # write assets + previews
    python scripts/brand/gen_art.py --preview   # previews only

Outputs
  assets/brand/nico-full.txt         40 x 20 portrait (80 x 80 dots)
  assets/brand/nico-full.accent      accent spans (eyes, clip) for colouring
  assets/brand/nico-compact*.txt     compact portraits, one per state
  assets/brand/nico-ascii.txt        plain ASCII fallback
  reports/v0.3.0/assets/*.png        rendering previews used during development

Drawing model: the hair is a filled silhouette with a dithered (checkerboard)
texture, the face is erased out of it, and the outlines plus features are drawn
last. Dithering is what makes the hair read as a shaded mass instead of a solid
blob at 80x80 dots, and the empty face keeps the features legible.
"""

from __future__ import annotations

import argparse
import math
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "assets" / "brand"
PREVIEW = ROOT / "reports" / "v0.3.0" / "assets"

# Braille dot bit per (x, y) offset inside a 2x4 character cell.
BITS = {
    (0, 0): 0x01,
    (0, 1): 0x02,
    (0, 2): 0x04,
    (1, 0): 0x08,
    (1, 1): 0x10,
    (1, 2): 0x20,
    (0, 3): 0x40,
    (1, 3): 0x80,
}


# --- path helpers ----------------------------------------------------------


def line_pts(p0, p1):
    steps = max(2, int(max(abs(p1[0] - p0[0]), abs(p1[1] - p0[1])) * 2))
    return [
        (p0[0] + (p1[0] - p0[0]) * i / steps, p0[1] + (p1[1] - p0[1]) * i / steps)
        for i in range(steps + 1)
    ]


def quad_pts(p0, c, p1, steps=24):
    out = []
    for i in range(steps + 1):
        t = i / steps
        mt = 1 - t
        out.append(
            (
                mt * mt * p0[0] + 2 * mt * t * c[0] + t * t * p1[0],
                mt * mt * p0[1] + 2 * mt * t * c[1] + t * t * p1[1],
            )
        )
    return out


def cubic_pts(p0, c1, c2, p1, steps=32):
    out = []
    for i in range(steps + 1):
        t = i / steps
        mt = 1 - t
        out.append(
            (
                mt**3 * p0[0] + 3 * mt * mt * t * c1[0] + 3 * mt * t * t * c2[0] + t**3 * p1[0],
                mt**3 * p0[1] + 3 * mt * mt * t * c1[1] + 3 * mt * t * t * c2[1] + t**3 * p1[1],
            )
        )
    return out


def chain(*parts):
    """Joins point lists, dropping a duplicated point at each seam."""
    out = []
    for part in parts:
        if out and part and _close(out[-1], part[0]):
            out.extend(part[1:])
        else:
            out.extend(part)
    return out


def _close(a, b) -> bool:
    return abs(a[0] - b[0]) < 1e-6 and abs(a[1] - b[1]) < 1e-6


def mirror_pts(points, centre: float):
    return [(centre * 2 - x, y) for (x, y) in points]


class Canvas:
    def __init__(self, cols: int, rows: int):
        self.cols = cols
        self.rows = rows
        self.w = cols * 2
        self.h = rows * 4
        self.dots: set[tuple[int, int]] = set()
        self.accent: set[tuple[int, int]] = set()

    # --- rasterization ----------------------------------------------------
    def fill(self, points, mode: str = "solid") -> None:
        """Even-odd scanline fill of a closed polygon in dot space."""
        if len(points) < 3:
            return
        ys = [p[1] for p in points]
        for y in range(max(0, int(min(ys))), min(self.h - 1, int(max(ys)) + 1) + 1):
            crossings = []
            for i in range(len(points)):
                x0, y0 = points[i]
                x1, y1 = points[(i + 1) % len(points)]
                if (y0 <= y < y1) or (y1 <= y < y0):
                    t = (y - y0) / (y1 - y0)
                    crossings.append(x0 + (x1 - x0) * t)
            crossings.sort()
            for i in range(0, len(crossings) - 1, 2):
                start = max(0, int(math.ceil(crossings[i])))
                end = min(self.w - 1, int(math.floor(crossings[i + 1])))
                for x in range(start, end + 1):
                    if mode == "solid" or (x + 2 * y) % 4 == 0:
                        self.dots.add((x, y))
    def erase_polygon(self, points) -> None:
        probe = Canvas(self.cols, self.rows)
        probe.fill(points, "solid")
        self.dots -= probe.dots
        self.accent -= probe.dots

    def stroke(self, points, width: int = 1) -> None:
        top = -(width // 2)
        for (x, y) in points:
            for offset in range(width):
                self.dot(x, y + top + offset)

    def dot(self, x: float, y: float) -> None:
        xi, yi = int(round(x)), int(round(y))
        if 0 <= xi < self.w and 0 <= yi < self.h:
            self.dots.add((xi, yi))

    def disc(self, cx, cy, r) -> None:
        for y in range(int(cy - r), int(cy + r) + 1):
            for x in range(int(cx - r), int(cx + r) + 1):
                if (x - cx) ** 2 + (y - cy) ** 2 <= r * r:
                    self.dot(x, y)

    def erase_box(self, x0, y0, x1, y1) -> None:
        for y in range(int(y0), int(y1) + 1):
            for x in range(int(x0), int(x1) + 1):
                self.dots.discard((x, y))
                self.accent.discard((x, y))

    def mark(self, x0, y0, x1, y1) -> None:
        for y in range(int(y0), int(y1) + 1):
            for x in range(int(x0), int(x1) + 1):
                if (x, y) in self.dots:
                    self.accent.add((x, y))

    # --- output -----------------------------------------------------------
    def lines(self) -> list[str]:
        out = []
        for row in range(self.rows):
            chars = []
            for col in range(self.cols):
                value = 0x2800
                for (dx, dy), bit in BITS.items():
                    if (col * 2 + dx, row * 4 + dy) in self.dots:
                        value |= bit
                chars.append(chr(value))
            out.append("".join(chars))
        return out

    def accents(self) -> list[tuple[int, int, int]]:
        spans = []
        for row in range(self.rows):
            cols = sorted(
                {
                    col
                    for col in range(self.cols)
                    if any(
                        (col * 2 + dx, row * 4 + dy) in self.accent
                        for dx in (0, 1)
                        for dy in range(4)
                    )
                }
            )
            start = previous = None
            for col in cols:
                if start is None:
                    start = col
                elif previous is not None and col != previous + 1:
                    spans.append((row, start, previous))
                    start = col
                previous = col
            if start is not None:
                spans.append((row, start, previous))
        return spans

    def trim(self) -> None:
        rows = self.lines()
        keep = [i for i, line in enumerate(rows) if line.strip("\u2800").strip()]
        if not keep:
            return
        top, bottom = keep[0], keep[-1]
        width = max(
            max((i + 1 for i, ch in enumerate(line) if ch != "\u2800"), default=0)
            for line in rows[top : bottom + 1]
        )
        self.rows = bottom - top + 1
        self.cols = width
        self.h = self.rows * 4
        self.w = self.cols * 2
        shift = top * 4
        self.dots = {(x, y - shift) for (x, y) in self.dots if y >= shift}
        self.accent = {(x, y - shift) for (x, y) in self.accent if y >= shift}


# ---------------------------------------------------------------------------
# Full portrait: 40 columns x 20 rows (80 x 80 dots).
# ---------------------------------------------------------------------------

FULL_CENTRE = 40.0


def full_fringe() -> list[tuple[float, float]]:
    """Bottom edge of the fringe, left temple to right temple."""
    left = [
        (22.0, 33.0),
        (25.5, 41.0),   # tip above the left eye
        (29.0, 31.0),
        (32.5, 40.0),   # second tip
        (36.0, 30.0),
        (40.0, 37.0),   # centre tip
    ]
    right = [(FULL_CENTRE * 2 - x, y) for (x, y) in reversed(left)][1:]
    return left + right


def full_face() -> list[tuple[float, float]]:
    """Closed face contour: fringe, right cheek, chin, left cheek."""
    left_side = chain(
        cubic_pts((22.0, 33.0), (20.0, 45.0), (23.0, 57.0), (29.0, 65.0)),
        cubic_pts((29.0, 65.0), (32.0, 68.0), (36.0, 69.5), (40.0, 69.5)),
    )
    right_side = mirror_pts(left_side, FULL_CENTRE)
    return chain(full_fringe(), right_side, list(reversed(left_side))[1:])


def full_head() -> list[tuple[float, float]]:
    """Closed bob silhouette: sides, crown, and a bottom edge under the jaw."""
    left = chain(
        line_pts((21.0, 73.0), (18.0, 68.0)),
        cubic_pts((18.0, 68.0), (16.0, 57.0), (15.5, 46.0), (17.5, 36.0)),
        cubic_pts((17.5, 36.0), (20.0, 22.0), (28.0, 10.0), (40.0, 8.0)),
    )
    right = [(FULL_CENTRE * 2 - x, y) for (x, y) in reversed(left)]
    bottom = quad_pts((59.0, 73.0), (40.0, 77.0), (21.0, 73.0))
    return chain(left, right, bottom)


def full_ears():
    left_outer = chain(
        line_pts((21.5, 29.0), (25.0, 7.0)),
        cubic_pts((25.0, 7.0), (27.0, 3.0), (29.0, 3.0), (32.0, 10.0)),
        cubic_pts((32.0, 10.0), (35.0, 16.0), (37.0, 21.0), (38.0, 26.0)),
        line_pts((38.0, 26.0), (21.5, 29.0)),
    )
    left_inner = chain(
        line_pts((26.5, 12.0), (24.0, 21.0)),
        line_pts((24.0, 21.0), (30.0, 19.0)),
        line_pts((30.0, 19.0), (26.5, 12.0)),
    )
    return [
        (left_outer, left_inner),
        (mirror_pts(left_outer, FULL_CENTRE), mirror_pts(left_inner, FULL_CENTRE)),
    ]


def full_eye(c: Canvas, cx: float) -> None:
    outer = cx - 6.0 if cx < 40 else cx + 6.0
    inner = cx + 6.0 if cx < 40 else cx - 6.0
    top = 45.0
    upper = cubic_pts(
        (outer, top + 2.0), (cx - 3.0, top - 0.5), (cx + 3.0, top - 0.5), (inner, top + 1.5)
    )
    lower = cubic_pts(
        (inner, top + 1.5), (cx + 3.0, top + 6.0), (cx - 3.0, top + 6.0), (outer, top + 2.0)
    )
    c.stroke(upper, 2)
    c.stroke(lower, 1)
    # iris sits inside the opening, with a gap to the outline; only the iris is
    # accent-coloured, so the lash line stays dark
    c.disc(cx, top + 3.0, 1.9)
    c.mark(cx - 2, top + 1.5, cx + 2, top + 4.5)
    c.erase_box(cx - 1.6, top + 1.6, cx - 0.6, top + 2.6)


def full_portrait(state: str = "awake") -> Canvas:
    c = Canvas(40, 20)
    face = full_face()
    head = full_head()

    c.fill(head, "dither")
    c.erase_polygon(face)

    for outer, inner in full_ears():
        c.fill(outer, "dither")
        c.erase_polygon(inner)
        c.stroke(outer, 1)
        c.stroke(inner, 1)

    c.stroke(head, 1)
    c.stroke(face, 1)

    # two solid locks per side, so the mass reads as hair rather than a hood
    left_lock = cubic_pts((20.0, 36.0), (18.5, 48.0), (19.0, 58.0), (21.0, 68.0))
    c.stroke(left_lock, 1)
    c.stroke(mirror_pts(left_lock, FULL_CENTRE), 1)
    inner_lock = cubic_pts((24.0, 40.0), (22.5, 50.0), (23.0, 58.0), (24.5, 65.0))
    c.stroke(inner_lock, 1)
    c.stroke(mirror_pts(inner_lock, FULL_CENTRE), 1)

    if state in ("dreaming", "sleeping"):
        for cx in (31.0, 49.0):
            c.stroke(quad_pts((cx - 5.0, 47.0), (cx, 51.5), (cx + 5.0, 47.0)), 1)
    else:
        for cx in (31.0, 49.0):
            full_eye(c, cx)

    left_brow = cubic_pts((27.0, 41.5), (30.0, 39.5), (33.0, 39.5), (36.0, 41.5))
    c.stroke(left_brow, 1)
    c.stroke(mirror_pts(left_brow, FULL_CENTRE), 1)

    c.dot(40.0, 56.0)
    left_mouth = quad_pts((36.5, 60.0), (38.0, 62.5), (40.0, 60.0))
    c.stroke(left_mouth, 1)
    c.stroke(mirror_pts(left_mouth, FULL_CENTRE), 1)

    left_blush = line_pts((26.0, 58.0), (28.5, 58.8))
    c.stroke(left_blush, 1)
    c.stroke(mirror_pts(left_blush, FULL_CENTRE), 1)

    # purple hair clip on the left fringe, a small solid diamond
    c.disc(24.0, 24.0, 1.6)

    c.stroke(
        chain(
            line_pts((36.0, 69.0), (36.0, 73.0)),
            line_pts((44.0, 69.0), (44.0, 73.0)),
        ),
        1,
    )
    collar_left = cubic_pts((18.0, 79.0), (28.0, 74.0), (33.0, 74.0), (36.0, 73.0))
    c.stroke(collar_left, 1)
    c.stroke(mirror_pts(collar_left, FULL_CENTRE), 1)

    if state not in ("dreaming", "sleeping"):
        for cx in (31.0, 49.0):
            c.mark(cx - 3, 45, cx + 3, 53)
    c.mark(22, 22, 26, 26)
    c.trim()
    return c


# ---------------------------------------------------------------------------
# Compact portrait: 24 columns x 11 rows (48 x 44 dots).
# ---------------------------------------------------------------------------

COMPACT_CENTRE = 24.0


def compact_face() -> list[tuple[float, float]]:
    fringe = [
        (12.5, 12.0),
        (15.0, 16.0),
        (18.0, 11.0),
        (21.0, 15.5),
        (24.0, 11.0),
    ]
    right = [(COMPACT_CENTRE * 2 - x, y) for (x, y) in reversed(fringe)][1:]
    left_side = cubic_pts((12.5, 12.0), (11.0, 24.0), (15.0, 34.0), (24.0, 37.0))
    right_side = mirror_pts(left_side, COMPACT_CENTRE)
    return chain(fringe, right, right_side, list(reversed(left_side))[1:])


def compact_head() -> list[tuple[float, float]]:
    left = chain(
        line_pts((11.0, 41.0), (9.0, 36.0)),
        cubic_pts((9.0, 36.0), (7.5, 26.0), (10.0, 14.0), (17.0, 6.0)),
        cubic_pts((17.0, 6.0), (21.0, 2.0), (27.0, 2.0), (31.0, 6.0)),
    )
    right = [(COMPACT_CENTRE * 2 - x, y) for (x, y) in reversed(left)]
    bottom = quad_pts((39.0, 36.0), (24.0, 42.0), (9.0, 36.0))[1:-1]
    return chain(left, right, [(37.0, 41.0)], bottom, [(11.0, 41.0)])


def compact_portrait(state: str = "awake") -> Canvas:
    c = Canvas(24, 11)
    face = compact_face()
    head = compact_head()

    c.fill(head, "dither")
    c.erase_polygon(face)

    # ears
    left_ear = chain(
        line_pts((13.0, 15.0), (15.0, 2.0)),
        cubic_pts((15.0, 2.0), (16.5, -0.5), (17.5, -0.5), (19.5, 4.0)),
        line_pts((19.5, 4.0), (21.0, 13.0)),
        line_pts((21.0, 13.0), (13.0, 15.0)),
    )
    for ear in (left_ear, mirror_pts(left_ear, COMPACT_CENTRE)):
        c.fill(ear, "dither")
        c.stroke(ear, 1)

    c.stroke(head, 1)
    c.stroke(face, 1)

    for cx in (18.0, 30.0):
        if state in ("dreaming", "sleeping"):
            c.stroke(quad_pts((cx - 3.5, 25.5), (cx, 29.5), (cx + 3.5, 25.5)), 1)
        elif state == "oops":
            c.stroke(line_pts((cx - 3.0, 24.0), (cx + 2.0, 28.0)), 1)
            c.stroke(line_pts((cx + 2.0, 24.0), (cx - 3.0, 28.0)), 1)
        else:
            c.stroke(
                cubic_pts((cx - 3.5, 26.0), (cx - 2.0, 22.5), (cx + 2.0, 22.5), (cx + 3.5, 26.0)), 2
            )
            c.stroke(
                cubic_pts((cx + 3.5, 26.0), (cx + 2.0, 29.5), (cx - 2.0, 29.5), (cx - 3.5, 26.0)), 1
            )
            c.disc(cx, 26.4, 1.6)
            c.erase_box(cx - 1.6, 24.6, cx - 0.8, 25.4)
            c.mark(cx - 4, 22, cx + 4, 30)

    c.stroke(quad_pts((21.5, 32.0), (23.0, 34.5), (24.0, 32.0)), 1)
    c.stroke(quad_pts((24.0, 32.0), (25.0, 34.5), (26.5, 32.0)), 1)

    if state == "thinking":
        for dx, dy in ((31, 9), (35, 6), (39, 3)):
            c.disc(dx, dy, 0.7)
    elif state in ("sleeping", "dreaming"):
        c.stroke(
            chain(
                line_pts((38.0, 9.0), (43.0, 9.0)),
                line_pts((43.0, 9.0), (38.0, 15.0)),
                line_pts((38.0, 15.0), (43.0, 15.0)),
            ),
            1,
        )
        if state == "dreaming":
            c.stroke(
                chain(
                    line_pts((39.0, 20.0), (44.0, 20.0)),
                    line_pts((44.0, 20.0), (39.0, 26.0)),
                    line_pts((39.0, 26.0), (44.0, 26.0)),
                ),
                1,
            )
    elif state == "ready":
        c.stroke(line_pts((38.0, 14.0), (38.0, 5.0)), 1)
        c.stroke(line_pts((40.0, 9.5), (44.0, 5.0)), 1)
        c.stroke(line_pts((40.0, 9.5), (44.0, 14.0)), 1)
    elif state == "oops":
        c.stroke(line_pts((38.0, 18.0), (40.0, 22.0)), 1)
        c.disc(40.0, 24.0, 1.2)

    c.trim()
    return c


ASCII_ART = r"""
   /\    /\
  /  \__/  \
 (   o  o   )
  \   ^^   /
   \______/
"""


# ---------------------------------------------------------------------------
# PNG preview so the dot layout can be inspected at a realistic size.
# ---------------------------------------------------------------------------


def write_png(path: Path, canvas: Canvas, scale: int = 6) -> None:
    width = canvas.cols * 2 * scale
    height = canvas.rows * 4 * scale
    background = (250, 248, 252)
    ink = (58, 48, 70)
    accent = (139, 92, 246)
    pixels = [[background] * width for _ in range(height)]
    for y in range(canvas.rows * 4):
        for x in range(canvas.cols * 2):
            if (x, y) not in canvas.dots:
                continue
            colour = accent if (x, y) in canvas.accent else ink
            for dy in range(scale):
                for dx in range(scale):
                    px, py = x * scale + dx, y * scale + dy
                    if 0 <= py < height and 0 <= px < width:
                        pixels[py][px] = colour
    raw = bytearray()
    for row in pixels:
        raw.append(0)
        for r, g, b in row:
            raw.extend((r, g, b))

    def chunk(tag: bytes, data: bytes) -> bytes:
        return (
            struct.pack(">I", len(data))
            + tag
            + data
            + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
        )

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes(raw), 9))
    png += chunk(b"IEND", b"")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)


def write_art(canvas: Canvas, text_path: Path, accent_path: Path) -> None:
    text_path.write_text("\n".join(canvas.lines()) + "\n", encoding="utf-8")
    spans = canvas.accents()
    accent_path.write_text(
        "".join(f"{row} {start} {end}\n" for row, start, end in spans), encoding="utf-8"
    )


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--preview", action="store_true", help="only write PNG previews")
    args = parser.parse_args()

    full = full_portrait("awake")
    compact_states = {
        state: compact_portrait(state)
        for state in ("awake", "thinking", "dreaming", "sleeping", "ready", "oops")
    }

    for name, canvas in [("full-awake", full)] + [
        (f"compact-{state}", cv) for state, cv in compact_states.items()
    ]:
        write_png(PREVIEW / f"{name}.png", canvas)
        print(f"--- {name}: {canvas.cols} cols x {canvas.rows} rows")
        for line in canvas.lines():
            print(line)

    if args.preview:
        return
    ASSETS.mkdir(parents=True, exist_ok=True)
    write_art(full, ASSETS / "nico-full.txt", ASSETS / "nico-full.accent")
    for state, canvas in compact_states.items():
        suffix = "" if state == "awake" else f"-{state}"
        write_art(
            canvas,
            ASSETS / f"nico-compact{suffix}.txt",
            ASSETS / f"nico-compact{suffix}.accent",
        )
    (ASSETS / "nico-ascii.txt").write_text(ASCII_ART.lstrip("\n"), encoding="utf-8")
    print(f"wrote assets to {ASSETS}")


if __name__ == "__main__":
    main()
