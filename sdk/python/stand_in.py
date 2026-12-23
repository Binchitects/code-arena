#!/usr/bin/env python3
"""A stand-in for the program, for the tests of both clients: it plays the part STAND_IN names, and says what it was
given in its last line."""

import json
import os
import signal
import sys
import time


def say(**line):
    sys.stdout.write(json.dumps(line, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def main():
    part = os.environ.get("STAND_IN", "answers")
    if part == "wrong":
        sys.stderr.write("error: unexpected argument '--no-such'\n")
        return 2
    prompt = "" if part == "deaf" else sys.stdin.buffer.read().decode("utf-8")
    given = {"args": sys.argv[1:], "prompt": prompt, "folder": os.getcwd()}
    resumed = [a.split("=", 1)[1] for a in sys.argv if a.startswith("--resume=")]
    session = resumed[0] if resumed else "s-1"
    if part == "unsigned":
        say(type="result", result="not signed in", is_error=True, exit_reason="error", session=None, model=None,
            needs_decision=[], usage={}, duration_ms=None, steps=None, tool_calls=None, unfinished=None)
        return 1
    if part == "old":
        say(type="start", session=session, model="qwen", edition="standalone")
    else:
        say(type="start", format=2 if part == "later" else 1, session=session, model="qwen", edition="standalone")
    if part == "later":
        time.sleep(60)
    if part in ("slow", "lingers", "stubborn"):
        if part == "stubborn":
            signal.signal(signal.SIGTERM, signal.SIG_IGN)
        else:
            signal.signal(signal.SIGTERM, lambda *_: (time.sleep(0.5 if part == "lingers" else 0), os._exit(143)))
        say(type="text", text="working")
        time.sleep(60)
    if part == "late":
        say(type="result", result="the run was ended after 1 seconds (--max-seconds)", is_error=True,
            exit_reason="max_seconds", session=None, model=None, needs_decision=[], usage={}, duration_ms=1000)
        return 4
    if part == "waits":
        say(type="result", result="I need a yes.", is_error=False, exit_reason="needs_decision", session=session,
            model="qwen", needs_decision=[{"tool": "run_shell", "subject": "make all\nmake test", "title": "Run it?"}],
            usage={}, duration_ms=5, steps=1, tool_calls=0)
        return 3
    if part == "crashes":
        sys.stderr.write("thread 'main' has overflowed its stack\n")
        sys.stderr.flush()
        os.kill(os.getpid(), signal.SIGABRT)
    if part == "outlived" and os.fork() == 0:
        # A program that the run left behind, with the run's output still open.
        time.sleep(30)
        os._exit(0)
    if part == "outlived":
        return 1
    sys.stderr.write("a hint for a person\n" * (20000 if part == "loud" else 1))
    say(type="thinking", text="Hm.")
    say(type="colours", text="a kind that came later")
    sys.stdout.write("a line that is no JSON\n[1, 2]\n")
    say(type="tool_start", id="c1", name="read_file", subject="a.txt")
    say(type="tool_end", id="c1", name="read_file", subject="a.txt", is_error=False, output="sal\u00e2m \u2028 \u4f60", ms=2)
    say(type="notice", text="said")
    for n in range(20000 if part == "loud" else 1):
        say(type="text", text="It says sal\u00e2m.", new="a field that came later")
    say(type="step_end")
    say(type="result", result="It says sal\u00e2m.", is_error=False, exit_reason="completed", session=session,
        model="qwen", needs_decision=[], usage={"input_tokens": 9, "cached_tokens": 0, "output_tokens": 3},
        duration_ms=12, steps=2, tool_calls=1, unfinished=None, cost=0.5, currency="$", given=given)
    if part == "tidies":
        time.sleep(1)
    return 0


sys.exit(main())
