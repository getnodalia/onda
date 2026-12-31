#!/usr/bin/env python3
"""Draw the Finder window background of Onda's DMG, as background.svg.

    pip install fonttools
    NODALIA_DESIGN_DIR=/path/to/nodalia-design python3 packaging/macos/dmg/draw_background.py

The layout, the lettering and the arrow's place are nodalia-design's own
(tools/dmg-background/draw_background.py): this file only adds Onda to its table, with a picture of
what the app does (tracks of clips under a playhead, and the mixer's faders) and Onda's accent,
#14BFCB. When nodalia-design carries an Onda entry of its own, delete this file and regenerate with
that one. The output is flat inks and outlined text, byte-for-byte reproducible, and needs no fonts
to render.
"""
import importlib.util
import math
import os
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DESIGN = Path(os.environ.get("NODALIA_DESIGN_DIR", HERE.parents[3] / "nodalia-design"))
SOURCE = DESIGN / "tools" / "dmg-background" / "draw_background.py"
if not SOURCE.is_file():
    sys.exit(f"error: {SOURCE} not found; set NODALIA_DESIGN_DIR to a nodalia-design checkout")
spec = importlib.util.spec_from_file_location("ndl_dmg_background", SOURCE)
ndl = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ndl)

WHITE = "#FFFFFF"


def wave(x, y, w, h, fill, seed):
    """A clip's waveform: bars whose heights follow two sines, the same every run."""
    bars = []
    step = 5
    for i in range(int(w // step)):
        level = abs(math.sin(i * 0.55 + seed) * math.sin(i * 0.19 + seed * 2.0))
        half = max(1.0, h / 2 * (0.18 + 0.82 * level))
        bars.append(f'<rect x="{x + i * step:.1f}" y="{y - half:.1f}" width="3" height="{2 * half:.1f}" rx="1.5" fill="{fill}"/>')
    return "".join(bars)


def m_onda(c, d):
    ink = ndl.INK
    o = [f'<rect width="{ndl.AW}" height="{ndl.AH}" fill="{c}"/>']
    # Three tracks of clips: audio, notes and audio again.
    for row in range(3):
        y = 34 + row * 62
        o.append(f'<rect x="12" y="{y}" width="{ndl.AW - 24}" height="52" rx="8" fill="{d}"/>')
    o.append(f'<rect x="20" y="40" width="112" height="40" rx="6" fill="{WHITE}"/>')
    o.append(wave(27, 60, 100, 28, d, 1.0))
    o.append(f'<rect x="140" y="40" width="64" height="40" rx="6" fill="{ink}"/>')
    o.append(wave(146, 60, 54, 26, WHITE, 2.3))
    o.append(f'<rect x="54" y="102" width="132" height="40" rx="6" fill="{ink}"/>')
    for i, (x, step, long) in enumerate(((62, 3, 20), (84, 2, 12), (100, 1, 26), (128, 2, 14), (146, 0, 16), (164, 1, 12))):
        o.append(f'<rect x="{x}" y="{108 + step * 8}" width="{long}" height="5" rx="2.5" fill="{WHITE}"/>')
    o.append(f'<rect x="20" y="164" width="166" height="40" rx="6" fill="{WHITE}"/>')
    o.append(wave(27, 184, 154, 30, d, 0.4))
    # The playhead over all of them.
    o.append(f'<path d="M120,22 L120,214" stroke="{ink}" stroke-width="2.5" stroke-linecap="round"/>')
    o.append(f'<path d="M112,18 L128,18 L120,30 Z" fill="{ink}"/>')
    # The mixer: five faders with their meters.
    o.append(f'<rect x="12" y="232" width="{ndl.AW - 24}" height="134" rx="10" fill="{d}"/>')
    for i, (cap, level) in enumerate(((282, 70), (300, 52), (268, 86), (312, 40), (290, 62))):
        x = 34 + i * 39
        o.append(f'<rect x="{x - 2}" y="248" width="4" height="102" rx="2" fill="{ink}"/>')
        o.append(f'<rect x="{x + 8}" y="{350 - level}" width="5" height="{level}" rx="2.5" fill="{WHITE}" opacity=".8"/>')
        o.append(f'<rect x="{x - 11}" y="{cap}" width="22" height="13" rx="4" fill="{WHITE}"/>')
        o.append(f'<line x1="{x - 7}" y1="{cap + 6.5}" x2="{x + 7}" y2="{cap + 6.5}" stroke="{ink}" stroke-width="2" stroke-linecap="round"/>')
    return "".join(o)


def a_onda(c):
    al, ar, yc, ink = ndl.AL, ndl.AR, ndl.AYc, ndl.INK
    bars = []
    for i, half in enumerate((3, 7, 12, 8, 15, 10, 5, 9, 4)):
        x = al + 4 + i * 7
        bars.append(f'<rect x="{x}" y="{yc - half}" width="3.5" height="{2 * half}" rx="1.75" fill="{c}"/>')
    return ("".join(bars)
            + f'<line x1="{al + 68}" y1="{yc}" x2="{ar - 12}" y2="{yc}" stroke="{ink}" stroke-width="1.6" stroke-linecap="round"/>'
            + ndl.arrowhead(ar, yc, ink))


ndl.APPS["onda"] = ("Onda", "Estación de audio", "#14BFCB", "#0E8F99", m_onda, a_onda)

if __name__ == "__main__":
    drawn = ndl.svg("onda").replace(
        "Drawn by tools/dmg-background/draw_background.py in nodalia-design: change it there and regenerate.",
        "Drawn by packaging/macos/dmg/draw_background.py, on nodalia-design's DMG layout: change it there and regenerate.",
    )
    (HERE / "background.svg").write_text(drawn)
