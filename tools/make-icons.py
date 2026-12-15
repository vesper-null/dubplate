#!/usr/bin/env python3
"""Make dubplate's app icons: the Vesper Null crescent on an obsidian tile.

Writes assets/icons/dubplate.ico (the Windows .exe, built in by build.rs) and assets/icons/dubplate.icns
(the Mac .app, copied in by tools/build-macos.sh), plus dubplate-1024.png to look at. Run it again only
when the icon changes; the files it makes are committed, so builds don't need it.

Needs Python with Playwright (headless Chromium draws the SVG), e.g. the brand kit's:
    ~/Documents/vesper-null/brand/tools/.venv/bin/python tools/make-icons.py

The crescent is the brand's symbol (vesper-null-symbol.svg): a ring open on the right, an axis from the
top to its centre, two beads under the centre. Drawn as it is, its lines are about 1/40 of its height:
a hairline at 16-64 px. So up to 128 px it's drawn as strokes that never get thinner than a pixel and a
half (and no beads under 48 px, where they'd read as an exclamation mark); from 256 px up, the brand's own outline.
"""
import glob
import math
import os
import struct
import sys

from playwright.sync_api import sync_playwright

OBSIDIAN, WIRE, CHROME = "#121218", "#282435", "#E8E9EF"
# the brand symbol, viewBox 0 0 78.67 116: ring centre (44, 72), outer radius 44, axis x = 44
SYMBOL = ("M71.97 103.06 73.44 104.7C65.64 111.72 55.32 116 44 116C19.7 116 0 96.3 0 72C0 48 19.21 28.49 "
          "43.1 28.01V0H44.9V28.01C58.62 28.28 70.79 34.84 78.67 44.91L77.02 46.2C69.47 36.81 57.89 30.8 "
          "44.9 30.8V72H43.1V30.84C21.18 31.78 3.7 49.85 3.7 72C3.7 94.75 22.15 113.2 44.9 113.2C55.26 "
          "113.2 64.73 109.38 71.97 103.06ZM45.7 81C45.7 81.94 44.94 82.7 44 82.7C43.06 82.7 42.3 81.94 "
          "42.3 81C42.3 80.06 43.06 79.3 44 79.3C44.94 79.3 45.7 80.06 45.7 81ZM45.7 89C45.7 89.94 44.94 "
          "90.7 44 90.7C43.06 90.7 42.3 89.94 42.3 89C42.3 88.06 43.06 87.3 44 87.3C44.94 87.3 45.7 88.06 "
          "45.7 89Z")
W, H, CX, CY = 78.67, 116.0, 44.0, 72.0


def crescent(size, scale):
    """The symbol's SVG content in its own units; scale = pixels per unit at this size."""
    if size >= 256:
        return f'<path fill="{CHROME}" d="{SYMBOL}"/>'
    ring = max(3.2, 1.5 / scale, min(1.2 + 0.022 * size, 4) / scale)   # ring width, in units
    axis = max(1.8, 1.0 / scale, ring * 0.6)
    r = 44 - ring / 2
    a1, a2 = math.radians(-38), math.radians(48)        # the opening, right of the centre
    x1, y1 = CX + r * math.cos(a1), CY + r * math.sin(a1)
    x2, y2 = CX + r * math.cos(a2), CY + r * math.sin(a2)
    out = (f'<path d="M{x1:.2f} {y1:.2f}A{r:.2f} {r:.2f} 0 1 0 {x2:.2f} {y2:.2f}" fill="none" '
           f'stroke="{CHROME}" stroke-width="{ring:.2f}"/>'
           f'<rect x="{CX - axis / 2:.2f}" y="0" width="{axis:.2f}" height="{CY:.2f}" fill="{CHROME}"/>')
    if size >= 48:
        bead = max(1.7, axis * 0.95)
        out += "".join(f'<circle cx="{CX}" cy="{y}" r="{bead:.2f}" fill="{CHROME}"/>' for y in (81, 89))
    return out


