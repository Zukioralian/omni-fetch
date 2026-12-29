#!/usr/bin/env python3
"""Regenerate src/export/font.bin: 8x17 glyphs, 2 bits of alpha per pixel.

Source font: DejaVu Sans Mono (Bitstream Vera / DejaVu license, see
docs/en/export.md). The ranges below must match RANGES in
src/export/raster.rs. Run: python3 tools/gen_export_font.py [font.ttf]
"""
import sys
from PIL import Image, ImageDraw, ImageFont

RANGES = [
    (0x0020, 0x007F), (0x00A0, 0x0100), (0x0100, 0x0180),
    (0x0370, 0x03D0), (0x0400, 0x0460), (0x2010, 0x2060),
    (0x20A0, 0x20C0), (0x2100, 0x2140), (0x2190, 0x2200),
    (0x25A0, 0x2600),
]
SINGLES = [0x2605,0x2606,0x2600,0x2601,0x2602,0x2603,0x260E,0x2610,0x2611,
           0x2615,0x2622,0x2623,0x262E,0x262F,0x263A,0x263B,0x2640,0x2642,
           0x2660,0x2663,0x2665,0x2666,0x266A,0x266B,0x267B,0x2699,0x26A0,
           0x26A1,0x26D4,0x2705,0x2708,0x2709,0x2713,0x2714,0x2717,0x2718,
           0x2728,0x274C,0x274E,0x2753,0x2757,0x2764,0x2B50,0x2B55]
W, H = 8, 17

def main():
    path = sys.argv[1] if len(sys.argv) > 1 else \
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
    font = ImageFont.truetype(path, 13)
    cps = [cp for a, b in RANGES for cp in range(a, b)] + SINGLES
    out = bytearray()
    for cp in cps:
        img = Image.new("L", (W, H), 0)
        if cp not in (0x20, 0xA0):
            ImageDraw.Draw(img).text((0, 0), chr(cp), font=font, fill=255)
        px = img.load()
        for y in range(H):
            for x in range(0, W, 4):
                byte = 0
                for k in range(4):
                    alpha = px[x + k, y]
                    level = 0 if alpha < 32 else 1 if alpha < 110 else 2 if alpha < 190 else 3
                    byte |= level << (6 - 2 * k)
                out.append(byte)
    with open("src/export/font.bin", "wb") as f:
        f.write(out)
    print(len(cps), "glyphs,", len(out), "bytes")

if __name__ == "__main__":
    main()
