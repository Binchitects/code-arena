"""What every pty script shares: the chat under test is never waited for without a time limit, the script always
says where it stopped, and the chat's terminal is read while its end is waited for.

On CI's macOS runners the step that runs these scripts sat for hours with no output; the first script never ended.
Each then sent Ctrl+D and waited with os.waitpid(pid, 0), with no limit and no longer reading the pty; that wait is
where it most likely stopped. The likeliest cause (not proven, since no Mac was at hand) is BSD's tty close: a
process's last close of its terminal waits until what it wrote there is read by the other side, so the chat could
not finish ending while the script no longer read. Linux does not wait so, and there the scripts passed. So the end
is waited for while what the chat writes is read, with a time limit; a killed chat is reaped the same way; and the
whole script has a time limit of its own, past which the chat is killed and the last of its output printed.

Use, in a script run as python3 tests/pty/NAME.py (its folder is then on sys.path):
    import ptyrun
    pid, fd = pty.fork()
    if pid == 0: ...exec the chat...
    ptyrun.watch(pid, fd, lambda: buf)      # right after the fork, in the script's own process
    ...
    status, more = ptyrun.finish(pid, fd, buf); buf += more
"""
import atexit, os, re, select, signal, sys, time

# A step's log shows each script's lines as they come, not all at its end.
sys.stdout.reconfigure(line_buffering=True)

SCRIPT_SECONDS = 120
# How long a killed chat is given to be reaped while its terminal is read.
REAP_SECONDS = 5
# At most this much of a chat's unread output is taken in after a limit is reached.
PENDING_BYTES = 1 << 20
ANSI = re.compile(rb"\x1b\[[0-9;?]*[A-Za-z]")
# The line the chat says once a turn has ended (run.rs usage_line): "12.4k in · 310 out · 3 requests". Ctrl+D is
# taken only at the prompt; sent while a turn still runs, it is dropped.
TURN_ENDED = rb" out \xc2\xb7 \d+ requests?"
_child = None  # (pid, fd) of the chat watched, until it is reaped


def tail(output, n=2000):
    """The last n characters of what the chat wrote, without its terminal codes."""
    return ANSI.sub(b"", output).decode(errors="replace")[-n:]


def _pending(fd):
    """What the chat has written and nobody read yet (at most PENDING_BYTES), without waiting for more."""
    got = b""
    while len(got) < PENDING_BYTES:
        try:
            ready, _, _ = select.select([fd], [], [], 0)
            if not ready:
                break
            chunk = os.read(fd, 4096)
        except OSError:
            break
        if not chunk:
            break
        got += chunk
    return got


def _reap(pid, fd, end):
    """Waits until `end` (a time.monotonic()) for `pid` to end, reading its terminal meanwhile so its end is never held
    by output nobody reads. Returns (status, what it wrote), status None when it had not ended by then."""
    got = b""
    closed = False
    while True:
        try:
            done, status = os.waitpid(pid, os.WNOHANG)
        except ChildProcessError:
            # Reaped already, by somebody else: its status is not known, so it is not a clean end.
            return -1, got
        if done:
            return status, got + _pending(fd)
        if time.monotonic() > end:
            return None, got
        if closed:
            # Its terminal is closed and it is still ending: nothing to read, only its end to wait for.
            select.select([], [], [], 0.01)
            continue
        ready, _, _ = select.select([fd], [], [], 0.1)
        if not ready:
            continue
        try:
            chunk = os.read(fd, 4096)
        except OSError:
            # EIO: every copy of its terminal is closed (Linux says so this way; macOS reads nothing).
            chunk = b""
        if chunk:
            got += chunk
        else:
            closed = True


def _kill(pid, fd):
    """Kills `pid` and reaps it, reading its terminal meanwhile, for at most REAP_SECONDS. Returns what it wrote."""
    global _child
    try:
        os.kill(pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    status, got = _reap(pid, fd, time.monotonic() + REAP_SECONDS)
    if status is not None and _child and _child[0] == pid:
        _child = None
    return got


def _kill_watched():
    if _child:
        _kill(*_child)


def watch(pid, fd, output, seconds=SCRIPT_SECONDS):
    """Kills the chat when the script ends without having waited for it (a failed assertion), and ends the script
    with the chat's last output once it has run `seconds` in all. `output` gives what the script has read so far."""
    global _child
    _child = (pid, fd)
    atexit.register(_kill_watched)

    def ring(_sig, _frame):
        last = output() + _pending(fd)
        if _child:
            last += _kill(*_child)
        name = os.path.basename(sys.argv[0])
        sys.stderr.write(f"{name}: still running after {seconds} s, so the chat was killed. Its last output:\n{tail(last)}\n")
        sys.stderr.flush()
        os._exit(1)

    signal.signal(signal.SIGALRM, ring)
    signal.alarm(seconds)


def finish(pid, fd, output=b"", t=30):
    """Waits up to t seconds for the chat to end, reading all it writes meanwhile. Returns its wait status and what it
    wrote after `output`. Past t, the chat is killed and an AssertionError says so with its last output."""
    global _child
    status, got = _reap(pid, fd, time.monotonic() + t)
    if status is None:
        got += _kill(pid, fd)
        raise AssertionError(f"the chat had not ended {t} s after it was told to leave. Its last output:\n{tail(output + got)}")
    if _child and _child[0] == pid:
        _child = None
    return status, got