def tile_svg(size, mac):
    """One icon as SVG: Windows = the whole square, square corners (the brand's cut); Mac = Apple's
    grid (an 824 tile in 1024, rounded), so it sits right among the other apps in the Dock."""
    if mac:
        body, rad = size * 824 / 1024, size * 185.4 / 1024
    else:
        body, rad = size, 0
    off = (size - body) / 2
    h = body * 0.64                                     # the symbol's height on the tile
    scale = h / H
    x, y = off + body / 2 - CX * scale, off + (body - h) / 2   # the axis on the tile's middle
    edge = max(1.0, size / 64) if size >= 24 else 0     # a wire hairline: the tile shows on dark bars
    tile = (f'<rect x="{off + edge / 2}" y="{off + edge / 2}" width="{body - edge}" height="{body - edge}" '
            f'rx="{rad}" fill="{OBSIDIAN}"' + (f' stroke="{WIRE}" stroke-width="{edge}"' if edge else '') + '/>')
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{size}" height="{size}" '
            f'viewBox="0 0 {size} {size}">{tile}<g transform="translate({x:.3f} {y:.3f}) scale({scale:.5f})">'
            f'{crescent(size, scale)}</g></svg>')


def chrome_path():
    found = sorted(glob.glob(os.path.expanduser(
        "~/.cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell")))
    return found[-1] if found else None


def render(page, svg, size):
    page.set_viewport_size({"width": size, "height": size})
    page.set_content(f'<html><body style="margin:0;background:transparent">{svg}</body></html>')
    return page.screenshot(omit_background=True, clip={"x": 0, "y": 0, "width": size, "height": size})


def ico(pngs):
    """A .ico of PNG images (Windows Vista and later read PNG at every size)."""
    head = struct.pack("<HHH", 0, 1, len(pngs))
    at, dirs = 6 + 16 * len(pngs), b""
    for size, data in pngs:
        s = 0 if size >= 256 else size
        dirs += struct.pack("<BBBBHHII", s, s, 0, 0, 1, 32, len(data), at)
        at += len(data)
    return head + dirs + b"".join(d for _, d in pngs)


def icns(entries):
    """A .icns of PNG images, by type (icp4 16, icp5 32, ic07 128, ic08 256, ic09 512, ic10 1024, @2x ones)."""
    body = b"".join(t.encode() + struct.pack(">I", 8 + len(d)) + d for t, d in entries)
    return b"icns" + struct.pack(">I", 8 + len(body)) + body


def main():
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    out = os.path.join(root, "assets", "icons")
    os.makedirs(out, exist_ok=True)
    with sync_playwright() as p:
        exe = chrome_path()
        browser = p.chromium.launch(**({"executable_path": exe} if exe else {}))
        page = browser.new_page()
        win = [(s, render(page, tile_svg(s, False), s)) for s in (16, 20, 24, 32, 40, 48, 64, 256)]
        mac = {s: render(page, tile_svg(s, True), s) for s in (16, 32, 64, 128, 256, 512, 1024)}
        browser.close()
    with open(os.path.join(out, "dubplate.ico"), "wb") as f:
        f.write(ico(win))
    types = [("icp4", 16), ("icp5", 32), ("ic11", 32), ("ic12", 64), ("ic07", 128), ("ic13", 256),
             ("ic08", 256), ("ic14", 512), ("ic09", 512), ("ic10", 1024)]
    with open(os.path.join(out, "dubplate.icns"), "wb") as f:
        f.write(icns([(t, mac[s]) for t, s in types]))
    with open(os.path.join(out, "dubplate-1024.png"), "wb") as f:
        f.write(mac[1024])
    print("Wrote", ", ".join(os.path.join("assets/icons", n)
                             for n in ("dubplate.ico", "dubplate.icns", "dubplate-1024.png")))


if __name__ == "__main__":
    sys.exit(main())
