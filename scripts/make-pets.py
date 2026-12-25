#!/usr/bin/env python3
"""Draws the PET's characters and writes them into crates/ca-pets/pets/ (committed: builds need no Python), with the
table of them the program is built with (crates/ca-pets/src/builtin.rs).

    python3 scripts/make-pets.py            writes them
    python3 scripts/make-pets.py --check    says whether what is there is what this writes

Each character is parts put together in poses: a state is a list of poses, and each pose is one SVG. A palette colour is
written as it is wherever it stands; shades are black or white that lets it through, so that a changed colour keeps its
light and shadow. Only the elements docs/pets.md allows are used."""
import json
import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates" / "ca-pets" / "pets"
TABLE = ROOT / "crates" / "ca-pets" / "src" / "builtin.rs"
SIDE, GROUND = 192, 184


def n(v):
    """A number as short as it can be written."""
    s = f"{v:.1f}"
    s = s[:-2] if s.endswith(".0") else s
    return "0" if s == "-0" else s


def tag(name, inside=None, **a):
    at = "".join(f' {k.rstrip("_").replace("_", "-")}="{n(v) if isinstance(v, (int, float)) else v}"'
                 for k, v in a.items() if v is not None)
    return f"<{name}{at}/>" if inside is None else f"<{name}{at}>{inside}</{name}>"


def path(d, fill="none", **a):
    return tag("path", d=d, fill=fill, **a)


def oval(x, y, rx, ry=None, fill="#fff", **a):
    ry = rx if ry is None else ry
    return tag("circle", cx=x, cy=y, r=rx, fill=fill, **a) if rx == ry else tag("ellipse", cx=x, cy=y, rx=rx, ry=ry,
                                                                              fill=fill, **a)


def stroke(d, color, wide, **a):
    return path(d, stroke=color, stroke_width=wide, stroke_linecap="round", stroke_linejoin="round", **a)


def pose(inside, dx=0, dy=0, turn=0, wide=1, high=1, about=(96, GROUND)):
    """Parts moved, turned around a point and pressed flat or stretched on the ground."""
    x, y = about
    t = []
    if dx or dy:
        t.append(f"translate({n(dx)} {n(dy)})")
    if turn:
        t.append(f"rotate({n(turn)} {n(x)} {n(y)})")
    if wide != 1 or high != 1:
        t.append(f"translate({n(x)} {n(y)}) scale({wide:g} {high:g}) translate({n(-x)} {n(-y)})")
    return tag("g", inside, transform=" ".join(t)) if t else inside


def file(inside):
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{SIDE}" height="{SIDE}" viewBox="0 0 {SIDE} {SIDE}">'
            f"{inside}</svg>\n")


def shadow(wide=52, dark=.18):
    return oval(96, GROUND, wide, 5, fill="#000", fill_opacity=f"{dark:g}")


# ---- faces ---------------------------------------------------------------------------------------------------------

INK = "#2b1720"


def eyes(kind, x, y, apart, size=1.0, ink=INK, look=(0, 0)):
    """A pair of eyes around (x, y): how they are, and where they look."""
    out = []
    for side in (-1, 1):
        cx = x + side * apart
        lx, ly = cx + look[0], y + look[1]
        r = 6.6 * size
        if kind in ("open", "sad", "wide"):
            big = 1.22 if kind == "wide" else 1
            out.append(oval(lx, ly, r * .86 * big, r * 1.1 * big, fill=ink))
            out.append(oval(lx + r * .28, ly - r * .42 * big, r * .34 * big, fill="#fff"))
            out.append(oval(lx - r * .3, ly + r * .45 * big, r * .16 * big, fill="#fff", fill_opacity=".7"))
            if kind == "sad":
                out.append(stroke(f"M{n(cx - side * r * 1.2)} {n(y - r * 1.55)}L{n(cx + side * r * .8)} {n(y - r * 2.1 + r * 1.1)}",
                                  ink, 2.6 * size))
        elif kind == "happy":
            out.append(stroke(f"M{n(lx - r)} {n(ly + r * .4)}Q{n(lx)} {n(ly - r * 1.3)} {n(lx + r)} {n(ly + r * .4)}", ink,
                              3.4 * size))
        elif kind == "sleep":
            out.append(stroke(f"M{n(lx - r)} {n(ly)}Q{n(lx)} {n(ly + r * 1.1)} {n(lx + r)} {n(ly)}", ink, 3 * size))
        else:  # a blink
            out.append(stroke(f"M{n(lx - r * .9)} {n(ly + 1)}Q{n(lx)} {n(ly + r * .6)} {n(lx + r * .9)} {n(ly + 1)}", ink,
                              3 * size))
    return "".join(out)


