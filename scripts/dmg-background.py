#!/usr/bin/env python3
"""Render the dmg background: a line of ascii insects marching into Applications.

The bugs are the Hive's (docs/design/hive.md §3): each species' 9 × 9 face
matrix, read straight from crates/proto/src/hive.rs so the installer never
drifts from the app, turned to face right and spelled in the landing's glyph
ramp in the species' own hue. They walk in one file along a faint trail
through the 660x400 pt drag-to-Applications window (app icon at x=165,
Applications at x=495, both at y=195, 104 pt icons): two come in from the
left edge, four cross the gap between the icons, and two carry on past
Applications, so the line reads as walking out of Halterio and into the
folder.

Outputs dist/macos/dmg-background.png (1x) and dmg-background@2x.png;
scripts/package-macos.sh pairs them into a hidpi tiff with tiffutil.
Both outputs are committed so CI never needs Pillow — rerun this only
when changing the artwork.

Usage: python3 scripts/dmg-background.py
"""

import colorsys
import math
import os
import re

from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FONT = os.path.join(ROOT, "crates/ui/assets/fonts/GeistMono.ttf")
HIVE = os.path.join(ROOT, "crates/proto/src/hive.rs")
OUT = os.path.join(ROOT, "dist/macos")

# Window geometry in points; must match the dmgbuild settings in
# scripts/package-macos.sh.
W, H = 660, 400
ICON_Y = 195

BG = (6, 4, 10)  # --bg
PURPLE = (139, 92, 246)  # --purple

# One matrix cell, in points. A bug is 9 cells square.
CELL = 5.6
FS = 6.8

# Glyph per dot kind: body solid, stripes and seams a shade lighter, legs and
# antennae thin, the firefly's light bright.
GLYPH = {"X": "#", "x": "×", "o": "~", "G": "*"}

# The procession, left to right (the leader is on the right). Spider sits
# out: it isn't an insect. Centres in points, chosen to stay clear of the
# two icons (113–217 and 443–547).
MARCH = [
    ("Mantis", 32),
    ("Moth", 86),
    ("Dragonfly", 252),
    ("Firefly", 306),
    ("Beetle", 360),
    ("Ladybug", 414),
    ("Bee", 578),
    ("Ant", 632),
]


def species_rows():
    """Each species' half rows and hue, parsed from the proto crate."""
    src = open(HIVE).read()
    rows = {
        name: re.findall(r'"([.XxoG]{5})"', body)
        for name, body in re.findall(
            r"Species::(\w+) => \[\s*((?:\"[.XxoG]{5}\",?\s*)+)\]", src
        )
    }
    hues = {
        name: float(h) for name, h in re.findall(r"Species::(\w+) => ([\d.]+),", src)
    }
    return {name: (rows[name], hues[name]) for name in rows if name in hues}


def matrix(half_rows):
    """Full 9 × 9 matrix, mirrored about the centre column, head at the top."""
    return [half + half[-2::-1] for half in half_rows]


def facing_right(grid):
    """Turn a head-up matrix a quarter turn clockwise so the head leads."""
    n = len(grid)
    return ["".join(grid[n - 1 - c][r] for c in range(n)) for r in range(n)]


def tone(hue, kind):
    light = {"X": 0.66, "x": 0.5, "o": 0.74, "G": 0.86}[kind]
    sat = {"X": 0.78, "x": 0.7, "o": 0.45, "G": 0.95}[kind]
    r, g, b = colorsys.hls_to_rgb(hue / 360, light, sat)
    return (round(r * 255), round(g * 255), round(b * 255))


def draw_bug(draw, font, grid, hue, cx, cy, s, alpha):
    n = len(grid)
    x0, y0 = cx - n * CELL / 2, cy - n * CELL / 2
    for r, row in enumerate(grid):
        for c, kind in enumerate(row):
            if kind == ".":
                continue
            a = alpha * (0.62 if kind == "o" else 1.0)
            draw.text(
                ((x0 + (c + 0.5) * CELL) * s, (y0 + (r + 0.5) * CELL) * s),
                GLYPH[kind],
                font=font,
                fill=tone(hue, kind) + (round(a * 255),),
                anchor="mm",
            )


