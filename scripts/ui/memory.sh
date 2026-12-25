#!/bin/sh
# A repeatable memory and responsiveness check of the native window with the chat: how much the window's resident
# memory (VmRSS) grows when the model streams a long answer, a long turn is read scrolled up, many turns are made, many
# tabs are opened and closed, whether it is given back (/clear), and whether a key typed in the chat box is still drawn
# soon while that goes on. It drives the window off-screen with scripts/ui-test.sh and the fake model
# (scripts/ui/fake-model.py: "wstream KB" is its streamed answer), a fresh container for each case, with the helpers
# of scripts/ui/perf.sh (its picture-reading python is taken from perf.sh as it is, so a key's time is measured as
# perf.sh measures it). Each case prints one JSON line (kept in target/ui/memory.jsonl too) and then a PASS or FAIL
# line against the budgets below; at the end a table; the exit status is 1 when a case failed.
#
#   scripts/ui/memory.sh [all|stream100|stream1m|dense|longturn|longheld|turns|tabs]
#
# Run it from the checkout's root with a release build: BIN=path (inside this checkout; target/release/code-arena by
# default); EXPECT_SHA256 stops it when the program is not the one expected. The container's memory is limited
# (UI_MEMORY, 6g), and a streamed-answer case whose RSS passes STREAM_RSS_CAP_MB is aborted (the window killed, the case
# reported as failed) long before the limit. Pictures of each case are in target/ui/perf-memory/.
#
# The cases (every RSS is VmRSS of the window's process, settled: three samples a second apart within 0.3 %; "start"
# is the RSS after the first turn):
#   stream100  the answer "wstream 100": 100 KB of markdown, words a chunk each, keys tried all the while; then
#              /clear and the RSS after that settled
#   stream1m   the same with 1 MB: must complete (turn ended, RSS settled, keys drawn) under STREAM1M_LIMIT_S, keys
#              must stay drawn under KEY_BUDGET_MS, and it is aborted when the RSS passes STREAM_RSS_CAP_MB
#   dense      the answer "wdense 40": 40 KB of small fenced code blocks (the views heaviest for their bytes), as
#              stream100 is streamed and measured; DENSE_WORD=wtable: one table of that many KB instead
#   longturn   one turn of LONG_STEPS steps (a paragraph and a call each, yolo), the thread scrolled up by wheel notches
#              from the 20th step on ("Jump to the latest" shown) and left so, keys tried; then /clear and the RSS after
#              that settled
#   longheld   one turn of HELD_STEPS steps, the fake model held before steps 51, 151 and the last
#              (/tmp/longturn.hold, as scripts/ui/perf.sh longturn holds it): scrolled up at the first hold and left so,
#              the RSS settled at each hold; the turn ended, still scrolled up; then 'Jump to the latest' pressed and the
#              RSS settled again
#   turns      TURNS turns (plain answers, a table, a command, an edit, right-to-left text; or TURNS_PROMPTS, as
#              'wstream 8' for 8 KB answers), each sent when the one before ended
#   tabs       TABS files opened from Quick Open (a tab each), keys tried, then all closed (ctrl+w)
#   moves      MOVES rounds of whole panes moved from the palette (the panel left and back to the bottom, the chat's
#              pane to the centre, Reset Layout), a terminal open: each round must move the chat (the window differs),
#              the RSS stays and keys stay drawn; the shell's history after them shows it is the same shell
#
# Budgets (override any by environment). Chosen from the 1.4.0 numbers of the memory study
# (the 1.4.0 memory study: start 173-177 MB; a 100 KB answer +470 MB and kept after
# /clear; 500 KB 2.5 GB with a key at 1.5 s; 1 MB 4.1 GB with no key drawn for a minute; 1000 turns +33 MB; 200 distinct
# files opened and closed +273 MB; a 300-step turn following the thread +44 MB), so that 1.4.0 fails the streamed-answer
# cases and passes the others. Growth is of the RSS over the case's start.
STREAM100_KB=${STREAM100_KB:-100}
STREAM100_GROWTH_MB=${STREAM100_GROWTH_MB:-300}      # 1.4.0: +470
STREAM100_LIMIT_S=${STREAM100_LIMIT_S:-60}           # 1.4.0: about 2
STREAM1M_KB=${STREAM1M_KB:-1024}
STREAM1M_GROWTH_MB=${STREAM1M_GROWTH_MB:-600}        # 1.4.0: +4000 and minutes of a window that draws no key
STREAM1M_LIMIT_S=${STREAM1M_LIMIT_S:-120}
DENSE_KB=${DENSE_KB:-40}
DENSE_GROWTH_MB=${DENSE_GROWTH_MB:-200}              # 1.4.0: 20 KB of them +267 MB (peak +685)
DENSE_LIMIT_S=${DENSE_LIMIT_S:-60}
STREAM_RSS_CAP_MB=${STREAM_RSS_CAP_MB:-3000}         # past it a streamed-answer case is aborted
KEY_BUDGET_MS=${KEY_BUDGET_MS:-250}                  # a key in the chat box to its character drawn (at rest 5-20 ms)
KEY_TIMEOUT_S=${KEY_TIMEOUT_S:-3}                    # a probe key not drawn in this long counts as the timeout
CLEAR_RETURN_MB=${CLEAR_RETURN_MB:-100}              # after /clear the RSS is back within this of its start; 1.4.0: +480
LONG_STEPS=${LONG_STEPS:-300}
LONG_GROWTH_MB=${LONG_GROWTH_MB:-150}                # 1.4.0 following the thread: +44 (scrolled up: not measured before)
LONG_LIMIT_S=${LONG_LIMIT_S:-400}
HELD_STEPS=${HELD_STEPS:-1200}
HELD_GROWTH_MB=${HELD_GROWTH_MB:-150}                # scrolled up through the turn, at its end; 1.4.0: about +1 MB a step
HELD_SLOPE_MB=${HELD_SLOPE_MB:-60}                   # from the hold at 150 to the last, while scrolled up
HELD_JUMP_MB=${HELD_JUMP_MB:-100}                    # 'Jump to the latest' pressed once the turn ended
HELD_LIMIT_S=${HELD_LIMIT_S:-1500}
TURNS=${TURNS:-200}
TURNS_GROWTH_MB=${TURNS_GROWTH_MB:-100}              # 1.4.0: +37 at 200 turns, +57 at 1000
TURNS_LIMIT_S=${TURNS_LIMIT_S:-1500}
TABS=${TABS:-100}
TABS_GROWTH_MB=${TABS_GROWTH_MB:-250}                # after the tabs are closed; 1.4.0: about +130 open, +270 closed at 200
TABS_LIMIT_S=${TABS_LIMIT_S:-600}
MOVES=${MOVES:-50}
MOVES_GROWTH_MB=${MOVES_GROWTH_MB:-60}               # the same views drawn elsewhere: no more of them
MOVES_LIMIT_S=${MOVES_LIMIT_S:-600}
CLEAR_SETTLE_S=${CLEAR_SETTLE_S:-60}                 # how long the RSS after /clear is waited to settle, at most