def mouth(kind, x, y, size=1.0, ink=INK):
    s = size
    if kind == "smile":
        return stroke(f"M{n(x - 6 * s)} {n(y)}Q{n(x)} {n(y + 7 * s)} {n(x + 6 * s)} {n(y)}", ink, 2.8 * s)
    if kind == "small":
        return stroke(f"M{n(x - 3.5 * s)} {n(y + 1)}Q{n(x)} {n(y + 4 * s)} {n(x + 3.5 * s)} {n(y + 1)}", ink, 2.6 * s)
    if kind == "flat":
        return stroke(f"M{n(x - 4 * s)} {n(y + 2)}H{n(x + 4 * s)}", ink, 2.6 * s)
    if kind == "side":
        return stroke(f"M{n(x - 1 * s)} {n(y + 3 * s)}Q{n(x + 4 * s)} {n(y + 3 * s)} {n(x + 7 * s)} {n(y)}", ink, 2.6 * s)
    if kind == "sad":
        return stroke(f"M{n(x - 6 * s)} {n(y + 5 * s)}Q{n(x)} {n(y - 2 * s)} {n(x + 6 * s)} {n(y + 5 * s)}", ink, 2.8 * s)
    if kind == "o":
        return oval(x, y + 3 * s, 3.4 * s, 4.4 * s, fill=ink)
    if kind == "talk":
        return oval(x, y + 2 * s, 5 * s, 3 * s, fill=ink)
    # A wide open smile with a tongue in it.
    return (path(f"M{n(x - 8 * s)} {n(y - 1)}H{n(x + 8 * s)}Q{n(x + 7 * s)} {n(y + 10 * s)} {n(x)} {n(y + 10 * s)}"
                 f"Q{n(x - 7 * s)} {n(y + 10 * s)} {n(x - 8 * s)} {n(y - 1)}Z", ink)
            + oval(x, y + 7 * s, 4 * s, 2.2 * s, fill="#f2838f"))


def cheeks(x, y, apart, color, size=1.0):
    return "".join(oval(x + side * apart, y, 7 * size, 4.4 * size, fill=color, fill_opacity=".55") for side in (-1, 1))


def spark(x, y, r, color):
    """A small star of four points."""
    k = r * .28
    pts = [(0, -r), (k, -k), (r, 0), (k, k), (0, r), (-k, k), (-r, 0), (-k, -k)]
    return path("M" + "L".join(f"{n(x + a)} {n(y + b)}" for a, b in pts) + "Z", color)


# ---- Anar, a pomegranate -------------------------------------------------------------------------------------------

SKIN, CROWN, SEED = "#d1343f", "#f0803c", "#8f1236"
RIND = "#fbe3c0"
ANAR_BODY = "M96 57C130 54 157 78 156 112C155 146 130 168 96 168C62 168 37 146 36 112C35 78 62 54 96 57Z"
# The seeds in the opening, from left to right.
SEEDS = [(73, 139), (88, 138), (104, 138), (119, 139), (81, 151), (96, 152), (111, 151)]


def anar_crown(up=0, lean=0, droop=False):
    if droop:
        d = "M79 65C74 55 66 52 53 55C61 47 71 45 80 49C76 41 70 37 62 34C75 33 86 38 93 47C97 38 105 32 118 32C110 37 106 42 105 48C114 44 126 45 134 54C122 52 117 56 113 65L110 78H82Z"
    else:
        d = "M78 65C77 53 71 45 59 37C71 36 79 39 85 45C85 35 82 27 77 19C88 24 93 31 96 40C99 31 104 24 115 19C110 27 107 35 107 45C113 39 121 36 133 37C121 45 115 53 114 65L110 80H82Z"
    inside = (path(d, CROWN, stroke="#5a1410", stroke_opacity=".3", stroke_width=2.5, stroke_linejoin="round")
              + stroke("M86 60C86 52 84 46 81 41M96 59V46M106 60C106 52 108 46 111 41", "#7a2412", 2, stroke_opacity=".35"))
    return pose(inside, dy=-up, turn=lean, about=(96, 62))


def anar_arm(side, to, bend):
    """An arm from the body's side to its hand, by way of its elbow; `side` -1 is the one at the left."""
    x = 96 + side * 56
    d = f"M{n(x)} 118Q{n(96 + side * bend[0])} {n(bend[1])} {n(96 + side * to[0])} {n(to[1])}"
    return stroke(d, SKIN, 10) + stroke(d, "#000", 10, stroke_opacity=".14") + oval(96 + side * to[0], to[1], 6.4, fill=SKIN)


ARMS = {
    "down": ((66, 142), (68, 128)),
    "hip": ((52, 140), (74, 134)),
    "up": ((74, 80), (74, 106)),
    "high": ((62, 58), (80, 92)),
    "wave": ((82, 88), (76, 112)),
    "chin": ((22, 126), (68, 146)),
    "ear": ((60, 88), (80, 112)),
    "front": ((38, 128), (66, 144)),
}


