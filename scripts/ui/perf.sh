#!/bin/sh
# A repeatable performance check of the native window: how soon it starts, how soon a key typed shows while output
# streams, how soon Stop stops, and how its memory grows over a long run. It drives the window off-screen
# (scripts/ui-test.sh, a fresh container for each part) with the fake model (scripts/ui/fake-model.py), and prints one
# JSON line per metric (kept in target/ui/perf-RENDERER.jsonl, with each sample, and pictures of what was measured in
# target/ui/perf-RENDERER/).
#
#   scripts/ui/perf.sh [all|startup|stop|typing|memory]
#
# Run it from the checkout's root after building the window. The numbers are meant for a release build: build one
# (scripts/in-builder.sh cargo build --release -p ca-cli --target x86_64-unknown-linux-gnu) and put it where
# scripts/ui-test.sh runs it (rm target/debug/code-arena; cp target/x86_64-unknown-linux-gnu/release/code-arena
# target/debug/). UI_GPU=1 draws with Floem's GPU renderer on Mesa's software GPU (lavapipe), else tiny-skia; both are
# the CPU's work on a virtual screen (Xvfb), so the times are slower than a desktop's GPU, but what costs here costs
# there too. PERF_IDLE (seconds, 600 by default) is how long the window is left alone at the end of the memory part;
# PERF_REPS (5) how many tries each time is the median of. Each measurement waits for the machine's load to be under
# 16 first.
#
# What each metric is:
#   startup.first_frame_ms     process start (the pid file's time, written just before the exec) to the first
#                              picture of the window that is not black
#   startup.chat_usable_ms     process start to the first character typed in the chat box seen drawn (a key is tried
#                              every 150 ms from the first frame on, each after the box held still for 60 ms)
#   startup.cold_*             the same for the first start in a new container (made by scripts/ui-test.sh start)
#   typing.{editor,chat}.idle_ms  a key typed in the editor (at the end of a line) or in the chat box to its character
#                              drawn (the line's light pixels grow by a character's: the caret is blue, so its blink
#                              does not count), nothing streaming
#   typing.{editor,chat}.burst_ms  the same for a key 20 ms after a "burst" answer is asked for (the window takes
#                              the whole answer in about 100 ms), counted when pressed before the answer was drawn
#   typing.{editor,chat}.flood_ms  the same for keys one after another while the terminal prints `seq 1 500000`,
#                              counted when pressed from the output's start (after a `sleep 1`) to its last change
#   typing.{burst,flood}_stream_ms how long that output took to be drawn, for scale
#   typing.{editor,chat}.after_ms  at rest again, with all that output kept in the thread and the terminal
#   stop.think.{button,escape}_ms Stop (the chat box's button, or Escape in the box) 2 s into a "think" turn, to the
#                              box's buttons back as they are with no turn (the turn shown stopped)
#   stop.build.shown_ms        "Stop job N" of the jobs bar 2-3 s into a "build" command (a job with no time limit:
#                              its turn ends at once, so the chat box's Stop does not apply), to its row shown stopped
#   stop.build.process_gone_ms the same click to the command's processes gone
#   memory.*                   the window's VmRSS (and VmHWM, RssAnon, its child processes) at start, after 20 bursts
#                              in one chat, after 200,000 terminal lines, after the idle time; the driver runs as
#                              threads of the same process (tokio-rt-worker), so its share of the memory cannot be
#                              told apart: its share of the CPU is given instead
set -eu
u=scripts/ui-test.sh
part=${1:-all}
reps=${PERF_REPS:-5}
idle=${PERF_IDLE:-600}
renderer=tiny-skia
[ "${UI_GPU:-}" = 1 ] && renderer=vger-lavapipe
mkdir -p target/ui/perf-$renderer
py=target/ui/perf.py
out=target/ui/perf-$renderer.jsonl
[ "$part" = all ] && : >"$out"
trap '$u stop 2>/dev/null || true' EXIT INT TERM

calm() {
  while [ "$(cut -d. -f1 /proc/loadavg)" -ge 16 ]; do
    echo "waiting for the load to fall under 16 ($(cut -d' ' -f1 /proc/loadavg))" >&2
    sleep 30
  done
}

cat >"$py" <<'PY'
import ctypes
import ctypes.util
import json
import os
import signal
import statistics
import struct
import subprocess
import sys
import time
import zlib

REPS = int(os.environ.get("PERF_REPS", "5"))
OUT = "/src/target/ui"
RENDERER = os.environ.get("PERF_RENDERER", "tiny-skia")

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
# A window gone between a search and a look at it is no reason to stop.
ERR = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)(lambda d, e: 0)
X.XSetErrorHandler(ERR)


