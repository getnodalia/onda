#!/usr/bin/env python3
"""Write the icon files the installers need from Nodalia's drawing of Onda ("La cara").

    NODALIA_DESIGN_DIR=/path/to/nodalia-design python3 packaging/icons.py

The drawing and the geometry of each platform are nodalia-design's (`packages/app-icon` and
`tools/app-icon/apply.py`), at the commit Onda pins for `nodalia-app-icon`, so the installed icon is
the one the app shows. Commit what it writes and keep `ATTRIBUTION.md` in step.

Needs: pip install 'pillow>=12' numpy resvg_py
"""

import os
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
APP_ID = "dev.danielmiguelt.Onda"

design = os.environ.get("NODALIA_DESIGN_DIR")
if not design:
    sys.exit("error: set NODALIA_DESIGN_DIR to a checkout of getnodalia/nodalia-design")
sys.path.insert(0, str(Path(design) / "tools" / "app-icon"))
import apply  # noqa: E402  (found through NODALIA_DESIGN_DIR)


def write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    print(path.relative_to(ROOT))


for size in (16, 24, 32, 48, 64, 128, 256, 512):
    write(
        ROOT / "assets/icons/hicolor" / f"{size}x{size}" / "apps" / f"{APP_ID}.png",
        apply.png(apply.picture("onda", "linux", size)),
    )
write(
    ROOT / "assets/icons/hicolor/scalable/apps" / f"{APP_ID}.svg",
    apply.document("onda", "linux").encode("utf-8"),
)
write(ROOT / "assets/app-icon/onda.ico", apply.ico("onda", "tile", (16, 24, 32, 48, 64, 128, 256)))
write(ROOT / "assets/app-icon/onda.icns", apply.icns("onda", "apple"))