def anar(eye="open", say="smile", look=(0, 0), left="down", right="down", glow=(), up=0, lean=0, droop=False, legs=True,
         gone=None, over="", under="", **move):
    skin_edge = dict(stroke="#4a0f1a", stroke_opacity=".35", stroke_width=2.5)
    feet = ""
    if legs:
        feet = "".join(tag("rect", x=x - 6, y=160, width=12, height=20, rx=5, fill=SKIN)
                       + tag("rect", x=x - 6, y=160, width=12, height=20, rx=5, fill="#000", fill_opacity=".22")
                       + oval(x + s * 3, 180, 11, 5.4, fill=SKIN) + oval(x + s * 3, 180, 11, 5.4, fill="#000", fill_opacity=".14")
                       for x, s in ((78, -1), (114, 1)))
    seeds = ""
    for i, (x, y) in enumerate(SEEDS):
        if i == gone:
            seeds += oval(x, y, 6, 6.4, fill="#5a1a1a", fill_opacity=".25")
            continue
        lit = i in glow
        seeds += oval(x, y, 6.6, 7, fill=SEED)
        if lit:
            seeds += oval(x, y, 6.6, 7, fill="#ff6f8d") + oval(x, y, 3.4, 3.8, fill="#ffd3dc")
        else:
            seeds += oval(x - 2, y - 2.4, 1.9, fill="#fff", fill_opacity=".6")
    body = (anar_crown(up, lean, droop) + feet
            + path(ANAR_BODY, SKIN, **skin_edge)
            # Its light from the left, its shadow at the right and under it, and the ridges a pomegranate has.
            + path("M156 112C155 146 130 168 96 168C78 168 62 161 51 150C100 162 138 134 140 74C151 84 156 97 156 112Z", "#000",
                   fill_opacity=".13")
            + stroke("M66 66C54 78 49 92 49 106", "#fff", 5, stroke_opacity=".32")
            + oval(76, 71, 6, 3.6, fill="#fff", fill_opacity=".35", transform="rotate(-28 76 71)")
            # The opening, its rind, and the seeds.
            + path("M58 141C62 128 78 129 96 129C114 129 130 128 134 141C132 155 116 163 96 163C76 163 60 155 58 141Z", RIND,
                   stroke="#8a3a22", stroke_opacity=".45", stroke_width=2)
            + seeds
            + cheeks(96, 114, 35, "#ff9c8c") + eyes(eye, 96, 101, 20, 1.06, look=look) + mouth(say, 96, 112))
    whole = body + anar_arm(-1, *ARMS[left]) + anar_arm(1, *ARMS[right])
    return file(under + shadow() + pose(whole, **move) + over)


def seed_on_ground(x, y, turn):
    return tag("g", oval(x, y, 6.6, 7, fill=SEED) + oval(x - 2, y - 2.4, 1.9, fill="#fff", fill_opacity=".6"),
               transform=f"rotate({turn} {n(x)} {n(y)})")


def anar_states():
    stars = lambda k: "".join(spark(x, y, r * k, "#ffc94d") for x, y, r in ((30, 46, 9), (164, 40, 10), (150, 18, 6), (44, 20, 6)))
    rest = anar()
    return {
        "idle": dict(play="rest", still=0, ms=[500, 130, 420, 700, 130, 400], frames=[
            rest, anar("blink"), rest, anar(look=(4, 0), lean=4), anar("blink", lean=2), rest]),
        "thinking": dict(play="loop", still=0, ms=[700, 400, 700, 400], frames=[
            anar(look=(3, -4), say="side", right="chin", lean=-5, turn=-2), anar(look=(1, -5), say="side", right="chin", glow=(2,)),
            anar(look=(-3, -4), say="side", right="chin", lean=5, turn=2),
            anar(look=(1, -5), say="side", right="chin", glow=(4,))]),
        "working": dict(play="loop", still=2, ms=200, frames=[
            anar(say="flat", look=(0, 3), left="front", right="hip", glow=(i,), lean=l, high=h, wide=w)
            for i, l, h, w in ((0, -3, 1, 1), (1, 0, .985, 1.01), (2, 3, 1, 1), (3, 3, .985, 1.01), (6, 0, 1, 1), (5, -3, .985, 1.01),
                               (4, -3, 1, 1))]),
        "asks": dict(play="once", still=3, ms=[140, 160, 200, 240, 200, 240, 400], frames=[
            anar("wide", "o", up=2), anar("wide", "o", up=8, right="up", dy=-3), anar("wide", "o", up=11, right="high", lean=4),
            anar("wide", "o", up=10, right="wave", lean=-4), anar("wide", "o", up=11, right="high", lean=4),
            anar("wide", "o", up=10, right="wave", lean=-4), anar("wide", "small", up=9, right="high")]),
        "done": dict(play="once", still=3, ms=[140, 140, 160, 220, 140, 400], frames=[
            anar("happy", "smile", high=.93, wide=1.05), anar("happy", "wide", left="high", right="high", dy=-9, high=1.03),
            anar("happy", "wide", left="high", right="high", dy=-14, up=2, over=stars(.7)),
            anar("happy", "wide", left="high", right="high", dy=-9, up=2, over=stars(1)),
            anar("happy", "wide", left="up", right="up", high=.95, wide=1.04, over=stars(.6)),
            anar("happy", "wide", left="up", right="up")]),
        "failed": dict(play="once", still=4, ms=[200, 200, 200, 240, 500], frames=[
            anar("wide", "flat"), anar("wide", "o", gone=6, over=seed_on_ground(122, 160, 20)),
            anar("sad", "sad", droop=True, gone=6, look=(2, 3), over=seed_on_ground(140, 177, 100)),
            anar("sad", "sad", droop=True, gone=6, look=(4, 3), over=seed_on_ground(158, 177, 200), high=.98),
            anar("sad", "sad", droop=True, gone=6, look=(4, 4), over=seed_on_ground(172, 177, 290), high=.96, wide=1.02)]),
        "sleeping": dict(play="rest", still=0, ms=[1200, 1400, 1200], frames=[
            anar("sleep", "small", droop=True, left="hip", right="hip", high=.92, wide=1.04),
            anar("sleep", "small", droop=True, left="hip", right="hip", high=.95, wide=1.02),
            anar("sleep", "small", droop=True, left="hip", right="hip", high=.92, wide=1.04)]),
        "greets": dict(play="once", still=1, ms=[180, 200, 180, 200, 300], frames=[
            anar("happy", "wide", right="up"), anar("happy", "wide", right="high", turn=2), anar("happy", "wide", right="wave"),
            anar("happy", "wide", right="high", turn=2), rest]),
        "held": dict(play="loop", still=0, ms=300, frames=[
            anar("wide", "small", left="up", right="up", dy=-10, turn=-3, about=(96, 60)),
            anar("wide", "small", left="up", right="up", dy=-10, turn=3, about=(96, 60))]),
        "listening": dict(play="loop", still=0, ms=[900, 600], frames=[
            anar(right="ear", say="small", turn=3, look=(2, 0)), anar(right="ear", say="small", turn=4, look=(2, 0), lean=4)]),
        "speaking": dict(play="loop", still=1, ms=200, frames=[
            anar(say="small", right="front"), anar(say="talk", right="front"), anar(say="wide", right="hip"),
            anar(say="talk", right="hip")]),
    }


