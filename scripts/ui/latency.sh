#!/bin/sh
# How long the native window takes to answer: for each action, the time from the input to the first picture of the
# screen that differs where the action shows, the median of five; then the window's CPU at rest and over a burst of
# typing. It drives the window off-screen (scripts/ui-test.sh, from a fresh start) and runs this checkout's build.
#
#   scripts/ui/latency.sh       # prints the table, and keeps it (with each sample) in target/ui/latency.json
#
# Run it from the checkout's root, after building (scripts/in-builder.sh cargo build --bin code-arena), on the build
# before a change and on the one after. In the table, -1 is an action the build lacks and -2 one the window did not
# answer within 3 s (in most of the five tries); the median is of the tries answered, and the ones not answered (a
# click the window dropped) are counted beside it. Pictures of what each action showed go to target/ui/latency/.
#
# How it measures: inside the container the input goes in through XTest, and the region of the screen the action
# changes is read again and again (XGetImage, a few milliseconds apart). Before each input the region is watched for
# a while and each picture it shows by itself (a caret's blink, a spinner) is noted; the answer is the first picture
# that is none of them. The window draws with tiny-skia on a virtual screen, so the times include drawing on the CPU,
# slower than the GPU a desktop draws with; what costs here costs there too.
#
# Tooltips are hovered on five different buttons (one each), since a tooltip left open would hide the next one; the
# time for one to go once the pointer leaves is measured too. A message to the agent is measured on a fresh window
# each time (the first message of a new thread), so the place its answer starts is the same on every build.
set -eu
u=scripts/ui-test.sh
mkdir -p target/ui/latency
py=target/ui/latency.py
rm -f target/ui/latency-*.json

# Where things are. The agent's box stands in the middle of an empty thread in builds that greet ("What should we
# work on?"), at the bottom in the older ones; the buttons over the Explorer moved too. A tooltip is asked of three
# buttons of the activity bar and two over the Explorer.
if grep -rqs "What should we work on" crates/ca-native/src; then box='[1000, 300]' box_r='[915, 285, 350, 25]' top=168
else box='[1000, 719]' box_r='[915, 707, 350, 25]' top=217; fi
layout=$(cat <<JSON
{"rest": [600, 450],
 "explorer": {"long": [90, 147], "file_a": [90, 191], "new": [[90, 213], [90, 235], [90, 257], [90, 279], [90, 301]]},
 "editor": {"click": [700, 142], "line": [330, 132, 480, 20], "text": [330, 90, 480, 440], "wheel_at": [600, 300]},
 "chat": {"click": $box, "box": $box_r, "question": [1150, 78, 120, 42], "strip": [910, 140, 240, 45]},
 "palette": [345, 10, 590, 35],
 "side": {"title": [55, 42, 120, 20], "explorer": [23, 58], "search": [23, 106], "changes": [23, 154]},
 "tooltips": [[23, 202], [23, 706], [23, 754], [$top, 52], [$((top + 24)), 52]]}
JSON
)

cat >"$py" <<'PY'
import ctypes
import ctypes.util
import json
import os
import statistics
import subprocess
import sys
import time
import zlib

REPS = 5
TIMEOUT = 3.0
WATCH = 1.2  # how long a region is watched before an input: over two of a caret's blinks (500 ms each)

X = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
T = ctypes.CDLL(ctypes.util.find_library("Xtst") or "libXtst.so.6")
C = ctypes.CDLL(None)
X.XOpenDisplay.restype = ctypes.c_void_p
X.XDefaultRootWindow.restype = ctypes.c_ulong
X.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
X.XGetImage.restype = ctypes.c_void_p
X.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int, ctypes.c_uint, ctypes.c_uint,
                        ctypes.c_ulong, ctypes.c_int]
X.XFree.argtypes = [ctypes.c_void_p]
X.XFlush.argtypes = [ctypes.c_void_p]
X.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
X.XStringToKeysym.restype = ctypes.c_ulong
X.XStringToKeysym.argtypes = [ctypes.c_char_p]
X.XKeysymToKeycode.restype = ctypes.c_ubyte
X.XKeysymToKeycode.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
X.XSetInputFocus.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_ulong]
T.XTestFakeKeyEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
T.XTestFakeButtonEvent.argtypes = [ctypes.c_void_p, ctypes.c_uint, ctypes.c_int, ctypes.c_ulong]
T.XTestFakeMotionEvent.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_ulong]
C.free.argtypes = [ctypes.c_void_p]


