#!/usr/bin/env python3
"""Draws the tray's icons and writes them into crates/ca-desk/assets/ (committed: builds need no image tools).

Code Arena's mark as it is drawn small (scripts/make-icons.py: the two angle brackets alone), and a sign in its lower
right corner, told by its shape and not by its colour alone: a disc with a stroke and a dot (something asks), a wide
pill with three dots (at work), a cross (failed). Each once in colour (Linux, Windows) and once as a shape of one
colour with alpha, without the tile (macOS colours it as the menu bar needs).
Needs Pillow. One geometry, on a 1024 grid, drawn both as SVG and as pixels."""
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

OUT = Path(__file__).resolve().parent.parent / "crates" / "ca-desk" / "assets"
GRID, SIZE = 1024, 192
TOP, BOTTOM, EDGE = "#1c263a", "#0b0e15", "#3e4e6c"      # the tile, as the program's icon has it
BLUE, DARK = "#4c94ec", "#0b0e15"
BRACKETS = [("line", [(420, 280), (210, 512), (420, 744)], 128), ("line", [(604, 280), (814, 512), (604, 744)], 128)]
# With a sign the brackets are lifted a little, so that more of them is left beside it.
LIFTED = [("line", [(400, 200), (190, 432), (400, 664)], 128), ("line", [(604, 200), (814, 432), (604, 664)], 128)]
GAP = 76    # the empty ring around a sign
SIGNS = {
    "none": None,
    "asks": ("#ffc14d", [("line", [(716, 716), (716, 716)], 540)],
             [("line", [(716, 570), (716, 716)], 100), ("line", [(716, 858), (716, 858)], 108)]),
    "working": ("#7fd1ff", [("line", [(536, 760), (820, 760)], 360)],
                [("line", [(x, 760), (x, 760)], 104) for x in (522, 678, 834)]),
    "failed": ("#ff6b6b", [("line", [(530, 530), (886, 886)], 170), ("line", [(886, 530), (530, 886)], 170)], []),
}


def svg_lines(lines, colour, wider=0):
    return "".join(
        f'<polyline points="{" ".join(f"{x},{y}" for x, y in p)}" fill="none" stroke="{colour}" '
        f'stroke-width="{w + wider}" stroke-linecap="round" stroke-linejoin="round"/>'
        for _, p, w in lines)


def svg(sign, plain) -> str:
    """`plain`: one colour, no tile."""
    marks = BRACKETS if SIGNS[sign] is None else LIFTED
    out = [f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {GRID} {GRID}">',
           '<!-- Code Arena in the tray. Made by scripts/make-tray-icons.py -->', '<defs>']
    if not plain:
        out.append(f'<linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="{TOP}"/>'
                   f'<stop offset="1" stop-color="{BOTTOM}"/></linearGradient>')
    body = "" if plain else (f'<rect x="24" y="24" width="976" height="976" rx="200" fill="url(#g)" stroke="{EDGE}" '
                             'stroke-width="24"/>')
    body += svg_lines(marks, "#000000" if plain else BLUE)
    if SIGNS[sign] is None:
        out += ["</defs>", body]
    else:
        colour, shape, inner = SIGNS[sign]
        out.append(f'<mask id="m"><rect width="{GRID}" height="{GRID}" fill="#ffffff"/>'
                   f'{svg_lines(shape, "#000000", 2 * GAP)}</mask>')
        if plain:
            out.append(f'<mask id="i"><rect width="{GRID}" height="{GRID}" fill="#ffffff"/>'
                       f'{svg_lines(inner, "#000000")}</mask>')
        out += ["</defs>", f'<g mask="url(#m)">{body}</g>']
        out.append(f'<g mask="url(#i)">{svg_lines(shape, "#000000")}</g>' if plain
                   else svg_lines(shape, colour) + svg_lines(inner, DARK))
    return "\n".join(out) + "\n</svg>\n"


def cover(lines, n, wider=0) -> Image.Image:
    """Where the strokes are, as a mask `n` wide."""
    k, mask = n / GRID, Image.new("L", (n, n), 0)
    d = ImageDraw.Draw(mask)
    for _, p, w in lines:
        r = (w + wider) * k / 2
        p = [(x * k, y * k) for x, y in p]
        if p[0] != p[-1]:
            d.line(p, fill=255, width=round(2 * r), joint="curve")
        for x, y in p:
            d.ellipse([x - r, y - r, x + r, y + r], fill=255)
    return mask


def draw(sign, plain) -> Image.Image:
    n = SIZE * 8
    k = n / GRID
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    if not plain:
        tile = Image.new("L", (n, n), 0)
        box = [24 * k, 24 * k, (GRID - 24) * k, (GRID - 24) * k]
        ImageDraw.Draw(tile).rounded_rectangle(box, radius=200 * k, fill=255)
        a, b = (tuple(int(c[i:i + 2], 16) for i in (1, 3, 5)) for c in (TOP, BOTTOM))
        column = Image.new("RGB", (1, n))
        for y in range(n):
            column.putpixel((0, y), tuple(round(p + (q - p) * y / (n - 1)) for p, q in zip(a, b)))
        img.paste(column.resize((n, n)), (0, 0), tile)
        ImageDraw.Draw(img).rounded_rectangle(box, radius=200 * k, outline=EDGE, width=round(24 * k))
    marks = BRACKETS if SIGNS[sign] is None else LIFTED
    img.paste("#000000" if plain else BLUE, (0, 0, n, n), cover(marks, n))
    if SIGNS[sign] is not None:
        colour, shape, inner = SIGNS[sign]
        img.putalpha(ImageChops.multiply(img.getchannel("A"), ImageChops.invert(cover(shape, n, 2 * GAP))))
        if plain:
            img.paste("#000000", (0, 0, n, n),
                      ImageChops.multiply(cover(shape, n), ImageChops.invert(cover(inner, n))))
        else:
            img.paste(colour, (0, 0, n, n), cover(shape, n))
            img.paste(DARK, (0, 0, n, n), cover(inner, n))
    # Shrunk with the colours weighed by their alpha, so that no dark edge comes in from what is empty.
    return img.convert("RGBa").resize((SIZE, SIZE), Image.LANCZOS).convert("RGBA")


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for sign in SIGNS:
        for plain, name in ((False, sign), (True, f"{sign}-plain")):
            (OUT / f"{name}.svg").write_text(svg(sign, plain))
            draw(sign, plain).save(OUT / f"{name}.png", optimize=True)


if __name__ == "__main__":
    main()
