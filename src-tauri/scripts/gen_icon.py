#!/usr/bin/env python3
"""
Generate the DevOps Spike app icon at every size Tauri / macOS needs.

Same visual family as the menubar tray icon (src-tauri/icons/tray.png):
red (#ff2a2a) tactical reticule — 4 L-shape corner brackets + center dot —
on a near-black squircle background so the icon has body in the Dock.

Outputs:
  icons/32x32.png        - Tauri-required
  icons/128x128.png      - Tauri-required
  icons/128x128@2x.png   - Tauri-required (256px)
  icons/icon.png         - 1024px master
  icons/icon.icns        - macOS bundle icon
  icons/icon.ico         - Windows (left intact if already shipped)
"""

from PIL import Image, ImageDraw
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
ICONS = ROOT / "icons"

BG = (10, 10, 10, 255)            # --bg #0a0a0a
ACCENT = (255, 42, 42, 255)       # --accent #ff2a2a
EDGE = (26, 26, 26, 255)          # --border-strong #1a1a1a, for 1px inner stroke


def render(size: int) -> Image.Image:
    """Render the reticule at `size` pixels. Pure geometry, no rasterized
    scaling — every dimension is recomputed from `size` so antialiasing is
    crisp at every output resolution.
    """
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    draw = ImageDraw.Draw(img)

    # Squircle background. ~22.5% radius matches the macOS Big Sur+ icon
    # shape so the app reads as a native macOS app icon in the Dock.
    radius = int(size * 0.225)
    draw.rounded_rectangle(
        [(0, 0), (size - 1, size - 1)], radius=radius, fill=BG, outline=EDGE, width=max(1, size // 256)
    )

    # Reticule geometry — kept proportional so the icon looks identical
    # at 32px and 1024px. Numbers tuned to match the existing 32px tray
    # icon's visual weight.
    inset = int(size * 0.20)          # distance from outer edge to bracket tip
    arm_len = int(size * 0.16)        # length of each bracket arm
    arm_thick = max(2, int(size * 0.045))  # bracket stroke thickness

    # Four corners, each rendered as two perpendicular rectangles forming
    # an "L". Coordinates: top-left, top-right, bottom-right, bottom-left.
    corners = [
        # (h_x0, h_y0, h_x1, h_y1, v_x0, v_y0, v_x1, v_y1)
        # top-left
        (inset, inset, inset + arm_len, inset + arm_thick,
         inset, inset, inset + arm_thick, inset + arm_len),
        # top-right
        (size - inset - arm_len, inset, size - inset, inset + arm_thick,
         size - inset - arm_thick, inset, size - inset, inset + arm_len),
        # bottom-right
        (size - inset - arm_len, size - inset - arm_thick, size - inset, size - inset,
         size - inset - arm_thick, size - inset - arm_len, size - inset, size - inset),
        # bottom-left
        (inset, size - inset - arm_thick, inset + arm_len, size - inset,
         inset, size - inset - arm_len, inset + arm_thick, size - inset),
    ]
    for hx0, hy0, hx1, hy1, vx0, vy0, vx1, vy1 in corners:
        draw.rectangle([hx0, hy0, hx1, hy1], fill=ACCENT)
        draw.rectangle([vx0, vy0, vx1, vy1], fill=ACCENT)

    # Center dot. 8% of icon width feels right at every scale — small
    # enough to read as a sight, big enough to land on retina screens.
    dot_radius = max(2, int(size * 0.04))
    cx = cy = size // 2
    draw.ellipse(
        [cx - dot_radius, cy - dot_radius, cx + dot_radius, cy + dot_radius],
        fill=ACCENT,
    )

    return img


def build_iconset(master_1024: Image.Image, dest: Path) -> Path:
    """Apple's iconutil consumes a directory of fixed-name PNGs at the
    required sizes (1x and 2x). We render fresh at each size — `iconutil`
    refuses sources that don't match its expected geometry."""
    iconset = dest / "icon.iconset"
    iconset.mkdir(parents=True, exist_ok=True)
    pairs = [
        ("icon_16x16.png", 16),
        ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32),
        ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128),
        ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256),
        ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512),
        ("icon_512x512@2x.png", 1024),
    ]
    for name, px in pairs:
        render(px).save(iconset / name)
    return iconset


def main() -> int:
    ICONS.mkdir(parents=True, exist_ok=True)

    # Tauri-required raw sizes.
    render(32).save(ICONS / "32x32.png")
    render(128).save(ICONS / "128x128.png")
    render(256).save(ICONS / "128x128@2x.png")

    # Master + .icns.
    master = render(1024)
    master.save(ICONS / "icon.png")
    iconset = build_iconset(master, ICONS)

    icns_out = ICONS / "icon.icns"
    result = subprocess.run(
        ["iconutil", "-c", "icns", "-o", str(icns_out), str(iconset)],
        capture_output=True, text=True,
    )
    if result.returncode != 0:
        print("iconutil failed:", result.stderr, file=sys.stderr)
        return 1

    # Cleanup the staging iconset; only the .icns is needed downstream.
    for p in iconset.iterdir():
        p.unlink()
    iconset.rmdir()

    print(f"wrote {ICONS}/{{32x32.png,128x128.png,128x128@2x.png,icon.png,icon.icns}}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