class XImage(ctypes.Structure):
    _fields_ = [("width", ctypes.c_int), ("height", ctypes.c_int), ("xoffset", ctypes.c_int), ("format", ctypes.c_int),
                ("data", ctypes.c_void_p), ("byte_order", ctypes.c_int), ("bitmap_unit", ctypes.c_int),
                ("bitmap_bit_order", ctypes.c_int), ("bitmap_pad", ctypes.c_int), ("depth", ctypes.c_int),
                ("bytes_per_line", ctypes.c_int), ("bits_per_pixel", ctypes.c_int)]


L = json.loads(sys.argv[1])
mode = sys.argv[2]
OUT = "/src/target/ui"

d = ctypes.c_void_p(X.XOpenDisplay(None))
if not d.value:
    sys.exit("no X display")
root = X.XDefaultRootWindow(d)


def main_window():
    ids = subprocess.run(["xdotool", "search", "--name", "Code Arena$"], capture_output=True, text=True).stdout.split()
    for w in ids:
        n = subprocess.run(["xdotool", "getwindowname", w], capture_output=True, text=True).stdout.strip()
        if "—" not in n:
            return int(w)
    sys.exit("no main window")


def grab(r):
    """The pixels (BGRA) of a region of the screen (x, y, w, h): menus and floating windows too."""
    x, y, w, h = r
    p = X.XGetImage(d, root, x, y, w, h, 0xFFFFFFFF, 2)
    im = ctypes.cast(p, ctypes.POINTER(XImage)).contents
    raw = ctypes.string_at(im.data, im.bytes_per_line * h)
    C.free(im.data)
    X.XFree(p)
    return raw


def state(r):
    return zlib.crc32(grab(r))


BRIGHT = bytes(1 if v > 170 else 0 for v in range(256))


def bright(raw):
    """How many pixels are light (text in the dark theme's foreground; dim text, like a "Working..." line, is not)."""
    return raw[1::4].translate(BRIGHT).count(1)


def png(r, name):
    import struct
    x, y, w, h = r
    raw = grab(r)
    bpl = len(raw) // h
    rows = []
    for j in range(h):
        s = raw[j * bpl:j * bpl + w * 4]
        px = bytearray(w * 3)
        px[0::3], px[1::3], px[2::3] = s[2::4], s[1::4], s[0::4]
        rows.append(b"\0" + bytes(px))
    ch = lambda k, b: struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b) & 0xFFFFFFFF)
    open(f"{OUT}/latency/{name}.png", "wb").write(
        b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + ch(b"IDAT", zlib.compress(b"".join(rows), 1)) + ch(b"IEND", b""))


def flush():
    X.XFlush(d)


NAMES = {"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L", " ": "space"}


def key(combo):
    """Presses keys as xdotool names them: ctrl+shift+p, Return, x."""
    codes = [X.XKeysymToKeycode(d, X.XStringToKeysym(NAMES.get(k, k).encode())) for k in combo.split("+")]
    for c in codes:
        T.XTestFakeKeyEvent(d, c, 1, 0)
    for c in reversed(codes):
        T.XTestFakeKeyEvent(d, c, 0, 0)
    flush()


def type_text(s, gap=0.03):
    for ch in s:
        key(ch)
        time.sleep(gap)


def move(x, y):
    T.XTestFakeMotionEvent(d, -1, x, y, 0)
    flush()


def press(button=1):
    """A press and release where the pointer is."""
    T.XTestFakeButtonEvent(d, button, 1, 0)
    T.XTestFakeButtonEvent(d, button, 0, 0)
    flush()


def click(x, y):
    move(x, y)
    time.sleep(0.05)
    press()


def watch(r, secs=WATCH):
    seen = set()
    end = time.perf_counter() + secs
    while time.perf_counter() < end:
        seen.add(state(r))
        time.sleep(0.01)
    return seen


def measure(r, act, seen=None, until=None):
    """Milliseconds from act() to the first picture of region r that is not one it showed by itself (or, with until,
    the first that is one of those); None if none came within TIMEOUT."""
    if seen is None:
        seen = watch(r)
    t0 = time.perf_counter()
    act()
    while True:
        t = time.perf_counter()
        h = state(r)
        if (h in until) if until is not None else (h not in seen):
            return (t - t0) * 1000
        if t - t0 > TIMEOUT:
            return None
        time.sleep(0.002)


pid = int(open("/tmp/app.pid").read().strip())
HZ = os.sysconf("SC_CLK_TCK")