# ---- Pebble, a stone with moss -------------------------------------------------------------------------------------

STONE, MOSS, LEAF = "#929aa3", "#6d9a43", "#a3cf57"
PEBBLE_BODY = "M22 152C19 123 44 100 82 95C122 89 164 104 171 139C176 167 152 184 98 184C48 184 25 176 22 152Z"
# The stones it piles up: where, how large, how light.
PILE = [(101, 87, 24, 9.5, .10), (97, 71, 18, 8, .22), (101, 57.5, 12.5, 6.5, .02)]


def pebble_sprout(up=0, lean=0, flower=False, flat=False):
    x, y = 58, 92
    if flat:
        inside = (stroke(f"M{x} {y}C{x - 2} {y - 8} {x - 10} {y - 11} {x - 18} {y - 8}", LEAF, 3.4)
                  + path(f"M{x - 16} {y - 8}C{x - 26} {y - 14} {x - 34} {y - 8} {x - 38} {y + 2}C{x - 28} {y + 4} {x - 19} {y + 1} {x - 16} {y - 8}Z", LEAF))
        return pose(inside, turn=lean, about=(x, y))
    top = y - 16 - up
    inside = stroke(f"M{x} {y}Q{x + 2} {n(top + 8)} {x} {n(top)}", LEAF, 3.6)
    inside += path(f"M{x} {n(top)}C{x - 6} {n(top - 14)} {x - 18} {n(top - 15)} {x - 25} {n(top - 10)}C{x - 20} {n(top + 1)} {x - 10} {n(top + 5)} {x} {n(top)}Z", LEAF)
    inside += path(f"M{x} {n(top)}C{x + 4} {n(top - 16)} {x + 15} {n(top - 20)} {x + 24} {n(top - 17)}C{x + 21} {n(top - 4)} {x + 11} {n(top + 3)} {x} {n(top)}Z", LEAF)
    inside += path(f"M{x} {n(top)}C{x + 8} {n(top - 5)} {x + 16} {n(top - 11)} {x + 24} {n(top - 17)}C{x + 21} {n(top - 4)} {x + 11} {n(top + 3)} {x} {n(top)}Z", "#000", fill_opacity=".12")
    if flower:
        cy = top - 13
        inside += "".join(oval(x + 7 * math.cos(math.radians(a)), cy + 7 * math.sin(math.radians(a)), 5, fill="#fff3f6",
                               stroke="#c77f96", stroke_opacity=".5", stroke_width=1) for a in range(-90, 270, 72))
        inside += oval(x, cy, 4.6, fill="#ffc94d")
    return pose(inside, turn=lean, about=(x, y))


def pebble_stone(x, y, rx, ry, light, turn=0):
    t = f"rotate({turn} {n(x)} {n(y)})" if turn else None
    return tag("g", oval(x, y, rx, ry, fill=STONE, stroke="#20262c", stroke_opacity=".35", stroke_width=2)
               + oval(x, y, rx, ry, fill="#fff", fill_opacity=f"{light:g}")
               + oval(x - rx * .3, y - ry * .35, rx * .4, ry * .28, fill="#fff", fill_opacity=".3"), transform=t)


def pebble(eye="open", say="small", look=(0, 0), pile=0, lift=None, up=0, lean=0, flower=False, flat=False, over="", under="",
           shift=(0, 0, 0), **move):
    stones = "".join(pebble_stone(x + s, y, rx, ry, l) for (x, y, rx, ry, l), s in zip(PILE[:pile], shift))
    if lift is not None:
        x, y, rx, ry, l = PILE[pile]
        stones += pebble_stone(x + lift[0], y - lift[1], rx, ry, l, lift[2] if len(lift) > 2 else 0)
    specks = "".join(oval(x, y, r, fill="#20262c", fill_opacity=".22") for x, y, r in
                     ((45, 160, 2), (54, 168, 1.6), (146, 128, 2), (153, 141, 1.5), (139, 168, 2.2), (150, 160, 1.4), (108, 173, 1.6)))
    moss = ("M36 118C42 104 60 95 84 92C104 89 124 92 138 100C141 106 136 111 130 107C127 116 117 116 114 108C110 118 98 119 95 110"
            "C90 121 77 121 74 112C69 124 57 124 55 115C50 124 38 126 36 118Z")
    body = (path(PEBBLE_BODY, STONE, stroke="#20262c", stroke_opacity=".4", stroke_width=2.5)
            + path("M171 139C176 167 152 184 98 184C64 184 42 181 31 172C96 178 142 164 150 113C162 119 169 128 171 139Z", "#000",
                   fill_opacity=".14")
            + stroke("M33 137C48 131 62 131 72 134M129 134C141 130 154 131 166 136", "#fff", 3, stroke_opacity=".3")
            + specks + path(moss, MOSS, stroke="#24380f", stroke_opacity=".3", stroke_width=2)
            + "".join(oval(x, y, r, fill="#fff", fill_opacity=".2") for x, y, r in ((62, 103, 3), (84, 99, 2.4), (106, 99, 3), (124, 102, 2)))
            + pebble_sprout(up, lean, flower, flat) + stones
            + cheeks(97, 156, 37, "#e79a8f", .95) + eyes(eye, 97, 143, 21, .98, look=look) + mouth(say, 97, 153, .95))
    return file(under + shadow(70) + pose(body, **move) + over)