RAMP = [".", ":", "~", ">", "×", "*"]


def field(x, y):
    """The landing's drifting noise field, frozen at one instant."""
    a, b, t = x * 0.55, y * 0.35, 1.35
    v = math.sin(a + 2.1 * math.sin(b * 0.9 + t) + t * 0.7) * math.cos(
        b - 1.7 * math.sin(a * 0.6 - t * 0.8)
    )
    return 0.5 + 0.5 * v


def draw_ground(draw, font, s):
    """A faint ascii ground the bugs walk over, quiet around the trail."""
    cw, ch = 12 * 0.6, 14 * 0.6
    for gy in range(int(H / ch) + 1):
        y = gy * ch + ch / 2
        # Thin out near the trail so the line stays the thing you see.
        near = min(1.0, abs(y - ICON_Y) / 70)
        for gx in range(int(W / cw) + 1):
            x = gx * cw + cw / 2
            v = field(gx * 0.5, gy * 0.6) * near
            if v < 0.45:
                continue
            g = RAMP[min(len(RAMP) - 1, int((v - 0.45) / 0.55 * len(RAMP)))]
            draw.text(
                (x * s, y * s),
                g,
                font=font,
                fill=PURPLE + (round((0.07 + 0.3 * (v - 0.45)) * 255),),
                anchor="mm",
            )


def trail_y(x):
    """The trail wanders a little around the icons' centre line."""
    return ICON_Y + 5 * math.sin(x / 47)


def render(s, path, species):
    """Render the full background at pixel scale s (1 or 2)."""
    img = Image.new("RGB", (W * s, H * s), BG)
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    draw = ImageDraw.Draw(layer)
    font = ImageFont.truetype(FONT, round(FS * s))
    dust = ImageFont.truetype(FONT, round(7 * s))
    draw_ground(draw, ImageFont.truetype(FONT, round(6 * s)), s)

    # The trail: faint dots the full width, fading out at both edges.
    for x in range(4, W, 9):
        edge = min(1.0, x / 60, (W - x) / 60)
        draw.text(
            (x * s, trail_y(x) * s),
            "·" if x % 18 else ".",
            font=dust,
            fill=PURPLE + (round(0.32 * edge * 255),),
            anchor="mm",
        )

    for i, (name, cx) in enumerate(MARCH):
        half, hue = species[name]
        grid = facing_right(matrix(half))
        # A small bob, out of step bug to bug, so the line looks like it's
        # walking rather than lined up.
        cy = trail_y(cx) + (2.5 if i % 2 else -2.5)
        edge = min(1.0, (cx - 6) / 25, (W - 6 - cx) / 25)
        # Kicked-up dust behind each bug.
        for k, (dx, dy) in enumerate(((-30, 3), (-35, -4), (-40, 1))):
            draw.text(
                ((cx + dx) * s, (cy + dy) * s),
                "·",
                font=dust,
                fill=PURPLE + (round((0.5 - k * 0.14) * edge * 255),),
                anchor="mm",
            )
        draw_bug(draw, font, grid, hue, cx, cy, s, 0.92 * edge)

    img.paste(layer, (0, 0), layer)
    img.save(path)
    print(f"wrote {os.path.relpath(path, ROOT)} ({img.size[0]}x{img.size[1]})")


SPECIES = species_rows()
missing = [name for name, _ in MARCH if name not in SPECIES]
if missing:
    raise SystemExit(f"species not found in {HIVE}: {missing}")
render(1, os.path.join(OUT, "dmg-background.png"), SPECIES)
render(2, os.path.join(OUT, "dmg-background@2x.png"), SPECIES)