def ticks(task=None):
    f = open(f"/proc/{pid}/task/{task}/stat" if task else f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()
    return int(f[11]) + int(f[12])  # utime + stime


def cpu(secs, during=None):
    """The window's CPU over during() and then secs: a share of one core, for the process and for its main thread."""
    a, m, t0 = ticks(), ticks(pid), time.perf_counter()
    if during:
        during()
    time.sleep(secs)
    b, n, t1 = ticks(), ticks(pid), time.perf_counter()
    return {"process_pct": round(100 * (b - a) / HZ / (t1 - t0), 1),
            "main_thread_pct": round(100 * (n - m) / HZ / (t1 - t0), 1),
            "process_cpu_ms": round(1000 * (b - a) / HZ), "main_thread_cpu_ms": round(1000 * (n - m) / HZ),
            "seconds": round(t1 - t0, 1)}


samples = {}


def record(label, values):
    samples[label] = [None if v is None else round(v, 1) for v in values]
    print(f"  {label:48} {samples[label]}", file=sys.stderr, flush=True)


X.XSetInputFocus(d, main_window(), 1, 0)
X.XSync(d, 0)
rest = L["rest"]

if mode == "send":
    # A message to the agent from a fresh window: until it shows in the thread, and until the answer starts (the
    # first light text where the answer's first line goes; a dim "Working..." before it is not the answer).
    c = L["chat"]
    click(*c["click"])
    time.sleep(0.5)
    type_text("hello")
    move(*rest)
    time.sleep(0.8)
    seen_q, seen_s = watch(c["question"], 0.6), watch(c["strip"], 0.6)
    q = a = None
    t0 = time.perf_counter()
    key("Return")
    while time.perf_counter() - t0 < TIMEOUT and a is None:
        t = time.perf_counter()
        if q is None and state(c["question"]) not in seen_q:
            q = (t - t0) * 1000
        raw = grab(c["strip"])
        if zlib.crc32(raw) not in seen_s and bright(raw) >= 30:
            a = (t - t0) * 1000
        time.sleep(0.002)
    path = f"{OUT}/latency-send.json"
    got = json.load(open(path)) if os.path.exists(path) else {"question": [], "answer": []}
    png(c["strip"], f"answer-{len(got['answer'])}")
    got["question"].append(q)
    got["answer"].append(a)
    json.dump(got, open(path, "w"))
    print(f"  send: question {q}, answer {a}", file=sys.stderr, flush=True)
    sys.exit(0)

move(*rest)
time.sleep(5)  # the window's start (the project read, git asked) is over

# At rest: a file open, the pointer still over the editor.
click(*L["explorer"]["file_a"])
move(*rest)
time.sleep(3)
idle = cpu(10)
print(f"  idle {idle}", file=sys.stderr, flush=True)

# The editor: a character typed at the end of a line.
e = L["editor"]
click(*e["click"])
time.sleep(0.5)
record("type a character in the editor", [measure(e["line"], lambda: key("x")) for _ in range(REPS)])
png(e["line"], "editor-line")

# A burst of typing: 100 characters, 30 ms apart, and a second after it for the window to catch up.
burst = cpu(1.0, lambda: type_text("abcdefghij" * 10))
print(f"  burst {burst}", file=sys.stderr, flush=True)
time.sleep(0.5)

# The agent's box.
c = L["chat"]
click(*c["click"])
move(*rest)
time.sleep(0.5)
record("type a character in the chat box", [measure(c["box"], lambda: key("x")) for _ in range(REPS)])
png(c["box"], "chat-box")
type_text(["BackSpace"] * REPS, 0.05)

# The Command Palette.
click(*e["click"])
time.sleep(0.5)
vals = []
for i in range(REPS):
    vals.append(measure(L["palette"], lambda: key("ctrl+shift+p")))
    time.sleep(0.6)
    if i == 0:
        png(L["palette"], "palette")
    key("Escape")
    time.sleep(0.6)
record("open the Command Palette", vals)

# A file opened from the Explorer, five not open yet, each once (clicked at their left, where a tooltip left by the
# row above, which starts right of the pointer, does not reach).
ex = L["explorer"]
vals = []
for i, at in enumerate(ex["new"][:REPS]):
    vals.append(measure(e["text"], lambda: (move(*at), press())))
    move(*rest)
    time.sleep(0.6)
    if i == 0:
        png(e["text"], "opened")
record("open a file from the Explorer", vals)

# The editor scrolled, a wheel's step at a time, down then up.
click(*ex["long"])
move(*e["wheel_at"])
time.sleep(1.5)
vals = []
for i in range(REPS * 2):
    vals.append(measure(e["text"], lambda: press(5 if i % 2 == 0 else 4)))
    time.sleep(0.3)
record("scroll the editor (one wheel step)", vals)

# The side bar's views, by the activity bar (the pointer goes to the button and clicks at once), until the view's
# title changes: a click the window drops shows as no answer.
s = L["side"]
a, b, cc = [], [], []
for _ in range(REPS):
    for out, at in ((a, s["search"]), (b, s["changes"]), (cc, s["explorer"])):
        move(*rest)
        time.sleep(0.3)
        out.append(measure(s["title"], lambda: (move(*at), press())))
        time.sleep(0.3)
png(s["title"], "side")
record("side bar: Explorer -> Search", a)
record("side bar: Search -> Source Control", b)
record("side bar: Source Control -> Explorer", cc)

# Tooltips: the pointer onto a button until its tooltip shows (beside it, not the button's own hover), then the
# pointer away until it is gone.
shown, gone = [], []
for i, (bx, by) in enumerate(L["tooltips"][:REPS]):
    r = [bx + 19, by + 14, 140, 24]
    move(*rest)
    time.sleep(0.5)
    before = watch(r, 0.8)
    shown.append(measure(r, lambda: move(bx, by), before))
    time.sleep(0.5)
    png(r, f"tooltip-{i}")
    # A tooltip that did not show cannot go: no time for it (not the 0 ms of a region already as it was).
    gone.append(measure(r, lambda: move(*rest), set(), before) if shown[-1] is not None else None)
record("hover a button until its tooltip shows", shown)
record("pointer away until the tooltip is gone", gone)

json.dump({"samples": samples, "idle": idle, "burst": burst}, open(f"{OUT}/latency-actions.json", "w"))
PY

run() { $u sh "python3 /src/$py '$layout' $1"; }
fresh() {
  $u start >/dev/null
  # A file long enough to scroll, and five small ones to open (after README.md in the Explorer); the window started
  # again, so they are in the Explorer whatever the build.
  $u sh 'cd /tmp/work && i=1; while [ $i -le 400 ]; do echo "fn line_$i() -> u32 { let x = $i; x * 2 + 1 } // a line"; i=$((i + 1)); done >long.rs
    for i in 1 2 3 4 5; do j=1; while [ $j -le $((i * 4)) ]; do echo "file $i, line $j: some words to draw"; j=$((j + 1)); done >z$i.txt; done'
  $u restart
}

echo "the actions"
fresh
run all
echo "a message to the agent, from a fresh window each time"
i=0
while [ $i -lt 5 ]; do
  fresh
  sleep 3
  run send
  i=$((i + 1))
done
$u log | grep -i panicked && echo "the window panicked" >&2
$u stop

python3 - <<'PY'
import json, statistics
a = json.load(open("target/ui/latency-actions.json"))
s = json.load(open("target/ui/latency-send.json"))
samples = a["samples"]
samples["send a message: the question shows"] = s["question"]
samples["send a message: the answer starts drawing"] = s["answer"]
order = ["type a character in the editor", "type a character in the chat box", "open the Command Palette",
         "side bar: Explorer -> Search", "side bar: Search -> Source Control", "side bar: Source Control -> Explorer",
         "open a file from the Explorer", "scroll the editor (one wheel step)", "hover a button until its tooltip shows",
         "pointer away until the tooltip is gone", "send a message: the question shows",
         "send a message: the answer starts drawing"]
table, unanswered = {}, {}
for k in order:
    v = samples.get(k)
    got = [x for x in v or [] if x is not None]
    unanswered[k] = len(v or []) - len(got)
    if not v:
        table[k] = -1
    elif len(got) <= len(v) // 2:
        table[k] = -2
    else:
        table[k] = round(statistics.median(got), 1)  # of the tries answered; the others are counted apart
    print(f"{k:48} {table[k]:>8}  {unanswered[k]} unanswered  {v}")
i, b = a["idle"], a["burst"]
print(f"{'CPU at rest, 10 s (% of a core)':48} {i['process_pct']:>8}  main thread {i['main_thread_pct']}")
print(f"{'CPU over 100 keys in 3 s (ms of CPU)':48} {b['process_cpu_ms']:>8}  main thread {b['main_thread_cpu_ms']}, "
      f"{b['process_pct']}% of a core over {b['seconds']} s")
load = open("/proc/loadavg").read().split()[0]
print(f"{'the machine load at the end':48} {load:>8}")
json.dump({"table": table, "unanswered": unanswered, "samples": samples, "idle": i, "burst": b, "load": float(load)},
          open("target/ui/latency.json", "w"), indent=1)
PY