def pebble_states():
    rest = pebble()
    fallen = lambda a: "".join(pebble_stone(*p) for p in a)
    return {
        "idle": dict(play="rest", still=0, ms=[700, 160, 600, 900, 500], frames=[
            rest, pebble("blink"), rest, pebble(lean=6, look=(2, 0)), rest]),
        "thinking": dict(play="loop", still=0, ms=[900, 700, 900, 700], frames=[
            pebble(look=(3, -4), say="side", lean=8), pebble(look=(1, -4), say="side"), pebble(look=(-3, -4), say="side", lean=-8),
            pebble(look=(1, -4), say="side")]),
        "working": dict(play="loop", still=4, ms=[300, 300, 300, 300, 300, 300, 700], frames=[
            pebble(look=(1, -4), say="flat", pile=0, lift=(14, 26, 12)), pebble(look=(0, -4), say="flat", pile=1, high=.985, wide=1.01),
            pebble(look=(1, -4), say="flat", pile=1, lift=(-12, 24, -14)), pebble(look=(0, -4), say="flat", pile=2, high=.985, wide=1.01),
            pebble(look=(1, -5), say="flat", pile=2, lift=(10, 20, 12)), pebble(look=(0, -5), say="flat", pile=3, high=.985, wide=1.01),
            pebble(say="smile", pile=3)]),
        "asks": dict(play="once", still=2, ms=[200, 220, 260, 260, 400], frames=[
            pebble("wide", "o", up=6), pebble("wide", "o", up=16, lean=6, turn=-2), pebble("wide", "o", up=20, lean=-6, turn=2),
            pebble("wide", "o", up=20, lean=6, turn=-2), pebble("wide", "small", up=18)]),
        "done": dict(play="once", still=2, ms=[200, 200, 260, 500], frames=[
            pebble("happy", "smile", pile=3, up=4, high=.97, wide=1.02), pebble("happy", "wide", pile=3, up=9, dy=-5),
            pebble("happy", "wide", pile=3, up=10, flower=True, over=spark(150, 60, 9, "#ffc94d") + spark(166, 84, 6, "#ffc94d")),
            pebble("happy", "wide", pile=3, up=10, flower=True)]),
        "failed": dict(play="once", still=3, ms=[220, 200, 220, 500], frames=[
            pebble("wide", "flat", pile=3, shift=(1, 6, 13)),
            pebble("wide", "o", pile=1, shift=(3,), over=fallen([(150, 92, 18, 8, .22, 40), (164, 118, 12.5, 6.5, .02, 70)])),
            pebble("sad", "sad", flat=True, look=(3, 3), over=fallen([(174, 172, 12, 7, .22, 12), (22, 177, 12.5, 6.5, .02, -8)])),
            pebble("sad", "sad", flat=True, look=(3, 4), high=.97, wide=1.01,
                   over=fallen([(174, 176, 12, 7, .22, 0), (18, 177, 12.5, 6.5, .02, 0)]))]),
        "sleeping": dict(play="rest", still=0, ms=[1500, 1700, 1500], frames=[
            pebble("sleep", "small", flat=True, high=.96, wide=1.01), pebble("sleep", "small", flat=True, high=.98),
            pebble("sleep", "small", flat=True, high=.96, wide=1.01)]),
        "greets": dict(play="once", still=1, ms=[240, 260, 260, 400], frames=[
            pebble("happy", "smile", up=6, lean=12, turn=2), pebble("happy", "wide", up=8, lean=-14, turn=-2),
            pebble("happy", "wide", up=8, lean=14, turn=2), pebble("happy", "smile", up=4)]),
        "held": dict(play="loop", still=0, ms=400, frames=[
            pebble("wide", "flat", dy=-8, turn=-2, lean=-10), pebble("wide", "flat", dy=-8, turn=2, lean=10)]),
        "listening": dict(play="loop", still=0, ms=[1000, 700], frames=[
            pebble(up=8, lean=10, turn=2, look=(2, 0)), pebble(up=9, lean=14, turn=2, look=(2, 0))]),
        "speaking": dict(play="loop", still=1, ms=240, frames=[pebble(say="small"), pebble(say="talk"), pebble(say="wide", lean=4)]),
    }


# ---- Fanoos, a lantern ---------------------------------------------------------------------------------------------

BRASS, GLASS, FLAME = "#d79a34", "#cfe8ee", "#ff8b2b"


