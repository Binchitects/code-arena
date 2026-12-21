#!/usr/bin/env python3
"""Runs one prompt the way an editor does: through `code-arena ide --stdio --client vscode`, then prints what happened
as the stream-json lines `gate.py` reads from `-p` (start, notice, result), so the gate's judges work unchanged.
Used by `gate.py --chat`: the question it answers is whether a chat turn, like a `-p` run, goes on until the work is
done. Nothing is written but those lines on standard output; the driver's own words go to standard error."""
import json
import os
import signal
import subprocess
import sys
import threading
import time


def main() -> int:
    argv = sys.argv[1:]
    # driver BIN MODE FOLDER TEXT
    if len(argv) != 4:
        print("usage: chat_driver.py BIN MODE FOLDER TEXT", file=sys.stderr)
        return 2
    bin_, mode, folder, text = argv
    child = subprocess.Popen([bin_, "ide", "--stdio", "--client", "vscode", "--mode", mode, "-C", folder],
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=sys.stderr, text=True, bufsize=1)

    def say(obj) -> None:
        child.stdin.write(json.dumps(obj) + "\n")
        child.stdin.flush()

    def out(obj) -> None:
        print(json.dumps(obj), flush=True)

    def stop(*_):
        try:
            say({"type": "stop"})
            say({"type": "quit"})
        except (OSError, ValueError):
            pass
        child.terminate()
        sys.exit(143)

    signal.signal(signal.SIGTERM, stop)
    # A silent driver is a dropped one: the program says "alive" every 5 s, so a reader that sees nothing for a long
    # while is not the program thinking.
    lines: list[dict] = []
    done = threading.Event()

    def read() -> None:
        for line in child.stdout:
            try:
                lines.append(json.loads(line))
            except ValueError:
                continue
        done.set()

    threading.Thread(target=read, daemon=True).start()
    seen = 0
    sent = False
    answer: list[str] = []
    version = None
    out({"type": "start", "model": os.environ.get("ARENA_MODEL"), "edition": "chat", "session": None})
    while True:
        while seen < len(lines):
            v = lines[seen]
            seen += 1
            t = v.get("type")
            if os.environ.get("CHAT_DRIVER_TRACE") and t != "alive":
                print(f"driver: {t} {json.dumps(v)[:160]}", file=sys.stderr, flush=True)
            if t == "remote_hello" and version is None:
                version = v.get("version")
                say({"type": "remote_hello", "protocol": v.get("protocol"), "version": version, "client": "vscode",
                     "can": []})
                say({"type": "hello"})
            elif t == "state" and not sent:
                sent = True
                say({"type": "send", "text": text})
            elif t == "notice":
                out({"type": "notice", "text": v.get("text", "")})
            elif t in ("remote_refused", "refused", "project_needed", "error"):
                out({"type": "result", "result": json.dumps(v)[:300], "is_error": True})
                say({"type": "quit"})
                return 1
            elif t in ("text", "assistant", "answer") and isinstance(v.get("text"), str):
                answer.append(v["text"])
            elif t == "turn_end":
                out({"type": "result", "result": "".join(answer)[-4000:] or "(the turn ended)",
                     "is_error": False})
                say({"type": "quit"})
                try:
                    child.wait(timeout=20)
                except subprocess.TimeoutExpired:
                    child.terminate()
                return 0
        if done.is_set() and seen >= len(lines):
            out({"type": "result", "result": "the program ended before the turn did", "is_error": True})
            return 1
        time.sleep(0.2)


if __name__ == "__main__":
    sys.exit(main())