class XImage(ctypes.Structure):
    _fields_ = [("width", ctypes.c_int), ("height", ctypes.c_int), ("xoffset", ctypes.c_int), ("format", ctypes.c_int),
                ("data", ctypes.c_void_p), ("byte_order", ctypes.c_int), ("bitmap_unit", ctypes.c_int),
                ("bitmap_bit_order", ctypes.c_int), ("bitmap_pad", ctypes.c_int), ("depth", ctypes.c_int),
                ("bytes_per_line", ctypes.c_int), ("bits_per_pixel", ctypes.c_int)]


d = ctypes.c_void_p(X.XOpenDisplay(None))
if not d.value:
    sys.exit("no X display")
root = X.XDefaultRootWindow(d)

# Where things are, the window at the screen's top left (1280 x 800), the dark theme.
REST = (200, 400)                      # the Explorer's empty space: nothing there answers a pointer
BOX_MID = (1000, 288)                  # the chat box in an empty thread (on its text line: a new chat's box takes
                                       # presses there only, at first)
BOX_MID_R = (915, 278, 350, 25)
BOX = (1080, 719)                      # the chat box once the thread has a message
BOX_R = (915, 707, 350, 25)
BUTTONS_R = (1228, 734, 38, 26)        # the box's Send / Stop buttons
STOP_AT = (1250, 746)
THREAD_R = (905, 70, 365, 400)
STATUS_R = (790, 780, 140, 18)         # the status bar's context count (the turn's usage, at its end)
TERM_AT = (600, 660)
TERM_R = (310, 575, 585, 195)
FILE_AT = (123, 147)                   # notes.txt in the Explorer
LINE_END = (800, 102)                  # past the end of the editor's first line
LINE_R = (330, 92, 480, 20)
STOP_JOB_COL = (1254, 420, 280)        # the column the jobs bar's "Stop job N" is looked for in (x, top, height)
STOP_JOB_BG = (bytes((36, 31, 28)), bytes((39, 33, 30)))  # its background (BGR) right of its words, and hovered
STOP_JOB_X = 1240


def grab(r):
    x, y, w, h = r
    p = X.XGetImage(d, root, x, y, w, h, 0xFFFFFFFF, 2)
    if not p:
        return b""
    im = ctypes.cast(p, ctypes.POINTER(XImage)).contents
    raw = ctypes.string_at(im.data, im.bytes_per_line * h)
    C.free(im.data)
    X.XFree(p)
    return raw


def state(r):
    return zlib.crc32(grab(r))


def bits(a, b):
    """How different two pictures of one region are (the bits that differ)."""
    if len(a) != len(b):
        return 1 << 30
    return bin(int.from_bytes(a, "little") ^ int.from_bytes(b, "little")).count("1")


LIGHT = bytes(1 if v > 160 else 0 for v in range(256))


def light(raw):
    """How many pixels are light in red (text in the dark theme; the blue caret is not)."""
    return raw[2::4].translate(LIGHT).count(1)