def fanoos_flame(tall, lean=0, ember=False):
    base = 115
    if ember:
        return (oval(96, base - 4, 7, 3.6, fill="#6b4a3a") + oval(96, base - 5, 4, 2.2, fill=FLAME))
    top = base - tall
    wide = 7 + tall * .13
    d = (f"M96 {n(top)}C{n(96 + wide * .5)} {n(top + tall * .34)} {n(96 + wide)} {n(base - tall * .4)} {n(96 + wide)} {n(base - wide * .8)}"
         f"C{n(96 + wide)} {n(base + 1)} {n(96 - wide)} {n(base + 1)} {n(96 - wide)} {n(base - wide * .8)}"
         f"C{n(96 - wide)} {n(base - tall * .4)} {n(96 - wide * .4)} {n(top + tall * .4)} 96 {n(top)}Z")
    core = (f"M96 {n(base - tall * .55)}C{n(96 + wide * .6)} {n(base - tall * .25)} {n(96 + wide * .55)} {n(base - 1)} 96 {n(base - 1)}"
            f"C{n(96 - wide * .55)} {n(base - 1)} {n(96 - wide * .6)} {n(base - tall * .25)} 96 {n(base - tall * .55)}Z")
    return pose(path(d, FLAME) + path(core, "#ffe79a"), turn=lean, about=(96, base))


def star8(x, y, r, color, **a):
    """The star of eight points: two squares, one on its corner."""
    pts = []
    for i in range(16):
        k = r if i % 2 == 0 else r * .765
        t = math.radians(i * 22.5 - 90)
        pts.append(f"{n(x + k * math.cos(t))} {n(y + k * math.sin(t))}")
    return path("M" + "L".join(pts) + "Z", color, **a)


def fanoos(eye="open", say="smile", look=(0, 0), tall=30, lean=0, ember=False, glow=.5, swing=0, smoke=0, over="", under="", **move):
    edge = dict(stroke="#4a2c08", stroke_opacity=".45", stroke_width=2.5, stroke_linejoin="round")
    light = ""
    if glow and not ember:
        light = "".join(oval(96, 94, r, r * .92, fill=FLAME, fill_opacity=f"{glow * k:.2f}") for r, k in ((58, .16), (48, .22), (39, .3)))
    puffs = ""
    if smoke:
        puffs = "".join(oval(x, y, r, fill="#8d939b", fill_opacity=f"{o:g}") for x, y, r, o in
                        [(99, 96, 5, .7), (93, 86, 6.5, .6), (100, 76, 7, .45)][:smoke])
    glass = "M66 65H126C137 78 137 104 124 117H68C55 104 55 78 66 65Z"
    lamp = (light
            # The ring it hangs by.
            + tag("circle", cx=96, cy=20, r=10, fill="none", stroke=BRASS, stroke_width=5.5)
            + tag("circle", cx=96, cy=20, r=10, fill="none", stroke="#000", stroke_width=5.5, stroke_opacity=".12")
            # The glass, what burns in it, and the wires around it.
            + path(glass, GLASS, fill_opacity=".5", stroke=BRASS, stroke_width=3) + fanoos_flame(tall, lean, ember) + puffs
            + stroke("M82 66C75 80 75 103 83 116M110 66C117 80 117 103 109 116", BRASS, 2.6)
            + stroke("M70 76C67 86 67 94 70 102", "#fff", 4, stroke_opacity=".7")
            # The roof.
            + path("M60 62C66 46 82 42 88 32H104C110 42 126 46 132 62Z", BRASS, **edge)
            + path("M104 32C110 42 126 46 132 62H112C112 48 104 42 100 32Z", "#000", fill_opacity=".14")
            + star8(96, 51, 6.5, "#fff3cf", fill_opacity=".9")
            + tag("rect", x=55, y=59, width=82, height=9, rx=4.5, fill=BRASS, **edge)
            # The body, with the face on it.
            + path("M62 118H130C148 126 153 142 146 157C141 168 128 173 96 173C64 173 51 168 46 157C39 142 44 126 62 118Z", BRASS, **edge)
            + path("M130 118C148 126 153 142 146 157C141 168 128 173 96 173C82 173 71 172 63 169C112 172 134 152 124 118Z", "#000",
                   fill_opacity=".14")
            + stroke("M60 126C53 132 51 140 52 148", "#fff", 4.5, stroke_opacity=".45")
            + tag("rect", x=59, y=113, width=74, height=9, rx=4.5, fill=BRASS, **edge)
            + "".join(oval(x, 180, 7, 4.4, fill=BRASS, **edge) for x in (68, 124))
            + tag("rect", x=56, y=170, width=80, height=8, rx=4, fill=BRASS, **edge)
            + cheeks(96, 153, 33, "#f07a4a") + eyes(eye, 96, 141, 19, 1, ink="#33200c", look=look)
            + mouth(say, 96, 151, .95, ink="#33200c"))
    lamp = pose(lamp, turn=swing, about=(96, 12))
    return file(under + shadow(48) + pose(lamp, **move) + over)


