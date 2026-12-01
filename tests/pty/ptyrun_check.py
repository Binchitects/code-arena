#!/usr/bin/env python3
"""ptyrun itself, on this system's own pty: a child that writes far more than a pty holds still ends, one that
never ends is killed at the time limit, a script past its own limit ends with its child killed (with output nobody
read) and the child's last words printed, and a script that fails before it waits leaves no child behind.

Run: python3 tests/pty/ptyrun_check.py. Exit code 0 when it holds; an assertion says what did not.
"""
import os, pty, select, subprocess, sys, textwrap, time
import ptyrun

# 1. Far more than a pty buffers: waiting for the end without reading would never end, since the child blocks on
#    its full terminal (on Linux from about 20 KB).
LOT = 256 * 1024
pid, fd = pty.fork()
if pid == 0:
    os.write(1, b"x" * LOT + b"\nthe end\n")
    os._exit(7)
started = time.monotonic()
status, more = ptyrun.finish(pid, fd, b"", t=20)
assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == 7, status
assert more.count(b"x") == LOT and more.endswith(b"the end\r\n"), (len(more), more[-40:])
print(f"a child that wrote {LOT} bytes ended and was read whole in {time.monotonic() - started:.2f} s")

# 2. A child that never ends is killed at the limit, and the error carries its last output.
pid, fd = pty.fork()
if pid == 0:
    os.write(1, b"\x1b[1mstill here\x1b[0m\n")
    while True:
        time.sleep(60)
started = time.monotonic()
try:
    ptyrun.finish(pid, fd, b"before ", t=1)
    raise SystemExit("finish returned for a child that never ends")
except AssertionError as e:
    took = time.monotonic() - started
    assert "had not ended 1 s" in str(e) and "before still here" in str(e), str(e)
    assert took < 5, took
try:
    os.kill(pid, 0)
    raise SystemExit("the child is still alive")
except ProcessLookupError:
    pass
print(f"a child that never ends was killed after {took:.2f} s, its last output said")

# 2b. A child killed with output nobody read is reaped within the limit, and what it wrote is returned.
pid, fd = pty.fork()
if pid == 0:
    os.write(1, b"unread " * 50)
    while True:
        time.sleep(60)
# Its words are on the terminal (select says so without reading them); nothing here reads them.
assert select.select([fd], [], [], 5)[0], "the child wrote nothing"
started = time.monotonic()
got = ptyrun._kill(pid, fd)
took = time.monotonic() - started
assert b"unread" in got and took < ptyrun.REAP_SECONDS, (took, got[:80])
try:
    os.kill(pid, 0)
    raise SystemExit("the killed child is still alive")
except ProcessLookupError:
    pass
print(f"a child killed with {len(got)} bytes nobody read was reaped in {took:.2f} s, with its output")

# 3. A whole script past its own limit: the child, blocked on more output than anybody read, is killed and reaped,
#    and the script exits 1 and prints the child's last output.
here = os.path.dirname(os.path.abspath(__file__))
script = textwrap.dedent("""
    import os, pty, sys, time
    sys.path.insert(0, sys.argv[1])
    import ptyrun
    pid, fd = pty.fork()
    if pid == 0:
        os.write(1, b"waiting for a word that never comes\\n" + b"y" * 65536)
        while True:
            time.sleep(60)
    print("child", pid)
    buf = b"read so far: "
    ptyrun.watch(pid, fd, lambda: buf, seconds=1)
    while True:
        time.sleep(60)
""")
started = time.monotonic()
r = subprocess.run([sys.executable, "-c", script, here], capture_output=True, text=True, timeout=30)
took = time.monotonic() - started
assert r.returncode == 1, (r.returncode, r.stdout, r.stderr)
assert "still running after 1 s" in r.stderr and "y" * 1000 in r.stderr, r.stderr[-300:]
child = int(r.stdout.split()[1])
try:
    os.kill(child, 0)
    raise SystemExit("the script's child is still alive")
except ProcessLookupError:
    pass
print(f"a script past its limit ended in {took:.2f} s with its child killed and its last output printed")

# 4. A script that fails before it waits (an assertion) does not leave its child running.
script = textwrap.dedent("""
    import os, pty, sys, time
    sys.path.insert(0, sys.argv[1])
    import ptyrun
    pid, fd = pty.fork()
    if pid == 0:
        while True:
            time.sleep(60)
    print("child", pid)
    ptyrun.watch(pid, fd, lambda: b"")
    assert False, "what the chat showed was not what was asked"
""")
r = subprocess.run([sys.executable, "-c", script, here], capture_output=True, text=True, timeout=30)
assert r.returncode == 1 and "what the chat showed" in r.stderr, (r.returncode, r.stderr)
child = int(r.stdout.split()[1])
try:
    os.kill(child, 0)
    raise SystemExit("a failed script left its child running")
except ProcessLookupError:
    pass
print("a script that failed before waiting killed its child")
