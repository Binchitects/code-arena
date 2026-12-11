#!/usr/bin/env python3
"""Draws Code Arena's icon and writes every file of it into assets/icon/ (committed: builds need no image tools).

The mark: two angle brackets (code) around a four-pointed spark (the agent), on a rounded tile.
Needs Pillow. One geometry, on a 1024 grid, drawn both as SVG and as pixels."""
import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "assets" / "icon"
GRID = 1024
MARGIN, RADIUS = 64, 220                      # the tile
TOP, BOTTOM = (28, 38, 58), (11, 14, 21)      # its gradient
EDGE = (62, 78, 108)
BLUE, SPARK = (76, 148, 236), (190, 220, 255)
STROKE = 84
LEFT = [(372, 330), (212, 512), (372, 694)]
RIGHT = [(652, 330), (812, 512), (652, 694)]
# The spark: long points up, down, left and right, pinched between them.
STAR = [(512, 312), (546, 478), (640, 512), (546, 546), (512, 712), (478, 546), (384, 512), (478, 478)]
# At 24 px and under there is no room for the spark: the brackets alone, heavier and closer together.
TINY_STROKE = 128
TINY_LEFT = [(420, 280), (210, 512), (420, 744)]
TINY_RIGHT = [(604, 280), (814, 512), (604, 744)]
# Under 48 px the brackets are drawn heavier and the spark rounder.
SMALL_STROKE = 112
SMALL_STAR = [(512, 296), (570, 454), (660, 512), (570, 570), (512, 728), (454, 570), (364, 512), (454, 454)]


def hexa(c):
    return "#%02x%02x%02x" % c


def svg() -> str:
    pts = lambda p: " ".join(f"{x},{y}" for x, y in p)
    side = GRID - 2 * MARGIN
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {GRID} {GRID}">
<!-- Code Arena's icon. Made by scripts/make-icons.py -->
<defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{hexa(TOP)}"/><stop offset="1" stop-color="{hexa(BOTTOM)}"/></linearGradient></defs>
<rect x="{MARGIN}" y="{MARGIN}" width="{side}" height="{side}" rx="{RADIUS}" fill="url(#g)" stroke="{hexa(EDGE)}" stroke-width="8"/>
<g fill="none" stroke="{hexa(BLUE)}" stroke-width="{STROKE}" stroke-linecap="round" stroke-linejoin="round"><polyline points="{pts(LEFT)}"/><polyline points="{pts(RIGHT)}"/></g>
<polygon points="{pts(STAR)}" fill="{hexa(SPARK)}"/>
</svg>
'''


def draw(size: int) -> Image.Image:
    over = 4
    n = max(size * over, GRID)
    k = n / GRID
    small = size < 48
    margin = 24 if small else MARGIN
    radius = 200 if small else RADIUS
    column = Image.new("RGB", (1, n))
    for y in range(n):
        t = y / (n - 1)
        column.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(TOP, BOTTOM)))
    mask = Image.new("L", (n, n), 0)
    box = [margin * k, margin * k, (GRID - margin) * k, (GRID - margin) * k]
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=radius * k, fill=255)
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    img.paste(column.resize((n, n)), (0, 0), mask)
    d = ImageDraw.Draw(img)
    d.rounded_rectangle(box, radius=radius * k, outline=EDGE, width=max(1, round(8 * k)))
    tiny = size <= 24
    w = (TINY_STROKE if tiny else SMALL_STROKE if small else STROKE) * k
    for line in (TINY_LEFT, TINY_RIGHT) if tiny else (LEFT, RIGHT):
        p = [(x * k, y * k) for x, y in line]
        d.line(p, fill=BLUE, width=round(w), joint="curve")
        for x, y in p:
            d.ellipse([x - w / 2, y - w / 2, x + w / 2, y + w / 2], fill=BLUE)
    if not tiny:
        d.polygon([(x * k, y * k) for x, y in (SMALL_STAR if small else STAR)], fill=SPARK)
    return img.resize((size, size), Image.LANCZOS)


def dib(img: Image.Image) -> bytes:
    """A BMP entry of an .ico: the 40-byte header (height doubled: the picture and its mask), the 32-bit BGRA rows
    bottom-up, then the 1-bit AND mask (all zero: the alpha channel does the cutting), rows padded to 4 bytes."""
    w, h = img.size
    px = img.convert("RGBA").tobytes()
    rows = b"".join(
        b"".join(bytes((px[i + 2], px[i + 1], px[i], px[i + 3])) for i in range((y * w + x) * 4, (y * w + x) * 4 + 4, 4))
        for y in range(h - 1, -1, -1)
        for x in range(w)
    )
    mask = bytes(((w + 31) // 32 * 4) * h)
    head = struct.pack("<IiiHHIIiiII", 40, w, 2 * h, 1, 32, 0, len(rows) + len(mask), 0, 0, 0, 0)
    return head + rows + mask


def ico_file(images: dict) -> bytes:
    """The .ico by hand: sizes under 256 as BMP entries, 256 as an embedded PNG (as Windows itself writes them)."""
    blobs = []
    for size, img in sorted(images.items()):
        if size >= 256:
            buf = io.BytesIO()
            img.save(buf, "PNG", optimize=True)
            blobs.append((size, buf.getvalue()))
        else:
            blobs.append((size, dib(img)))
    out = struct.pack("<HHH", 0, 1, len(blobs))
    offset = 6 + 16 * len(blobs)
    for size, data in blobs:
        out += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    return out + b"".join(data for _, data in blobs)


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "code-arena.svg").write_text(svg())
    for size in (48, 256):
        draw(size).save(OUT / f"code-arena-{size}.png", optimize=True)
    ico = [16, 24, 32, 48, 64, 128, 256]
    images = {s: draw(s) for s in ico}
    (OUT / "code-arena.ico").write_bytes(ico_file(images))
    big = draw(1024)
    big.save(OUT / "code-arena.icns", append_images=[draw(s) for s in (32, 64, 128, 256, 512)])


if __name__ == "__main__":
    main()