def fanoos_states():
    rest = fanoos()
    return {
        "idle": dict(play="rest", still=0, ms=[400, 300, 130, 300, 400, 400], frames=[
            rest, fanoos(tall=33, lean=3), fanoos("blink", tall=30, lean=-2), fanoos(tall=32, lean=-3), fanoos(look=(3, -1), tall=29),
            rest]),
        "thinking": dict(play="loop", still=0, ms=[500, 400, 500, 400], frames=[
            fanoos(look=(3, -4), say="side", tall=17, glow=.35, lean=5), fanoos(look=(1, -4), say="side", tall=20, glow=.4),
            fanoos(look=(-3, -4), say="side", tall=17, glow=.35, lean=-5), fanoos(look=(1, -4), say="side", tall=21, glow=.4)]),
        "working": dict(play="loop", still=0, ms=200, frames=[
            fanoos(say="flat", tall=t, lean=l, glow=g) for t, l, g in ((40, 4, .8), (44, -2, .9), (41, -6, .8), (46, 1, .95), (42, 6, .85),
                                                                      (45, -3, .9))]),
        "asks": dict(play="once", still=1, ms=[180, 260, 180, 260, 180, 260, 400], frames=[
            fanoos("wide", "o", tall=36, swing=3), fanoos("wide", "o", tall=38, swing=7, lean=-8), fanoos("wide", "o", tall=36),
            fanoos("wide", "o", tall=38, swing=-7, lean=8), fanoos("wide", "o", tall=36), fanoos("wide", "o", tall=38, swing=5, lean=-6),
            fanoos("wide", "small", tall=36)]),
        "done": dict(play="once", still=2, ms=[160, 180, 260, 200, 400], frames=[
            fanoos("happy", "smile", tall=34, high=.96, wide=1.03), fanoos("happy", "wide", tall=44, glow=.9, dy=-4),
            fanoos("happy", "wide", tall=47, glow=1, dy=-6, over=spark(28, 60, 10, "#ffc94d") + spark(166, 52, 11, "#ffc94d")
                   + spark(154, 86, 6, "#ffc94d") + spark(40, 90, 6, "#ffc94d")),
            fanoos("happy", "wide", tall=44, glow=.9, dy=-2), fanoos("happy", "wide", tall=38, glow=.7)]),
        "failed": dict(play="once", still=3, ms=[200, 220, 260, 500], frames=[
            fanoos("wide", "flat", tall=14, lean=10, glow=.3), fanoos("wide", "o", ember=True, smoke=1),
            fanoos("sad", "sad", ember=True, smoke=2, look=(0, 3)), fanoos("sad", "sad", ember=True, smoke=3, look=(0, 4), high=.98)]),
        "sleeping": dict(play="rest", still=0, ms=[1300, 1500, 1300], frames=[
            fanoos("sleep", "small", ember=True, high=.97, wide=1.01), fanoos("sleep", "small", ember=True),
            fanoos("sleep", "small", ember=True, high=.97, wide=1.01)]),
        "greets": dict(play="once", still=1, ms=[200, 260, 260, 400], frames=[
            fanoos("happy", "smile", tall=34, swing=4), fanoos("happy", "wide", tall=38, swing=-5, lean=6),
            fanoos("happy", "wide", tall=38, swing=5, lean=-6), fanoos("happy", "smile", tall=33)]),
        "held": dict(play="loop", still=0, ms=300, frames=[
            fanoos("wide", "small", tall=30, swing=-6, lean=8, dy=-5), fanoos("wide", "small", tall=30, swing=6, lean=-8, dy=-5)]),
        "listening": dict(play="loop", still=0, ms=[900, 600], frames=[
            fanoos(say="small", tall=26, swing=3, look=(2, 0)), fanoos(say="small", tall=28, swing=3, look=(2, 0), lean=3)]),
        "speaking": dict(play="loop", still=1, ms=200, frames=[
            fanoos(say="small", tall=30), fanoos(say="talk", tall=34, glow=.6), fanoos(say="wide", tall=36, glow=.65, lean=3),
            fanoos(say="talk", tall=32, glow=.6)]),
    }


# ---- the packs -----------------------------------------------------------------------------------------------------

def words(en, fa):
    return {"en": en, "fa": fa}