set -eu
u=scripts/ui-test.sh
part=${1:-all}
case $part in all | stream100 | stream1m | dense | longturn | longheld | turns | tabs | moves) ;; *) sed -n '2,12p' "$0"; exit 2 ;; esac
mkdir -p target/ui/perf-memory
out=target/ui/memory.jsonl
[ "$part" = all ] && : >"$out"
[ -e "$out" ] || : >"$out"
trap '$u stop 2>/dev/null || true' EXIT INT TERM

bin=${BIN:-target/release/code-arena}
case $bin in
  "$PWD"/*) bin=${bin#"$PWD"/} ;;
  /*) echo "BIN must be inside this checkout: the container sees only this checkout" >&2; exit 2 ;;
esac
[ -f "$bin" ] || { echo "no window program at $bin (build one, or name it with BIN=path)" >&2; exit 2; }
sha=$(sha256sum "$bin" | cut -d' ' -f1)
if [ -n "${EXPECT_SHA256:-}" ] && [ "$EXPECT_SHA256" != "$sha" ]; then
  echo "$bin is not the program expected: sha256 $sha, expected $EXPECT_SHA256" >&2
  exit 2
fi
export UI_BIN=$bin
export UI_MEMORY=${UI_MEMORY-6g}
version=$("$bin" version 2>/dev/null | head -n 1 | tr -d '"\\' || true)
checkout=$(git describe --always --dirty 2>/dev/null | tr -d '"\\' || true)
printf '{"path": "%s", "sha256": "%s", "size_bytes": %s, "mtime": "%s", "version": "%s", "describe": "%s", "checkout": "%s"}\n' \
  "$bin" "$sha" "$(wc -c <"$bin" | tr -d ' ')" "$(date -u -r "$bin" +%Y-%m-%dT%H:%M:%SZ)" "$version" \
  "$(printf %s "${BIN_DESCRIBE:-}" | tr -d '"\\')" "$checkout" >target/ui/perf-binary.json
echo "measuring $bin sha256 $sha ($version)" >&2

calm() {
  while [ "$(cut -d. -f1 /proc/loadavg)" -ge "${PERF_LOAD:-20}" ]; do
    echo "waiting for the load to fall under ${PERF_LOAD:-20} ($(cut -d' ' -f1 /proc/loadavg))" >&2
    sleep 30
  done
}

# The picture-reading helpers (find the window, read a region, click, type, time a key, read /proc) are perf.sh's own:
# its python from the start of the heredoc to the line that reads the part's name.
first=$(grep -n "^cat >\"\$py\" <<'PY'\$" scripts/ui/perf.sh | head -1 | cut -d: -f1)
last=$(grep -n '^mode = sys.argv\[1\]$' scripts/ui/perf.sh | head -1 | cut -d: -f1)
if [ -z "$first" ] || [ -z "$last" ] || [ "$last" -le "$first" ]; then
  echo "scripts/ui/perf.sh no longer has its helpers where memory.sh takes them from" >&2
  exit 2
fi
py=target/ui/memory.py
sed -n "$((first + 1)),$((last - 1))p" scripts/ui/perf.sh >"$py"
cat >>"$py" <<'PY'
# ---------------------------------------------------------------------------------------------------------------
# memory.sh's own part: the cases.
mode = sys.argv[1]
RESULT_FILE = f"{OUT}/memory.jsonl"


def env_f(name):
    return float(os.environ[name])


KEY_BUDGET = env_f("KEY_BUDGET_MS")
KEY_TIMEOUT = env_f("KEY_TIMEOUT_S")
CLEAR_RETURN = env_f("CLEAR_RETURN_MB")
CAP_KB = env_f("STREAM_RSS_CAP_MB") * 1024
pid = app_pid()
EMPTY = [True]
IDLE = set()
PILL = bytes((62, 51, 44))              # 'Jump to the latest's background (BGR), as perf.sh has it


def jump_y():
    """Where 'Jump to the latest' is drawn (its middle row), none when it is not: the thread is not followed."""
    _, top, w, h = JUMP_AREA
    raw = grab(JUMP_AREA)
    rows = []
    for j in range(h):
        r = raw[j * w * 4:(j + 1) * w * 4]
        pill = sum(r[i * 4:i * 4 + 3] == PILL for i in range(12, 130))
        if pill > 70 and r[(w - 4) * 4:(w - 4) * 4 + 3] != PILL:
            rows.append(top + j)
    return (rows[0] + rows[-1]) // 2 if len(rows) >= 8 else None


def rss():
    return status(pid).get("VmRSS")


def mb(kb):
    return None if kb is None else round(kb / 1024, 1)


def grew(after, start, budget_mb):
    return after is not None and start is not None and (after - start) / 1024 <= budget_mb


def diff_mb(after, start):
    return None if after is None or start is None else mb(after - start)


def box():
    return (BOX_MID, BOX_MID_R) if EMPTY[0] else (BOX, BOX_R)


def settle(cap=60.0):
    """The RSS once three samples a second apart are within 0.3 % (+0.5 MB) of each other, or after cap seconds."""
    t0 = time.perf_counter()
    prev, stable, now = -1, 0, None
    while time.perf_counter() - t0 < cap:
        now = rss()
        if now is None:
            return None
        if prev > 0 and abs(now - prev) < 0.003 * prev + 500:
            stable += 1
            if stable >= 3:
                break
        else:
            stable = 0
        prev = now
        time.sleep(1)
    return now


def keylat():
    """A key in the chat box to its character drawn, ms (None: not drawn in time)."""
    at, r = box()
    click(*at)
    time.sleep(0.25)
    base = light(grab(r))
    key("x")
    t = wait_until(r, lambda raw: light(raw) >= base + 6, KEY_TIMEOUT)
    time.sleep(0.1)
    key("BackSpace")
    time.sleep(0.2)
    return t


def worst(vals):
    """The slowest of the key times; a key not drawn counts as the timeout."""
    return max((KEY_TIMEOUT * 1000 if v is None else v) for v in vals) if vals else KEY_TIMEOUT * 1000


def rnd(vals):
    return [None if v is None else round(v, 1) for v in vals]


def send_text(text):
    click(*box()[0])
    time.sleep(0.15)
    type_text(text)
    time.sleep(0.05)
    key("Return")
    EMPTY[0] = False


def turn_idle_now():
    return zlib.crc32(grab(BUTTONS_R)) in IDLE


def finish(case, before, after, checks, extra=None, workload=""):
    """The case's line: its RSS before and after, each check (name, value, budget, unit, ok), and the verdict."""
    ok = all(c[4] for c in checks)
    line = {"case": case, "verdict": "PASS" if ok else "FAIL", "rss_before_mb": mb(before), "rss_after_mb": mb(after),
            "growth_mb": diff_mb(after, before),
            "checks": [{"name": n, "value": v, "budget": b, "unit": u, "ok": k} for n, v, b, u, k in checks],
            "workload": workload, **(extra or {}), **provenance()}
    print(json.dumps(line), flush=True)
    with open(RESULT_FILE, "a") as f:
        f.write(json.dumps(line) + "\n")
    bad = [f"{n} {v}{u} (budget {b}{u})" for n, v, b, u, k in checks if not k]
    print(("PASS " if ok else "FAIL ") + case + ": " + ("; ".join(bad) if bad else f"RSS {mb(before)} -> {mb(after)} MB"),
          flush=True)
    sys.exit(0)


def stop_window():
    """The window killed (a case aborted): the process this run started."""
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass


def fail_setup(case, reason, workload=""):
    png((0, 0, 1280, 800), f"{case}-setup")
    log(f"{case}: {reason}")
    finish(case, None, None, [("setup", reason, "ok", "", False)], {"measured": False}, workload)


def start_chat(case, workload):
    """The first message, the box where the 1.4 composer has it, the RSS settled: the case's start."""
    before = grab(GREETING_R)
    send("hello", BOX_MID)
    EMPTY[0] = False
    time.sleep(2.5)
    end = time.perf_counter() + 2
    while grab(GREETING_R) == before and time.perf_counter() < end:
        time.sleep(0.05)
    if grab(GREETING_R) == before:
        fail_setup(case, "the window stopped drawing once a message was sent", workload)
    bad = chat_layout()
    if bad:
        fail_setup(case, bad, workload)
    move(*REST)
    time.sleep(0.5)
    IDLE.update(watch(BUTTONS_R, 0.6))
    return settle(30)


def slash_clear():
    click(*box()[0])
    time.sleep(0.1)
    type_text("/clear")
    time.sleep(0.6)
    key("Return")
    EMPTY[0] = True
    time.sleep(1)


# ---------------------------------------------------------------- stream100, stream1m
def stream_case(case, kb, growth_budget, limit_s, word="wstream", what="markdown"):
    wl = (f"the fake model's \"{word} {kb:g}\" answer ({kb:g} KB of {what}, a word to a chunk, all sent in under a "
          "second), a key tried over and over until the turn ended, the RSS settled and the keys drawn; then /clear")
    start = start_chat(case, wl)
    idle_keys = [keylat() for _ in range(3)]
    t0 = time.perf_counter()
    send_text(f"{word} {kb:g}")
    probes, peak, word, last, done_at = [], start or 0, "settled", [], None
    while True:
        if time.perf_counter() - t0 > limit_s:
            word = "timeout"
            break
        l = keylat()
        r = rss() or 0
        peak = max(peak, r)
        probes.append((round(time.perf_counter() - t0, 1), None if l is None else round(l), round(r / 1024)))
        last.append(r)
        if r > CAP_KB:
            word = "aborted_rss_cap"
            break
        stable = len(last) >= 4 and max(last[-4:]) < min(last[-4:]) * 1.01 + 2000
        if turn_idle_now() and l is not None and l < KEY_BUDGET and stable:
            done_at = time.perf_counter() - t0
            break
    peak = max(peak, status(pid).get("VmHWM") or 0)
    vals = [p[1] for p in probes]
    if word != "settled":
        png((0, 0, 1280, 800), f"{case}-{word}")
        after = rss()
        stop_window()
        clear_after = None
    else:
        after = settle(60)
        vals += [keylat() for _ in range(3)]
        png((0, 0, 1280, 800), f"{case}-settled")
        slash_clear()
        clear_after = settle(env_f("CLEAR_SETTLE_S"))
        png((0, 0, 1280, 800), f"{case}-after-clear")
    kw = worst(vals)
    took = None if done_at is None else round(done_at, 1)
    checks = [
        ("completed", word if took is None else f"settled in {took} s", "settled within the limit", "", word == "settled"),
        ("growth_mb", diff_mb(after, start), growth_budget, " MB", grew(after, start, growth_budget)),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
        ("after_clear_over_start_mb", diff_mb(clear_after, start), CLEAR_RETURN, " MB", grew(clear_after, start, CLEAR_RETURN)),
    ]
    if took is not None:
        checks.insert(1, ("time_s", took, limit_s, " s", took <= limit_s))
    finish(case, start, after, checks, {"status": word, "kb": kb, "peak_mb": mb(peak), "rss_after_clear_mb": mb(clear_after),
                                        "key_idle_ms": rnd(idle_keys), "settled_s": took, "rss_cap_mb": mb(CAP_KB),
                                        "key_probes_s_ms_mb": probes[:80]}, wl)


# ---------------------------------------------------------------- longturn, scrolled up
def longturn_case():
    case, n = "longturn", int(os.environ["LONG_STEPS"])
    limit_s = env_f("LONG_LIMIT_S")
    wl = (f"one yolo turn of {n} steps (a paragraph and a call each), the thread scrolled up by wheel notches from the 20th "
          "step on (\"Jump to the latest\" shown) and left so, a key tried every 8 s")
    start = start_chat(case, wl)

    def steps():
        try:
            return sum(1 for _ in open("/tmp/longturn.jsonl"))
        except OSError:
            return 0

    send_text(f"longturn {n}")
    t0 = time.perf_counter()
    scrolled = False
    while steps() < 20 and time.perf_counter() - t0 < 60:
        time.sleep(0.5)
    for _ in range(4):
        move(*WHEEL_AT)
        time.sleep(0.1)
        for _ in range(12):
            press(4)
            time.sleep(0.04)
        time.sleep(0.6)
        if jump_y() is not None:
            scrolled = True
            break
    png((905, 70, 370, 700), f"{case}-scrolled")
    vals, peak, samples, idle_seen, word = [], start or 0, [], 0, "settled"
    next_probe = time.perf_counter() + 8
    while True:
        if time.perf_counter() - t0 > limit_s:
            word = "timeout"
            break
        time.sleep(1)
        peak = max(peak, rss() or 0)
        if time.perf_counter() >= next_probe:
            vals.append(keylat())
            samples.append((round(time.perf_counter() - t0), steps(), round((rss() or 0) / 1024)))
            next_probe = time.perf_counter() + 8
        if steps() >= n and turn_idle_now():
            idle_seen += 1
            if idle_seen >= 3:
                break
        else:
            idle_seen = 0
    took = round(time.perf_counter() - t0, 1)
    still = jump_y() is not None
    after = settle(60)
    vals += [keylat() for _ in range(3)]
    png((905, 70, 370, 700), f"{case}-end")
    wheel = [wheel_once(4), wheel_once(5)]
    # Then /clear (sent from the box: the thread is read at its end first), the RSS settled.
    slash_clear()
    clear_after = settle(env_f("CLEAR_SETTLE_S"))
    png((905, 70, 370, 700), f"{case}-after-clear")
    kw = worst(vals)
    checks = [
        ("completed", word, "settled within the limit", "", word == "settled"),
        ("scrolled_up_throughout", f"scrolled {scrolled}, at the end {still}", "both true", "", scrolled and still),
        ("growth_mb", diff_mb(after, start), env_f("LONG_GROWTH_MB"), " MB", grew(after, start, env_f("LONG_GROWTH_MB"))),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
        ("after_clear_over_start_mb", diff_mb(clear_after, start), CLEAR_RETURN, " MB", grew(clear_after, start, CLEAR_RETURN)),
    ]
    finish(case, start, after, checks, {"steps": steps(), "turn_s": took, "peak_mb": mb(peak), "key_ms": rnd(vals),
                                        "wheel_ms": rnd(wheel), "samples_s_steps_mb": samples,
                                        "rss_after_clear_mb": mb(clear_after)}, wl)


# ---------------------------------------------------------------- longheld, 1000+ steps scrolled up, model held
LT_LOG, LT_HOLD, LT_HELD = "/tmp/longturn.jsonl", "/tmp/longturn.hold", "/tmp/longturn.held"


def lt_steps():
    try:
        return sum(1 for _ in open(LT_LOG))
    except OSError:
        return 0


def lt_hold(step):
    open(LT_HOLD, "w").write(str(step))


def lt_held(step):
    """Whether the fake model holds the request for this step (scripts/ui/fake-model.py)."""
    try:
        return open(LT_HELD).read().strip() == str(step) and open(LT_HOLD).read().strip() == str(step)
    except OSError:
        return False


def longheld_case():
    case, n = "longheld", int(os.environ["HELD_STEPS"])
    limit_s = env_f("HELD_LIMIT_S")
    wl = (f"one yolo turn of {n} steps (a paragraph and a call each), the fake model held before steps 51, 151 and {n}: "
          "the thread scrolled up by wheel notches at the first hold and left so, the RSS settled and a key tried at "
          "each hold; the turn ended, still scrolled up; then 'Jump to the latest' pressed")
    start = start_chat(case, wl)
    for p in (LT_LOG, LT_HOLD, LT_HELD):
        try:
            os.remove(p)
        except OSError:
            pass
    lt_hold(51)
    send_text(f"longturn {n}")
    t0 = time.perf_counter()

    def wait_held(step):
        while not lt_held(step):
            if time.perf_counter() - t0 > limit_s:
                return False
            time.sleep(0.2)
        return True

    if not wait_held(51):
        fail_setup(case, "the long turn never came to step 51", wl)
    time.sleep(1.5)
    scrolled = False
    for _ in range(4):
        move(*WHEEL_AT)
        time.sleep(0.1)
        for _ in range(12):
            press(4)
            time.sleep(0.04)
        time.sleep(0.6)
        if jump_y() is not None:
            scrolled = True
            break
    move(*REST)
    png((905, 70, 370, 700), f"{case}-scrolled")
    holds, vals, word = {}, [], "settled"

    def at_hold(label):
        r = settle(30)
        vals.append(keylat())
        holds[label] = {"steps": lt_steps(), "rss_mb": mb(r), "scrolled_up": jump_y() is not None,
                        "s": round(time.perf_counter() - t0)}
        log(f"{case} hold {label}: {holds[label]}")
        return r

    at_hold("50")
    lt_hold(151)
    if not wait_held(151):
        word = "timeout"
    rss_150 = at_hold("150") if word == "settled" else None
    lt_hold(n)
    if word == "settled" and not wait_held(n):
        word = "timeout"
    rss_last = at_hold(str(n - 1)) if word == "settled" else None
    png((905, 70, 370, 700), f"{case}-held-last")
    try:
        os.remove(LT_HOLD)
    except OSError:
        pass
    idle_seen = 0
    while word == "settled":
        if time.perf_counter() - t0 > limit_s:
            word = "timeout"
            break
        time.sleep(1)
        idle_seen = idle_seen + 1 if lt_steps() >= n and turn_idle_now() else 0
        if idle_seen >= 3:
            break
    took = round(time.perf_counter() - t0, 1)
    still = jump_y() is not None
    after = settle(60)
    vals += [keylat() for _ in range(3)]
    png((905, 70, 370, 700), f"{case}-end")
    # 'Jump to the latest' pressed: the thread's last steps built, followed again.
    y = jump_y()
    if y is not None:
        click(JUMP_AT[0], y)
        time.sleep(1.5)
    move(*REST)
    time.sleep(0.5)
    jumped = y is not None and jump_y() is None
    after_jump = settle(60)
    vals += [keylat() for _ in range(3)]
    png((905, 70, 370, 700), f"{case}-jumped")
    kw = worst(vals)
    up = scrolled and still and all(h["scrolled_up"] for h in holds.values())
    checks = [
        ("completed", word, "settled within the limit", "", word == "settled"),
        ("scrolled_up_throughout", f"scrolled {scrolled}, at each hold "
         f"{[h['scrolled_up'] for h in holds.values()]}, at the end {still}", "all true", "", up),
        ("growth_mb", diff_mb(after, start), env_f("HELD_GROWTH_MB"), " MB", grew(after, start, env_f("HELD_GROWTH_MB"))),
        ("growth_150_to_last_hold_mb", diff_mb(rss_last, rss_150), env_f("HELD_SLOPE_MB"), " MB",
         grew(rss_last, rss_150, env_f("HELD_SLOPE_MB"))),
        ("jumped_to_the_latest", jumped, True, "", jumped),
        ("jump_growth_mb", diff_mb(after_jump, after), env_f("HELD_JUMP_MB"), " MB",
         grew(after_jump, after, env_f("HELD_JUMP_MB"))),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
    ]
    finish(case, start, after, checks, {"steps": lt_steps(), "turn_s": took, "holds": holds, "key_ms": rnd(vals),
                                        "rss_after_jump_mb": mb(after_jump)}, wl)


# ---------------------------------------------------------------- turns
def turns_case():
    case, n = "turns", int(os.environ["TURNS"])
    limit_s = env_f("TURNS_LIMIT_S")
    wl = (f"{n} turns replayed live, each sent after the one before ended ({os.environ.get('TURNS_PROMPTS', 'hello|table|run|edit|persian').replace('|', ', ')} "
          "answers in turn), yolo")
    start = start_chat(case, wl)
    prompts = os.environ.get("TURNS_PROMPTS", "hello|table|run|edit|persian").split("|")
    t0 = time.perf_counter()
    marks, turn_ms, missed, done = {}, [], 0, 1
    for i in range(2, n + 1):
        if time.perf_counter() - t0 > limit_s:
            break
        send_text(prompts[i % len(prompts)])
        t1 = time.perf_counter()
        move(*REST)
        took = wait_turn(IDLE, t1)
        done += 1
        if took is None:
            missed += 1
            time.sleep(1)
        else:
            turn_ms.append(took)
        time.sleep(0.2)
        if i in (4, 10, 20, 50, 100, 150, 200) or i == n:
            marks[i] = round((rss() or 0) / 1024)
            log(f"turn {i}: {marks[i]} MB, {round(time.perf_counter() - t0)} s")
    took_s = round(time.perf_counter() - t0, 1)
    after = settle(60)
    vals = [keylat() for _ in range(3)]
    png((0, 0, 1280, 800), f"{case}-end")
    wheel = [wheel_once(4), wheel_once(5)]
    kw = worst(vals)
    checks = [
        ("turns_made", done, n, "", done >= n),
        ("time_s", took_s, limit_s, " s", took_s <= limit_s),
        ("growth_mb", diff_mb(after, start), env_f("TURNS_GROWTH_MB"), " MB", grew(after, start, env_f("TURNS_GROWTH_MB"))),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
    ]
    finish(case, start, after, checks, {"turns": done, "turns_not_seen_running": missed, "total_s": took_s,
                                        "turn_ms_median": round(statistics.median(turn_ms)) if turn_ms else None,
                                        "rss_mb_at_turn": marks, "wheel_ms": rnd(wheel), "key_ms": rnd(vals)}, wl)


# ---------------------------------------------------------------- tabs
def tabs_case():
    case, n = "tabs", int(os.environ["TABS"])
    limit_s = env_f("TABS_LIMIT_S")
    wl = (f"{n} files (about 4 KB each) opened one by one from Quick Open (a tab each), keys tried in the chat box, then "
          f"all closed with ctrl+w, the RSS settled")
    start = start_chat(case, wl)
    t0 = time.perf_counter()
    opened = 0
    for i in range(n):
        if time.perf_counter() - t0 > limit_s:
            break
        key("ctrl+p")
        time.sleep(0.25)
        type_text(f"f{i:03}.rs", gap=0.01)
        time.sleep(0.45)
        key("Return")
        time.sleep(0.15)
        opened += 1
        if i == 49:
            png((0, 0, 1280, 800), f"{case}-50-open")
    open_kb = settle(30)
    png((0, 0, 1280, 800), f"{case}-all-open")
    open_keys = [keylat() for _ in range(3)]
    # The editor has the focus again for ctrl+w (the probe clicked the chat box).
    click(600, 300)
    time.sleep(0.3)
    for _ in range(opened + 5):
        key("ctrl+w")
        time.sleep(0.06)
    time.sleep(5)
    png((0, 0, 1280, 800), f"{case}-closed")
    after = settle(60)
    closed_keys = [keylat() for _ in range(3)]
    took_s = round(time.perf_counter() - t0, 1)
    kw = worst(open_keys + closed_keys)
    checks = [
        ("tabs_opened", opened, n, "", opened >= n),
        ("time_s", took_s, limit_s, " s", took_s <= limit_s),
        ("growth_after_close_mb", diff_mb(after, start), env_f("TABS_GROWTH_MB"), " MB", grew(after, start, env_f("TABS_GROWTH_MB"))),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
    ]
    finish(case, start, after, checks, {"tabs": opened, "rss_open_mb": mb(open_kb), "total_s": took_s,
                                        "key_open_ms": rnd(open_keys), "key_closed_ms": rnd(closed_keys)}, wl)


def palette(title):
    """A command run from the palette by its title."""
    key("ctrl+shift+p")
    time.sleep(0.3)
    type_text(title, gap=0.01)
    time.sleep(0.35)
    key("Return")
    time.sleep(0.4)


TERM_AT = (600, 690)  # in the panel under the editor, in the first layout: the terminal's own lines


def moves_case():
    case, n = "moves", int(os.environ["MOVES"])
    limit_s = env_f("MOVES_LIMIT_S")
    wl = (f"{n} rounds of whole panes moved from the palette (Move Panel Left, Move Panel To Bottom, the chat's pane "
          f"Move Pane To Center, Reset Layout), a terminal open with output, the RSS settled")
    start = start_chat(case, wl)
    # A terminal with scrollback (shown from the palette, the keys given by a click in it), then the keys back in
    # the chat box.
    palette("Focus Terminal")
    time.sleep(1.5)
    click(*TERM_AT)
    time.sleep(0.3)
    type_text("seq 1 400", gap=0.01)
    key("Return")
    time.sleep(1)
    whole = (0, 0, 1280, 800)
    png(whole, f"{case}-before")
    click(*box()[0])
    time.sleep(0.3)
    before = grab(whole)
    t0 = time.perf_counter()
    rounds, moved = 0, 0
    for i in range(n):
        if time.perf_counter() - t0 > limit_s:
            break
        palette("Move Panel Left")
        palette("Move Panel To Bottom")
        click(*box()[0])
        time.sleep(0.2)
        palette("Move Pane To Center")
        # The chat's pane in the centre: the window is not as it was.
        moved += bits(before, grab(whole)) > 50000
        if i == 0:
            png(whole, f"{case}-chat-centre")
        palette("Reset Layout")
        rounds += 1
    time.sleep(2)
    png(whole, f"{case}-after")
    after = settle(60)
    keys_after = [keylat() for _ in range(3)]
    # The same shell all the while: its history still has the command typed before the moves.
    palette("Focus Terminal")
    time.sleep(0.5)
    click(*TERM_AT)
    time.sleep(0.3)
    type_text("history 3", gap=0.01)
    key("Return")
    time.sleep(1)
    png(whole, f"{case}-same-shell")
    took_s = round(time.perf_counter() - t0, 1)
    kw = worst(keys_after)
    checks = [
        ("rounds", rounds, n, "", rounds >= n),
        ("moved", moved, rounds, "", moved >= rounds),
        ("time_s", took_s, limit_s, " s", took_s <= limit_s),
        ("growth_mb", diff_mb(after, start), env_f("MOVES_GROWTH_MB"), " MB", grew(after, start, env_f("MOVES_GROWTH_MB"))),
        ("key_worst_ms", round(kw), KEY_BUDGET, " ms", kw <= KEY_BUDGET),
    ]
    finish(case, start, after, checks, {"rounds": rounds, "total_s": took_s, "key_ms": rnd(keys_after)}, wl)

if mode == "stream100":
    stream_case(mode, env_f("STREAM100_KB"), env_f("STREAM100_GROWTH_MB"), env_f("STREAM100_LIMIT_S"))
elif mode == "stream1m":
    stream_case(mode, env_f("STREAM1M_KB"), env_f("STREAM1M_GROWTH_MB"), env_f("STREAM1M_LIMIT_S"))
elif mode == "dense":
    word = os.environ.get("DENSE_WORD", "wdense")
    stream_case(mode, env_f("DENSE_KB"), env_f("DENSE_GROWTH_MB"), env_f("DENSE_LIMIT_S"), word,
                "one table" if word == "wtable" else "small code blocks")
elif mode == "longturn":
    longturn_case()
elif mode == "longheld":
    longheld_case()
elif mode == "turns":
    turns_case()
elif mode == "tabs":
    tabs_case()
elif mode == "moves":
    moves_case()
else:
    sys.exit(f"no case {mode}")
PY

# What a tab's files are: TABS small Rust files in the project's files/ folder (f000.rs, f001.rs ...).
cat >target/ui/tabfiles.py <<'PY'
import os
import sys

os.makedirs("/tmp/work/files", exist_ok=True)
for i in range(int(sys.argv[1])):
    with open(f"/tmp/work/files/f{i:03}.rs", "w") as f:
        for j in range(120):
            f.write(f"pub fn func_{i}_{j}(x: u32) -> u32 {{ x + {j} }}\n")
PY

budget_env="KEY_BUDGET_MS=$KEY_BUDGET_MS KEY_TIMEOUT_S=$KEY_TIMEOUT_S CLEAR_RETURN_MB=$CLEAR_RETURN_MB \
STREAM_RSS_CAP_MB=$STREAM_RSS_CAP_MB STREAM100_KB=$STREAM100_KB STREAM100_GROWTH_MB=$STREAM100_GROWTH_MB \
STREAM100_LIMIT_S=$STREAM100_LIMIT_S STREAM1M_KB=$STREAM1M_KB STREAM1M_GROWTH_MB=$STREAM1M_GROWTH_MB \
STREAM1M_LIMIT_S=$STREAM1M_LIMIT_S DENSE_KB=$DENSE_KB DENSE_GROWTH_MB=$DENSE_GROWTH_MB DENSE_LIMIT_S=$DENSE_LIMIT_S \
LONG_STEPS=$LONG_STEPS LONG_GROWTH_MB=$LONG_GROWTH_MB LONG_LIMIT_S=$LONG_LIMIT_S \
HELD_STEPS=$HELD_STEPS HELD_GROWTH_MB=$HELD_GROWTH_MB HELD_SLOPE_MB=$HELD_SLOPE_MB HELD_JUMP_MB=$HELD_JUMP_MB \
HELD_LIMIT_S=$HELD_LIMIT_S \
TURNS=$TURNS TURNS_PROMPTS='${TURNS_PROMPTS:-hello|table|run|edit|persian}' DENSE_WORD=${DENSE_WORD:-wdense} TURNS_GROWTH_MB=$TURNS_GROWTH_MB TURNS_LIMIT_S=$TURNS_LIMIT_S TABS=$TABS TABS_GROWTH_MB=$TABS_GROWTH_MB \
TABS_LIMIT_S=$TABS_LIMIT_S CLEAR_SETTLE_S=$CLEAR_SETTLE_S MOVES=$MOVES MOVES_GROWTH_MB=$MOVES_GROWTH_MB \
MOVES_LIMIT_S=$MOVES_LIMIT_S"

# The places given (UI_AT_..., as perf.sh names them), passed on to the python in the container.
if env | grep '^UI_AT_' | grep -qv '^UI_AT_[A-Z_]*=[0-9][0-9 ]*$'; then
  echo "a UI_AT_ place is numbers with spaces between" >&2
  exit 2
fi
places=$(env | sed -n "s/^\(UI_AT_[A-Z_]*\)=\([0-9 ]*\)$/\1='\2'/p" | tr '\n' ' ')

failed=0
# A new container, the window started in yolo mode (commands and edits run without asking); $2, when given, is run in
# the container first. Then the case, whose PASS or FAIL line is the case's; a case that gave no result is a failure.
case_run() {
  name=$1
  calm
  $u start >/dev/null
  $u sh "echo '{\"arena.syncChats\": false, \"mcp.arenaTools\": false, \"mcp.coreIntelTools\": false, \"codeArena.scenes.show\": \"off\", \"agent.mode\": \"yolo\"}' >/tmp/home/config/settings.json"
  [ -z "${2:-}" ] || $u sh "$2"
  $u restart
  seen=$(wc -l <"$out")
  $u sh "$places PERF_REPS=1 PERF_RENDERER=memory PERF_MEMORY=$UI_MEMORY $budget_env python3 /src/$py $name" ||
    echo "the driver of $name ended with an error" >&2
  if [ "$(wc -l <"$out")" -le "$seen" ]; then
    echo "FAIL $name: the case gave no result"
    failed=1
  fi
  # The window's log kept (with UI_ENV=CODE_ARENA_MEMDIAG=1 it holds the diagnostic's lines).
  $u log >"target/ui/perf-memory/$name-app.log" 2>&1 || true
  grep -i panicked "target/ui/perf-memory/$name-app.log" >&2 && echo "the window panicked in $name" >&2 || true
  $u stop
}

case $part in all | stream100) case_run stream100 ;; esac
case $part in all | stream1m) case_run stream1m ;; esac
case $part in all | dense) case_run dense ;; esac
case $part in all | longturn) case_run longturn ;; esac
case $part in all | longheld) case_run longheld ;; esac
case $part in all | turns) case_run turns ;; esac
case $part in all | tabs) case_run tabs "python3 /src/target/ui/tabfiles.py $TABS" ;; esac
case $part in all | moves) case_run moves ;; esac

status=0
python3 - "$out" <<'PY' || status=$?
import json, sys
rows = [json.loads(l) for l in open(sys.argv[1]) if l.strip()]
print()
print(f"{'case':<10} {'before MB':>9} {'after MB':>9} {'growth':>7} {'clear':>7} {'key ms':>7}  verdict")
for r in rows:
    c = {k["name"]: k["value"] for k in r["checks"]}
    clear = c.get("after_clear_over_start_mb")
    print(f"{r['case']:<10} {r['rss_before_mb'] or '-':>9} {r['rss_after_mb'] or '-':>9} {r['growth_mb'] or '-':>7} "
          f"{'-' if clear is None else clear:>7} {c.get('key_worst_ms') or '-':>7}  {r['verdict']}")
    for k in r["checks"]:
        if not k["ok"]:
            print(f"           {k['name']}: {k['value']}{k['unit']} (budget {k['budget']}{k['unit']})")
sys.exit(1 if any(r["verdict"] == "FAIL" for r in rows) else 0)
PY
[ "$failed" = 0 ] || status=1
trap - EXIT
exit $status