def png(r, name, raw=None):
    x, y, w, h = r
    raw = raw or grab(r)
    bpl = len(raw) // h
    rows = []
    for j in range(h):
        s = raw[j * bpl:j * bpl + w * 4]
        px = bytearray(w * 3)
        px[0::3], px[1::3], px[2::3] = s[2::4], s[1::4], s[0::4]
        rows.append(b"\0" + bytes(px))
    ch = lambda k, b: struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b) & 0xFFFFFFFF)
    open(f"{OUT}/perf-{RENDERER}/{name}.png", "wb").write(
        b"\x89PNG\r\n\x1a\n" + ch(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
        + ch(b"IDAT", zlib.compress(b"".join(rows), 1)) + ch(b"IEND", b""))


def flush():
    X.XFlush(d)


NAMES = {"ctrl": "Control_L", "shift": "Shift_L", "alt": "Alt_L", " ": "space", ";": "semicolon", "/": "slash"}


def key(combo):
    codes = [X.XKeysymToKeycode(d, X.XStringToKeysym(NAMES.get(k, k).encode())) for k in combo.split("+")]
    for c in codes:
        T.XTestFakeKeyEvent(d, c, 1, 0)
    for c in reversed(codes):
        T.XTestFakeKeyEvent(d, c, 0, 0)
    flush()


def type_text(s, gap=0.02):
    for ch in s:
        key(ch)
        time.sleep(gap)


def move(x, y):
    T.XTestFakeMotionEvent(d, -1, x, y, 0)
    flush()


def press(button=1):
    T.XTestFakeButtonEvent(d, button, 1, 0)
    T.XTestFakeButtonEvent(d, button, 0, 0)
    flush()


def click(x, y):
    move(x, y)
    time.sleep(0.05)
    press()


def watch(r, secs=1.2):
    """The pictures a region shows by itself (a caret's two blinks, 500 ms each)."""
    seen = set()
    end = time.perf_counter() + secs
    while time.perf_counter() < end:
        seen.add(state(r))
        time.sleep(0.01)
    return seen


def wait_until(r, ok, timeout):
    """Milliseconds until ok(picture of r), polled every 2 ms from now; None past timeout."""
    t0 = time.perf_counter()
    while True:
        t = time.perf_counter()
        if ok(grab(r)):
            return (t - t0) * 1000
        if t - t0 > timeout:
            return None
        time.sleep(0.002)


def main_window():
    ids = subprocess.run(["xdotool", "search", "--name", "Code Arena$"], capture_output=True, text=True).stdout.split()
    for w in ids:
        n = subprocess.run(["xdotool", "getwindowname", w], capture_output=True, text=True).stdout.strip()
        if "—" not in n:
            return int(w)
    return None


def focus():
    w = main_window()
    if w:
        X.XSetInputFocus(d, w, 1, 0)
        X.XSync(d, 0)


def app_pid():
    return int(open("/tmp/app.pid").read().strip())


def load():
    return float(open("/proc/loadavg").read().split()[0])


def emit(metric, values, workload, unit="ms", extra=None):
    """One JSON line: the median of the values that came, with each sample and how many did not come."""
    got = [v for v in values if v is not None]
    line = {"metric": metric, "unit": unit, "median": round(statistics.median(got), 1) if got else None,
            "min": round(min(got), 1) if got else None, "max": round(max(got), 1) if got else None,
            "n": len(got), "missed": len(values) - len(got),
            "samples": [None if v is None else round(v, 1) for v in values], "workload": workload,
            "renderer": RENDERER, "platform": "Linux, Docker, Xvfb 1600x1000x24", "load": load()}
    if extra:
        line.update(extra)
    s = json.dumps(line)
    print(s, flush=True)
    with open(f"{OUT}/perf-{RENDERER}.jsonl", "a") as f:
        f.write(s + "\n")


def emit_value(metric, value, workload, unit, extra=None):
    line = {"metric": metric, "unit": unit, "value": value, "workload": workload, "renderer": RENDERER,
            "platform": "Linux, Docker, Xvfb 1600x1000x24", "load": load()}
    if extra:
        line.update(extra)
    s = json.dumps(line)
    print(s, flush=True)
    with open(f"{OUT}/perf-{RENDERER}.jsonl", "a") as f:
        f.write(s + "\n")


def log(*a):
    print(" ", *a, file=sys.stderr, flush=True)


def turn_idle(idle_buttons, timeout=60):
    """Waits until the box's buttons are as they are with no turn."""
    return wait_until(BUTTONS_R, lambda raw: zlib.crc32(raw) in idle_buttons, timeout)


def send(text, at=BOX):
    click(*at)
    time.sleep(0.15)
    type_text(text)
    time.sleep(0.05)
    key("Return")


GREETING_R = (915, 160, 350, 30)       # "What should we work on?" over an empty thread


def first_message(metrics, workload):
    """The thread's first message; if the window does not draw it (the greeting still there 4 s on, its picture
    unchanged), the part's metrics are given as not measured and the part ends."""
    before = grab(GREETING_R)
    send("hello", BOX_MID)
    time.sleep(2.5)
    end = time.perf_counter() + 1.5
    while grab(GREETING_R) == before and time.perf_counter() < end:
        time.sleep(0.05)
    if grab(GREETING_R) != before:
        return
    png((0, 0, 1280, 800), f"{mode}-not-drawn")
    reason = "the window stopped drawing once a message was sent (the greeting still shown, its picture unchanged)"
    log(f"{mode}: {reason}")
    for m in metrics:
        emit_value(m, None, workload, None, {"measured": False, "reason": reason})
    sys.exit(0)


mode = sys.argv[1]
PARTS = {
    "stop": ["stop.think.button_ms", "stop.think.escape_ms", "stop.build.shown_ms", "stop.build.process_gone_ms"],
    "typing": [f"typing.{w}.{k}_ms" for k in ("idle", "burst", "flood", "after") for w in ("editor", "chat")]
    + ["typing.burst_stream_ms", "typing.flood_stream_ms"],
    "memory": ["memory.rss_kb.after_20_bursts", "memory.burst_duration_ms", "memory.rss_kb.after_200k_terminal_lines",
               "memory.rss_kb.after_idle", "cpu.idle_pct_after_long_run"],
}

# ---------------------------------------------------------------------------------------------------------------
if mode == "startup":
    # Waits for the window's pid file to be written anew (after the time given), then times the start from it.
    after = float(sys.argv[2])
    tag = sys.argv[3]
    end = time.time() + 60
    while True:
        try:
            st = os.stat("/tmp/app.pid")
            if st.st_mtime > after and open("/tmp/app.pid").read().strip():
                break
        except OSError:
            pass
        if time.time() > end:
            sys.exit("the window did not start")
        time.sleep(0.002)
    t0 = st.st_mtime
    late = time.time() - t0
    first = None
    win = None
    while time.time() - t0 < 30:
        if win is None:
            win = main_window()
        if win is not None:
            g = subprocess.run(["xdotool", "getwindowgeometry", "--shell", str(win)], capture_output=True,
                               text=True).stdout
            geo = dict(l.split("=", 1) for l in g.split())
            x, y, w, h = (int(geo.get(k, 0)) for k in ("X", "Y", "WIDTH", "HEIGHT"))
            if w > 100 and h > 100:
                raw = grab((x, y, min(w, 1280), min(h, 800)))
                # Not black: some sampled pixel carries colour (an unpainted window is all zeros).
                if raw and any(raw[i] for i in range(0, len(raw), 4 * 997)):
                    first = time.time() - t0
                    first_raw = (raw, (x, y, min(w, 1280), min(h, 800)))
                    break
        time.sleep(0.005)
    log(f"{tag}: first frame {first and round(first * 1000)} ms (watcher {round(late * 1000)} ms late)")
    # The chat box: a key every 150 ms (the box clicked, then the key once the box held still for 60 ms), until the
    # key's character is seen drawn (the placeholder goes, the character comes: far more than a caret's blink).
    usable = None
    while first is not None and time.time() - t0 < 30:
        x, y = BOX_MID
        if main_window():
            focus()
        click(x, y)
        time.sleep(0.03)
        a = grab(BOX_MID_R)
        time.sleep(0.06)
        b = grab(BOX_MID_R)
        if a and bits(a, b) < 1500:
            key("x")
            tk = time.time()
            hit = wait_until(BOX_MID_R, lambda raw: bits(raw, b) > 6000, 0.15)
            if hit is not None:
                usable = tk + hit / 1000 - t0
                break
        time.sleep(0.05)
    time.sleep(0.3)
    png((0, 0, 1280, 800), f"startup-{tag}")
    if first is not None:
        png(first_raw[1], f"startup-{tag}-first-frame", first_raw[0])
    key("BackSpace")
    log(f"{tag}: chat box usable {usable and round(usable * 1000)} ms")
    json.dump({"first": first and first * 1000, "usable": usable and usable * 1000, "late_ms": late * 1000},
              open(f"{OUT}/perf-{RENDERER}/startup-{tag}.json", "w"))
    sys.exit(0)

if mode == "startup-emit":
    import glob
    cold = json.load(open(f"{OUT}/perf-{RENDERER}/startup-cold.json"))
    warm = [json.load(open(p)) for p in sorted(glob.glob(f"{OUT}/perf-{RENDERER}/startup-warm-*.json"))]
    wl = "a new container's first start of the window on a small git project (5 files), no chats"
    emit("startup.cold_first_frame_ms", [cold["first"]], wl, extra={"watcher_late_ms": round(cold["late_ms"])})
    emit("startup.cold_chat_usable_ms", [cold["usable"]], wl)
    wl = "the window started again (killed and run anew) on the same project, its kept layout, no chats"
    emit("startup.first_frame_ms", [w["first"] for w in warm], wl)
    emit("startup.chat_usable_ms", [w["usable"] for w in warm], wl)
    sys.exit(0)

focus()
move(*REST)
time.sleep(3)

# ---------------------------------------------------------------------------------------------------------------
if mode == "stop":
    # A first message, so the box sits at the bottom; then the buttons as they are with no turn.
    first_message(PARTS[mode], "the part's workloads")
    move(*REST)
    time.sleep(0.5)
    idle_buttons = watch(BUTTONS_R, 0.6)
    png(BUTTONS_R, "stop-buttons-idle")
    for how in ("button", "escape"):
        vals = []
        for i in range(REPS):
            send("think")
            move(*REST)
            time.sleep(2.0)
            if state(BUTTONS_R) in idle_buttons:
                log(f"think/{how}: the turn did not show running")
                vals.append(None)
                continue
            if i == 0:
                png((905, 70, 370, 700), f"stop-think-running-{how}")
            if how == "button":
                act = lambda: (move(*STOP_AT), press())
            else:
                act = lambda: key("Escape")
            t0 = time.perf_counter()
            act()
            took = wait_until(BUTTONS_R, lambda raw: zlib.crc32(raw) in idle_buttons, 15)
            # "think" ends by itself about 13 s in: a stop that took longer than 8 s did not stop it.
            vals.append(took if took is not None and took < 8000 else None)
            log(f"think/{how}: {took}")
            move(*REST)
            time.sleep(0.4)
            if i == 0:
                png((905, 70, 370, 700), f"stop-think-stopped-{how}")
            turn_idle(idle_buttons, 20)
            time.sleep(1.0)
        emit(f"stop.think.{how}_ms", vals,
             "a \"think\" turn (reasoning streamed for ~13 s), stopped 2 s in by the chat box's "
             + ("Stop button" if how == "button" else "Escape key in the box") + "; until the box's buttons are back "
             "to Send (the turn shown stopped)")

    # A command with no time limit runs as a job: its turn ends at once, and "Stop job N" stops it. Each in a new
    # chat (/new), so the jobs bar holds that job alone.
    gone, shown = [], []

    def procs():
        n = 0
        for p in os.listdir("/proc"):
            if p.isdigit():
                try:
                    if b"compiling part" in open(f"/proc/{p}/cmdline", "rb").read():
                        n += 1
                except OSError:
                    pass
        return n

    def stop_job_button():
        """The middle of the jobs bar's "Stop job N" button (its background, right of its words), or None. The bar
        grows a line with each line the job prints, so the button moves: it is looked for down a column."""
        x, y0, h = STOP_JOB_COL
        raw = grab((x, y0, 1, h))
        run = 0
        for j in range(h):
            if raw[j * 4:j * 4 + 3] in STOP_JOB_BG:
                run += 1
            else:
                if run >= 10:
                    return (STOP_JOB_X, y0 + j - run // 2 - 1)
                run = 0
        return None

    for i in range(REPS):
        send("/new")
        time.sleep(1.5)
        send("build", BOX_MID)
        move(*REST)
        end = time.perf_counter() + 10
        while stop_job_button() is None and time.perf_counter() < end:
            time.sleep(0.05)
        time.sleep(1.5)
        at = stop_job_button()
        if i == 0:
            png((905, 70, 370, 700), "stop-build-running")
        if at is None or procs() == 0:
            log(f"build: no job to stop (button {at}, processes {procs()})")
            gone.append(None)
            shown.append(None)
            continue
        # The bar moves down a line with each line printed (one a second): the click comes just after one, so the
        # button is where it was found. The job shown stopped is its row's words changing ("running, no time
        # limit" to "stopped after ..."), left of the button (the pointer over the button changes only the button).
        end = time.perf_counter() + 1.5
        while stop_job_button() == at and time.perf_counter() < end:
            time.sleep(0.005)
        time.sleep(0.05)
        at = stop_job_button() or at
        row = (1000, at[1] - 7, 170, 14)
        seen = watch(row, 0.1)
        t0 = time.perf_counter()
        move(*at)
        press()
        s = g = None
        while time.perf_counter() - t0 < 5 and (s is None or g is None):
            t = (time.perf_counter() - t0) * 1000
            if s is None and state(row) not in seen:
                s = t
            if g is None and procs() == 0:
                g = t
            time.sleep(0.002)
        # The command prints a line a second and ends 8 s in: with its processes still there 2 s after the click,
        # the click missed (the bar moved under it) and neither time counts.
        if g is None or g > 2000:
            log(f"build: the click did not stop the job (row changed {s}, processes gone {g})")
            s = g = None
        log(f"build: row shows stopped {s}, processes gone {g}")
        shown.append(s)
        gone.append(g)
        move(*REST)
        time.sleep(0.5)
        if i == 0:
            png((905, 70, 370, 700), "stop-build-stopped")
        time.sleep(1.5)
    wl = ("a \"build\" command (no time limit: a job; 8 x echo + sleep 1), its jobs bar's \"Stop job N\" clicked "
          "2-3 s in, just after a line")
    emit("stop.build.shown_ms", shown, wl + "; until the job's row shows it stopped")
    emit("stop.build.process_gone_ms", gone, wl + "; until no process of the command is left")
    sys.exit(0)

# ---------------------------------------------------------------------------------------------------------------
if mode == "typing":
    # The thread has a message (the box at the bottom) and notes.txt is open. A key's character is seen drawn when
    # the light pixels of its line grow by a character's worth: the caret is blue, so its blink is not counted, and
    # keys can follow one another without watching the line first.
    first_message(PARTS[mode], "the part's workloads")
    click(*FILE_AT)
    time.sleep(1.0)
    move(*REST)
    time.sleep(0.5)
    idle_buttons = watch(BUTTONS_R, 0.6)
    TARGET = {"editor": (LINE_END, LINE_R), "chat": (BOX, BOX_R)}

    def keys(where, first_at, until, other_r=(), t0=None, gap=0.005, base=None, first_max=None):
        """Keys pressed one after another (each once the one before is drawn) from first_at s after t0 to until s:
        [(pressed s after t0, ms to drawn)], and the times the regions other_r changed (s after t0). The first key
        counts as drawn only with at most first_max light pixels, when given (a box still showing what was sent)."""
        _, r = TARGET[where]
        t0 = t0 or time.perf_counter()
        base = light(grab(r)) if base is None else base
        out, changes = [], []
        prev = tuple(state(o) for o in other_r)

        def look():
            nonlocal prev
            if other_r:
                s = tuple(state(o) for o in other_r)
                if s != prev:
                    changes.append(time.perf_counter() - t0)
                    prev = s

        while time.perf_counter() - t0 < first_at:
            look()
            time.sleep(0.002)
        while not out or time.perf_counter() - t0 < until:
            tp = time.perf_counter()
            key("x")
            took = None
            while time.perf_counter() - tp < 3:
                n = light(grab(r))
                look()
                if n >= base + 6 and (out or first_max is None or n <= first_max):
                    took = (time.perf_counter() - tp) * 1000
                    base = n
                    break
                time.sleep(0.001)
            out.append((tp - t0, took))
            time.sleep(gap)
        end = time.perf_counter() + 0.4
        while time.perf_counter() < end:
            look()
            time.sleep(0.002)
        return out, changes

    def stream_end(changes, after):
        """When the output stopped: the last change of the first run of changes after `after` (s) that come less
        than 150 ms apart (a terminal's caret blinking after is not output)."""
        cs = [c for c in changes if c >= after]
        if not cs:
            return None
        last = cs[0]
        for c in cs[1:]:
            if c - last > 0.15:
                break
            last = c
        return last

    def clean(n):
        for _ in range(n):
            key("BackSpace")
            time.sleep(0.03)
        time.sleep(0.3)

    # At rest, for comparison: a key every 300 ms (and the light pixels a character adds).
    ONE = {}

    def at_rest(label, workload):
        for where in ("editor", "chat"):
            click(*TARGET[where][0])
            time.sleep(0.4)
            before = light(grab(TARGET[where][1]))
            vals = []
            for i in range(REPS):
                got, _ = keys(where, 0, 0.001)
                vals.append(got[0][1])
                time.sleep(0.3)
            ONE[where] = max(6, (light(grab(TARGET[where][1])) - before) // REPS)
            png(TARGET[where][1], f"typing-{where}-{label}")
            clean(REPS)
            emit(f"typing.{where}.{label}_ms", vals,
                 ("a key at the end of notes.txt's first line, " if where == "editor" else "a key in the chat box, ")
                 + workload)

    at_rest("idle", "nothing streaming")

    # While a burst streams (the window takes the whole answer in about a tenth of a second): a key 20 ms after
    # Return, counted when pressed before the thread (or the box's buttons, back to Send) last changed.
    streams = []
    for where in ("editor", "chat"):
        vals, off, rounds = [], 0, 0
        while len(vals) < REPS and rounds < REPS * 2:
            rounds += 1
            click(*BOX)
            time.sleep(0.2)
            empty = light(grab(BOX_R))
            type_text("burst")
            time.sleep(0.1)
            t0 = time.perf_counter()
            key("Return")
            if where == "editor":
                time.sleep(0.002)
                move(*LINE_END)
                press()
                got, changes = keys(where, 0.02, 0.021, (THREAD_R, BUTTONS_R, STATUS_R), t0)
            else:
                got, changes = keys(where, 0.02, 0.021, (THREAD_R, BUTTONS_R, STATUS_R), t0, base=empty,
                                    first_max=empty + 2 * ONE["chat"])
            end = stream_end(changes, 0)
            streams.append(end and end * 1000)
            for tp, took in got:
                if end is not None and tp < end and took is not None:
                    vals.append(took)
                else:
                    off += 1
            log(f"burst/{where}: answer drawn by {end and round(end * 1000)} ms; keys "
                f"{[(round(tp * 1000), took and round(took, 1)) for tp, took in got]}")
            if rounds == 1:
                png((0, 0, 1280, 800), f"typing-{where}-burst")
            move(*REST)
            turn_idle(idle_buttons, 60)
            click(*TARGET[where][0])
            time.sleep(0.2)
            clean(len(got))
            time.sleep(0.5)
        emit(f"typing.{where}.burst_ms", vals,
             f"a key in the {'editor (end of a line)' if where == 'editor' else 'chat box'} 20 ms after a \"burst\" "
             "answer (~2,400 words, sent at once) was asked for, counted when pressed before the answer was drawn",
             extra={"keys_after_the_answer": off, "rounds": rounds})
    emit("typing.burst_stream_ms", streams,
         "Return on \"burst\" to the thread's (or the box's buttons') last change: the whole answer drawn")

    # While the terminal prints 500,000 lines (`sleep 1` first, to put the focus back): keys from 0.9 s after
    # Return, counted when pressed while the terminal's output still came.
    floods = []
    for where in ("editor", "chat"):
        vals, off, rounds = [], 0, 0
        while len(vals) < REPS and rounds < 8:
            rounds += 1
            click(*TERM_AT)
            time.sleep(0.2)
            type_text("clear; sleep 1; seq 1 500000")
            t0 = time.perf_counter()
            key("Return")
            click(*TARGET[where][0])
            got, changes = keys(where, 0.9, 1.6, (TERM_R,), t0)
            start = [c for c in changes if c >= 0.9]
            end = stream_end(changes, 0.9)
            floods.append(end and (end - 1.0) * 1000)
            for tp, took in got:
                if end is not None and 1.0 <= tp <= end and took is not None:
                    vals.append(took)
                else:
                    off += 1
            log(f"flood/{where}: output from {start and round(start[0] * 1000)} to {end and round(end * 1000)} ms; "
                f"keys {[(round(tp * 1000), took and round(took, 1)) for tp, took in got]}")
            if rounds == 1:
                png((0, 0, 1280, 800), f"typing-{where}-flood")
            time.sleep(1.0)
            clean(len(got))
        emit(f"typing.{where}.flood_ms", vals,
             f"keys in the {'editor (end of a line)' if where == 'editor' else 'chat box'}, one after another, while "
             "the terminal prints `seq 1 500000`, the ones pressed while its output still came",
             extra={"keys_outside_the_output": off, "rounds": rounds})
    emit("typing.flood_stream_ms", floods,
         "`sleep 1; seq 1 500000` in the terminal: from 1 s after Return (the sleep over) to its last change")
    # At rest again, with all that output kept (the thread's answers, the terminal's scrollback).
    at_rest("after", "nothing streaming, after the bursts and floods above (kept in the thread and the terminal)")
    sys.exit(0)

# ---------------------------------------------------------------------------------------------------------------
if mode == "memory":
    idle_secs = int(sys.argv[2])
    pid = app_pid()
    HZ = os.sysconf("SC_CLK_TCK")

    def status(p):
        v = {}
        for l in open(f"/proc/{p}/status"):
            k, _, rest = l.partition(":")
            if k in ("VmRSS", "VmHWM", "RssAnon", "RssFile", "RssShmem", "Threads"):
                v[k] = int(rest.split()[0])
        return v

    def children():
        out = []
        for p in os.listdir("/proc"):
            if p.isdigit():
                try:
                    f = open(f"/proc/{p}/stat").read().rsplit(")", 1)[1].split()
                    if int(f[1]) == pid:
                        out.append({"pid": int(p), "comm": open(f"/proc/{p}/comm").read().strip(),
                                    "rss_kb": status(p).get("VmRSS", 0)})
                except OSError:
                    pass
        return out

    def cpu_by_thread():
        """CPU seconds so far by thread name: the window's own threads and the driver's tokio workers."""
        by = {}
        for t in os.listdir(f"/proc/{pid}/task"):
            try:
                name = open(f"/proc/{pid}/task/{t}/comm").read().strip()
                f = open(f"/proc/{pid}/task/{t}/stat").read().rsplit(")", 1)[1].split()
                by[name] = by.get(name, 0) + (int(f[11]) + int(f[12])) / HZ
                if int(t) == pid:
                    by["(main thread)"] = (int(f[11]) + int(f[12])) / HZ
            except OSError:
                pass
        return by

    cpu0 = cpu_by_thread()

    def snap(label, workload, extra=None):
        s = status(pid)
        c = cpu_by_thread()
        share = {k: round(c.get(k, 0) - cpu0.get(k, 0), 2) for k in c}
        e = {"vmhwm_kb": s.get("VmHWM"), "rss_anon_kb": s.get("RssAnon"), "rss_file_kb": s.get("RssFile"),
             "threads": s.get("Threads"), "children": children(), "cpu_s_since_start_by_thread": share}
        if extra:
            e.update(extra)
        emit_value(f"memory.rss_kb.{label}", s.get("VmRSS"), workload, "kB", e)
        log(label, s.get("VmRSS"), "kB")

    snap("start", "the window 3 s after it opened on a new container: a small git project, no file open, no chats")

    first_message(PARTS[mode], "the part's workloads")
    move(*REST)
    time.sleep(0.5)
    idle_buttons = watch(BUTTONS_R, 0.6)
    durations, rss = [], []
    for i in range(20):
        click(*BOX)
        time.sleep(0.15)
        type_text("burst")
        t0 = time.perf_counter()
        key("Return")
        move(*REST)
        # Until the thread or the status bar's count last changed (a burst can come and go between two pictures):
        # the last of the changes that come less than 300 ms apart.
        prev, last = (state(THREAD_R), state(STATUS_R)), None
        while time.perf_counter() - t0 < 10 and (last is None or time.perf_counter() - last < 0.3):
            s = (state(THREAD_R), state(STATUS_R))
            if s != prev:
                prev, last = s, time.perf_counter()
            time.sleep(0.002)
        durations.append(None if last is None else (last - t0) * 1000)
        turn_idle(idle_buttons, 60)
        time.sleep(0.5)
        rss.append(status(pid).get("VmRSS"))
        log(f"burst {i + 1}: {durations[-1] and round(durations[-1])} ms, VmRSS {rss[-1]} kB")
    png((0, 0, 1280, 800), "memory-bursts")
    snap("after_20_bursts", "after 20 \"burst\" answers (~2,400 words each) in one chat, each waited for",
         {"burst_ms": [d and round(d) for d in durations], "rss_kb_after_each": rss})
    emit("memory.burst_duration_ms", durations[:1] + durations[-1:],
         "Return to the thread last changing (the answer drawn), of burst 1 and burst 20 of one chat (samples: first, "
         "last; all of them beside)", extra={"all": [d and round(d) for d in durations]})

    def seq_running():
        for p in os.listdir("/proc"):
            if p.isdigit():
                try:
                    if open(f"/proc/{p}/comm").read().strip() == "seq":
                        return True
                except OSError:
                    pass
        return False

    click(*TERM_AT)
    time.sleep(0.3)
    type_text("clear; seq 1 200000")
    t0 = time.perf_counter()
    key("Return")
    move(*REST)
    # Done when seq is gone and the terminal held still for 450 ms (its caret blinks every 600 ms).
    prev, last = state(TERM_R), time.perf_counter()
    while time.perf_counter() - t0 < 300:
        time.sleep(0.01)
        s = state(TERM_R)
        if s != prev:
            prev, last = s, time.perf_counter()
        if time.perf_counter() - last > 0.45 and not seq_running():
            break
    took = (last - t0) * 1000
    time.sleep(1.0)
    png((0, 0, 1280, 800), "memory-terminal")
    snap("after_200k_terminal_lines", "after the terminal printed `seq 1 200000` (and the 20 bursts before)",
         {"terminal_still_after_ms": round(took)})

    t_idle, c_idle = time.time(), cpu_by_thread()
    end = t_idle + idle_secs
    trace = []
    while time.time() < end:
        time.sleep(min(60, max(0, end - time.time())))
        trace.append(status(pid).get("VmRSS"))
    snap(f"after_{idle_secs}s_idle", f"after {idle_secs} s left alone (after the bursts and the terminal lines)",
         {"rss_kb_each_minute": trace})
    c, secs = cpu_by_thread(), time.time() - t_idle
    pct = {k: round(100 * (c.get(k, 0) - c_idle.get(k, 0)) / secs, 2) for k in c}
    emit_value("cpu.idle_pct_after_long_run", round(sum(v for k, v in pct.items() if k != "(main thread)"), 2),
               f"the window's CPU (% of one core) over the {idle_secs} s left alone, the 20 bursts in its thread",
               "%", {"by_thread": pct})
    sys.exit(0)

sys.exit(f"no mode {mode}")
PY

run() { $u sh "PERF_REPS=$reps PERF_RENDERER=$renderer python3 /src/$py $*"; }

startup() {
  rm -f target/ui/perf-$renderer/startup-*.json
  calm
  # The first start in a new container: the watcher starts as soon as the container is ready, and times the start
  # from the pid file the window's shell writes just before it runs it.
  $u stop 2>/dev/null || true
  $u start >/dev/null &
  name=code-arena-ui-$(basename "$(pwd)" | tr -c 'a-zA-Z0-9_.\n-' '-')
  until docker exec "$name" test -e /tmp/ready 2>/dev/null; do sleep 0.05; done
  run startup 0 cold
  wait
  i=1
  while [ "$i" -le "$reps" ]; do
    calm
    sleep 3
    after=$($u sh 'python3 -c "import os; print(os.stat(\"/tmp/app.pid\").st_mtime)"')
    run startup "$after" "warm-$i" &
    sleep 0.5
    $u restart >/dev/null
    wait
    i=$((i + 1))
  done
  run startup-emit
}

fresh() {
  calm
  $u start >/dev/null
  # Commands run without asking (a "build" would wait for an approval in Ask mode), the window started again so.
  settings='{"arena.syncChats": false, "mcp.arenaTools": false, "mcp.codeIntelTools": false, "agent.mode": "yolo"}'
  $u sh "echo '$settings' >/tmp/home/config/settings.json"
  $u restart
}

case $part in
  all | startup) startup ;;
esac
case $part in
  all | stop) fresh; run stop ;;
esac
case $part in
  all | typing) fresh; run typing ;;
esac
case $part in
  all | memory) fresh; calm; run memory "$idle" ;;
esac
$u log | grep -i panicked >&2 && echo "the window panicked" >&2
$u stop
trap - EXIT