PETS = {
    "anar": dict(
        name=words("Anar", "انار"), description=words(
            "A pomegranate with its crown for hair. Its seeds light up one by one while it works.",
            "اناری که تاجش موی اوست. وقتی کار می‌کند دانه‌هایش یکی‌یکی روشن می‌شوند."),
        palette=[("skin", words("Skin", "پوست"), SKIN), ("crown", words("Crown", "تاج"), CROWN), ("seeds", words("Seeds", "دانه‌ها"), SEED)],
        looks=[("ruby", words("Ruby", "یاقوتی"), {}),
               ("night", words("Night", "شب"), {"skin": "#5c4a9e", "crown": "#e8a24a", "seeds": "#c2316b"}),
               ("honey", words("Honey", "عسلی"), {"skin": "#e2a33c", "crown": "#c85f3a", "seeds": "#a3203a"}),
               ("green", words("Unripe", "کال"), {"skin": "#7fa650", "crown": "#d98a4a", "seeds": "#d9687c"})],
        states=anar_states),
    "pebble": dict(
        name=words("Pebble", "سنگ‌ریزه"), description=words(
            "A stone with moss on it. It hardly moves; while it works it piles up small stones.",
            "سنگی با کمی خزه. کم تکان می‌خورد و وقتی کار می‌کند سنگ‌های کوچک را روی هم می‌چیند."),
        palette=[("stone", words("Stone", "سنگ"), STONE), ("moss", words("Moss", "خزه"), MOSS), ("leaf", words("Leaf", "برگ"), LEAF)],
        looks=[("river", words("River", "رودخانه"), {}),
               ("slate", words("Slate", "لوح"), {"stone": "#5f6f86", "moss": "#4f8f7a", "leaf": "#8fd0b0"}),
               ("sand", words("Sand", "شن"), {"stone": "#c4a67c", "moss": "#8a9440", "leaf": "#c3cf5a"}),
               ("autumn", words("Autumn", "پاییز"), {"stone": "#8b8580", "moss": "#b5702c", "leaf": "#e0a33a"})],
        states=pebble_states),
    "fanoos": dict(
        name=words("Fanoos", "فانوس"), description=words(
            "A brass lantern. Its flame is small while it thinks and tall while it works.",
            "فانوسی برنجی. شعله‌اش وقتی فکر می‌کند کوچک و وقتی کار می‌کند بلند است."),
        palette=[("brass", words("Brass", "برنج"), BRASS), ("glass", words("Glass", "شیشه"), GLASS), ("flame", words("Flame", "شعله"), FLAME)],
        looks=[("brass", words("Brass", "برنجی"), {}),
               ("copper", words("Copper", "مسی"), {"brass": "#c4703f", "glass": "#f0dcc0"}),
               ("turquoise", words("Turquoise", "فیروزه‌ای"), {"brass": "#2fa3a0", "glass": "#e0f2ea", "flame": "#ffa63c"}),
               ("silver", words("Silver", "نقره‌ای"), {"brass": "#9aa5b1", "glass": "#dbe6f7", "flame": "#5aa9ff"})],
        states=fanoos_states),
}


def pack(pet, p):
    """The files of one pack, by their names in it."""
    files, states = {}, {}
    drawn = {}  # a picture drawn before is not written again
    for state, s in p["states"]().items():
        names = []
        for i, svg in enumerate(s["frames"]):
            if svg not in drawn:
                drawn[svg] = f"{state}/{i + 1}.svg"
                files[drawn[svg]] = svg
            names.append(drawn[svg])
        states[state] = {"frames": names, "ms": s["ms"], "play": s["play"], "still": s["still"]}
    about = {
        "format": 1, "id": pet, "publisher": "codearena", "version": "1.0.0", "name": p["name"], "description": p["description"],
        "author": {"name": "Code Arena", "url": "https://github.com/Binchitects/code-arena"}, "license": "MIT",
        "credits": "Drawn for Code Arena.", "canvas": {"width": SIDE, "height": SIDE, "ground": GROUND},
        "palette": [{"id": i, "name": w, "color": c} for i, w, c in p["palette"]],
        "looks": [{"id": i, "name": w, "colors": c} for i, w, c in p["looks"]], "states": states,
    }
    files["pet.json"] = json.dumps(about, ensure_ascii=False, indent=2) + "\n"
    return files


def table(packs):
    out = ["//! The characters built in, as `scripts/make-pets.py` writes this file and them: do not edit either by hand.", "",
           "use crate::pack::Files;", "", "/// A pack's files, by their paths in it.", "type Pack = &'static [(&'static str, &'static [u8])];", "",
           "/// The packs, the first being the one a PET has until another is chosen.", "const PETS: &[(&str, Pack)] = &["]
    for pet, files in packs.items():
        out += ["    (", f'        "{pet}",', "        &["]
        for name in sorted(files):
            line = f'            ("{name}", include_bytes!("../pets/{pet}/{name}")),'
            out.append(line)
        out += ["        ],", "    ),"]
    out += ["];", "", "/// What `code-arena pet new` begins a character with.", "pub const EXAMPLE: &[(&str, &str)] = &["]
    for f in sorted((OUT.parent / "example").rglob("*")):
        if f.is_file():
            name = f.relative_to(OUT.parent / "example").as_posix()
            out.append(f'    ("{name}", include_str!("../example/{name}")),')
    out += ["];", "", "pub fn ids() -> impl Iterator<Item = &'static str> {", "    PETS.iter().map(|(id, _)| *id)", "}", "",
            "pub fn files(id: &str) -> Option<Files> {", "    let (_, files) = PETS.iter().find(|(own, _)| *own == id)?;",
            "    Some(files.iter().map(|(name, content)| (name.to_string(), content.to_vec())).collect())", "}", ""]
    return "\n".join(out)


def main():
    packs = {pet: pack(pet, p) for pet, p in PETS.items()}
    want = {OUT / pet / name: text for pet, files in packs.items() for name, text in files.items()}
    want[TABLE] = table(packs)
    there = {f for f in OUT.rglob("*") if f.is_file()}
    old = sorted(there - set(want))
    if "--check" in sys.argv[1:]:
        wrong = old + [f for f, text in want.items() if not f.is_file() or f.read_text(encoding="utf-8") != text]
        for f in wrong:
            print(f"not as make-pets.py writes it: {f.relative_to(ROOT)}", file=sys.stderr)
        return 1 if wrong else 0
    for f in old:
        f.unlink()
    for f, text in want.items():
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(text, encoding="utf-8", newline="\n")
    for pet, files in packs.items():
        print(f"{pet}: {len(files) - 1} drawings, {sum(len(t.encode()) for t in files.values()) // 1024} KB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
