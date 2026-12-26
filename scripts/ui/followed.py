#!/usr/bin/env python3
r"""The window with a phone following its session, for the measurements of latency.sh and perf.sh: a stand-in for the
process that answers phones, and the program beside it.

    UI_BIN=scripts/ui/followed.py UI_ENV="FOLLOWED=/src/target/debug/code-arena ARENA_PROJECT=p-test" \
        scripts/ui/latency.sh
    BIN=scripts/ui/followed.py FOLLOWED=target/debug/code-arena \
        UI_ENV="FOLLOWED=/src/target/debug/code-arena ARENA_PROJECT=p-test" scripts/ui/perf.sh typing

The project is needed, here and for the program it is held against: with none the window asks nothing of the model, and
no turn goes through the line. perf.sh names this file as what it measured: say beside it which program FOLLOWED was.

Phones are switched on in the settings of the test's own home. The stand-in follows whatever session the window lends,
from its first moment to its last, and reads all it says: what a following phone costs the window, without the network
and without the phone. What it read is counted in /tmp/followed.json, so that a measurement that nobody followed is not
taken for one. The lines are those of docs/phone-protocol.md, "On the computer".
"""
import fcntl
import json
import os
import socket
import sys
import threading
import time

program = os.environ.get("FOLLOWED", "/src/target/debug/code-arena")
home = os.environ.get("CODE_ARENA_HOME", "")
if len(sys.argv) < 2 or sys.argv[1] != "ide" or not home:
    os.execv(program, [program, *sys.argv[1:]])

counted = {"lines": 0, "bytes": 0, "followed": 0, "states": 0, "turns": 0}


def lent(conn, read):
    conn.sendall(b'{"type":"lend_hello","ok":true,"lend":1}\n')
    session = None
    for line in read:
        counted["lines"] += 1
        counted["bytes"] += len(line)
        # As the process does with each: read, to be sent on.
        m = json.loads(line)
        if m["type"] == "lend_session" and m.get("session") and m["session"] != session:
            session = m["session"]
            conn.sendall(json.dumps({"type": "lend_follow", "session": session, "to": 1}).encode() + b"\n")
            counted["followed"] += 1
        if m["type"] == "lend" and m["m"]["type"] == "state":
            counted["states"] += 1
        if m["type"] == "lend" and m["m"]["type"] == "turn_end":
            counted["turns"] += 1


def tells():
    said = None
    while True:
        now = json.dumps(counted)
        if now != said:
            with open("/tmp/followed.tmp", "w") as f:
                f.write(now)
            os.replace("/tmp/followed.tmp", "/tmp/followed.json")
            said = now
        time.sleep(0.5)


def answers(conn):
    with conn, conn.makefile("rb") as read:
        m = json.loads(read.readline() or b"{}")
        if m.get("key") != "stand-in":
            return
        if m.get("verb") == "ping":
            conn.sendall(b'{"ok":true,"version":"0"}\n')
        elif m.get("type") == "lend_hello":
            lent(conn, read)


def stands(ready):
    os.setsid()
    data = os.path.join(home, "data")
    lock = open(os.path.join(data, "phone.lock"), "a")
    fcntl.flock(lock, fcntl.LOCK_EX)
    listener = socket.create_server(("127.0.0.1", 0))
    with open(os.path.join(data, "phone.instance"), "w") as f:
        json.dump({"format": 1, "port": listener.getsockname()[1], "key": "stand-in", "pid": os.getpid(), "version": "0"}, f)
    threading.Thread(target=tells, daemon=True).start()
    os.write(ready, b"1")
    os.close(ready)
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=answers, args=(conn,), daemon=True).start()


settings = os.path.join(home, "config", "settings.json")
with open(settings) as f:
    kept = json.load(f)
kept.update({"phone.enabled": True, "phone.atLogin": False})
with open(settings, "w") as f:
    json.dump(kept, f)

# A window opened again finds the stand-in of the one before.
held = open(os.path.join(home, "data", "phone.lock"), "a")
try:
    fcntl.flock(held, fcntl.LOCK_EX | fcntl.LOCK_NB)
    free = True
    fcntl.flock(held, fcntl.LOCK_UN)
except BlockingIOError:
    free = False
held.close()
if free:
    read, write = os.pipe()
    if os.fork() == 0:
        os.close(read)
        stands(write)
    os.close(write)
    os.read(read, 1)
    os.close(read)
os.execv(program, [program, *sys.argv[1:]])
