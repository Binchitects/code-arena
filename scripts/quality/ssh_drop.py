"""The cases of ssh_drop.sh (its first lines say what they are): the window's side of a link, spoken over a real ssh to a
real sshd, with a relay between the two that can cut the link or silence it."""

import http.server
import json
import os
import pathlib
import pwd
import queue
import re
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

SSHD, PROGRAM = sys.argv[1:3]
PROC = pathlib.Path("/proc")
SILENCE = float(os.environ.get("SILENCE", "90"))
# The most any one thing may take. Nothing is hurried: what is waited for is an event.
MOST = 120
# Counts its run, says it began, and ends once `go` is there.
COUNTED = "run: echo run >> count; touch began; while [ ! -e go ]; do sleep 0.05; done; echo went"
VERSION = subprocess.run([PROGRAM, "--version"], capture_output=True, text=True, check=True).stdout.split()[-1]


class Failed(Exception):
    pass


def check(so, what):
    if not so:
        raise Failed(what)


def waited(done, what):
    end = time.monotonic() + MOST
    while not (got := done()):
        check(time.monotonic() < end, f"never: {what}")
        time.sleep(0.05)
    return got


class Model(http.server.BaseHTTPRequestHandler):
    """A stand-in: it runs the command of a message `run: COMMAND`, and says "Done." to its result and to all else."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def answer(self, kind, body):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.answer("application/json", json.dumps({"data": [{"id": "qwen"}]}).encode())

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length", 0))) or b"{}")
        command = None
        messages = body.get("messages", [])
        for m in reversed(messages):
            if m["role"] in ("tool", "assistant"):
                break
            found = re.search(r"run: ([^\n]*)", text_of(m))
            if m["role"] == "user" and found:
                command = found[1]
                break
        choice = {"delta": {"content": "Done."}, "finish_reason": "stop"}
        if command:
            call = {"name": "run_shell", "arguments": json.dumps({"command": command})}
            calls = [{"index": 0, "id": f"c{len(messages)}", "function": call}]
            choice = {"delta": {"tool_calls": calls}, "finish_reason": "tool_calls"}
        self.answer("text/event-stream", f"data: {json.dumps({'choices': [choice]})}\n\ndata: [DONE]\n\n".encode())


def text_of(message):
    said = message.get("content") or ""
    return said if isinstance(said, str) else "\n".join(p.get("text", "") for p in said)


class Relay:
    """Carries connections to sshd. `silence`: those there are read no more and closed by nobody. `cut`: they are
    closed at both ends. A connection made after either is carried as ever."""

    def __init__(self, to):
        self.to = to
        self.listener = socket.create_server(("127.0.0.1", 0))
        self.port = self.listener.getsockname()[1]
        self.open = []
        threading.Thread(target=self.accept, daemon=True).start()

    def accept(self):
        while True:
            try:
                ours, _ = self.listener.accept()
            except OSError:
                return
            link = {"ends": (ours, socket.create_connection(("127.0.0.1", self.to))), "silent": threading.Event()}
            self.open.append(link)
            for a, b in (link["ends"], link["ends"][::-1]):
                threading.Thread(target=self.carry, args=(link, a, b), daemon=True).start()

    def carry(self, link, a, b):
        try:
            while data := a.recv(65536):
                if link["silent"].is_set():
                    # What was read is lost, as it is on a line that carries nothing; and so is the rest.
                    return
                b.sendall(data)
        except OSError:
            pass
        if not link["silent"].is_set():
            self.close(link)

    @staticmethod
    def close(link):
        for s in link["ends"]:
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass

    def silence(self):
        for link in self.open:
            link["silent"].set()

    def cut(self):
        for link in self.open:
            self.close(link)
        self.open = []


class Host:
    """sshd on this machine, and the keys that open it."""

    def __init__(self, dir):
        self.dir = dir
        for name in ("host", "user"):
            subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "", "-f", dir / name], check=True)
        shutil.copy(dir / "user.pub", dir / "authorized")
        with socket.create_server(("127.0.0.1", 0)) as s:
            self.port = s.getsockname()[1]
        (dir / "sshd_config").write_text(
            f"ListenAddress 127.0.0.1:{self.port}\nHostKey {dir}/host\nAuthorizedKeysFile {dir}/authorized\n"
            "PidFile none\nUsePAM no\nStrictModes no\nPermitUserRC no\nPasswordAuthentication no\n"
            "KbdInteractiveAuthentication no\nAllowTcpForwarding no\nAllowAgentForwarding no\nX11Forwarding no\n"
            "MaxStartups 100\nLogLevel VERBOSE\n"
        )
        self.sshd = subprocess.Popen([SSHD, "-D", "-e", "-f", dir / "sshd_config"], stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=open(dir / "sshd.log", "w"))
        def answers():
            check(self.sshd.poll() is None, "sshd did not start: " + (dir / "sshd.log").read_text()[-500:])
            try:
                return socket.create_connection(("127.0.0.1", self.port), 1).recv(4) == b"SSH-"
            except OSError:
                return False
        waited(answers, "sshd answers")


def processes():
    """Each process with its state and its command line, as `ps` says them: where there is no /proc."""
    said = subprocess.run(["ps", "-A", "-ww", "-o", "pid=,stat=,args="], capture_output=True, text=True).stdout
    return {int(pid): (state[:1], args) for pid, state, args in
            (l.split(None, 2) for l in said.splitlines() if len(l.split(None, 2)) == 3)}


def stat_of(pid):
    """A process's state and its parent (0 where there is no /proc)."""
    if not PROC.is_dir():
        return processes().get(pid, ("gone",))[0], 0
    try:
        state, parent = (PROC / f"{pid}/stat").read_text().rpartition(")")[2].split()[:2]
        return state, int(parent)
    except (OSError, ValueError):
        return "gone", 0


class Case:
    """A home, a folder and a relay of its own."""

    def __init__(self, name, host):
        self.name, self.host = name, host
        self.dir = host.dir / name
        self.home, self.folder = self.dir / "home", self.dir / "folder"
        self.home.joinpath("config").mkdir(parents=True)
        self.home.joinpath("data").mkdir()
        self.folder.mkdir()
        settings = {"mcp.arenaTools": False, "mcp.coreIntelTools": False, "arena.syncChats": False, "tools.sandbox": "off"}
        self.home.joinpath("config/settings.json").write_text(json.dumps(settings))
        self.home.joinpath("config/credentials.json").write_text("{}")
        self.home.joinpath("data/trust.json").write_text(json.dumps({"folders": {str(self.folder): True}}))
        self.model = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=self.model.serve_forever, daemon=True).start()
        self.relay = Relay(host.port)
        self.links = []
        self.facts = []

    def drivers(self):
        """The processes of this case's Code Arena that run: they have its home in their environment."""
        if not PROC.is_dir():
            ours = f"{PROGRAM} ide --stdio -C {self.folder}"
            return [p for p, (state, args) in processes().items() if state != "Z" and args.startswith(ours)]
        mark = f"CODE_ARENA_HOME={self.home}".encode()
        found = []
        for p in PROC.glob("[0-9]*"):
            try:
                ours = mark in (p / "environ").read_bytes().split(b"\0")
                if ours and (p / "exe").resolve() == pathlib.Path(PROGRAM).resolve():
                    found.append(int(p.name))
            except OSError:
                pass
        return [p for p in found if stat_of(p)[0] not in ("Z", "gone")]

    def files(self):
        """What is in drivers/, but for the locks, which name nobody once free."""
        dir = self.home / "data/drivers"
        return sorted(f.name for f in dir.iterdir() if f.suffix != ".lock") if dir.is_dir() else []

    def held(self):
        """The driver heard that its link went, and goes on."""
        def is_held():
            check(self.drivers(), "the session ended with its link")
            return any(f.endswith(".held") for f in self.files())
        waited(is_held, "the driver is without a link")

    def there(self, name):
        return (self.folder / name).exists()

    def count(self):
        f = self.folder / "count"
        return len(f.read_text().splitlines()) if f.exists() else 0

    def link(self, attach=None, resume=None, shell=None):
        l = Link(self, attach, resume, shell)
        self.links.append(l)
        return l

    def begin(self):
        """The first link, with the command running in its turn."""
        l = self.link()
        l.say({"type": "hello"})
        state = l.until("state")
        l.say({"type": "send", "text": COUNTED, "key": "w-1"})
        l.until("turn_start")
        waited(lambda: self.there("began"), "the command runs")
        return l, state["session"], (l.session or {}).get("key")

    def again(self, session, key):
        """The next link takes the session up as it is."""
        l = self.link({"key": key}, session)
        check((l.session or {}).get("attached") is True, f"the session was not taken up as it is: {l.session}")
        check("w-1" in l.session["took"], f"the message is not named as read: {l.session}")
        l.say({"type": "state"})
        state = l.until("state")
        check(state["session"] == session, "it is another session")
        check(state["running"], "its turn does not run")
        return l

    def ends_once(self, l):
        """The command may end: it ran once, and its turn ends once."""
        (self.folder / "go").touch()
        l.until("turn_end")
        l.say({"type": "state"})
        rest = l.all_until("state")
        check(not any(v["type"] == "turn_end" for v in rest), "the turn ended twice")
        check(not rest[-1]["running"], "a turn runs still")
        check(self.count() == 1, f"the command ran {self.count()} times")

    def quits(self, l):
        """The window closes: nothing is left."""
        l.say({"type": "quit"})
        l.until("bye")
        waited(lambda: not self.drivers(), "no driver is left")
        check(not self.files(), f"left in drivers/: {self.files()}")

    def close(self):
        for l in self.links:
            l.ssh.kill()
            l.ssh.wait()
        self.relay.listener.close()
        self.relay.cut()
        for p in self.drivers():
            os.kill(p, signal.SIGKILL)
        self.model.shutdown()


class Link:
    """The window's side of a link: ssh, started as the window starts it, and the two hellos said."""

    def __init__(self, case, attach, resume, shell):
        gateway = f"http://127.0.0.1:{case.model.server_address[1]}"
        # All of it is this check's own: HOME too, so that nothing of the person's is read or written.
        env = {"HOME": case.home, "CODE_ARENA_HOME": case.home, "NO_COLOR": 1, "NO_PROXY": "127.0.0.1,localhost",
               "ARENA_URL": "https://arena.example", "ARENA_API_KEY": "sk-test-only", "ARENA_GATEWAY_URL": gateway,
               "ARENA_MODEL": "qwen", "ARENA_PROJECT": "p-test"} | ({"SHELL": shell} if shell else {})
        words = ["env", *(f"{k}={v}" for k, v in env.items()), PROGRAM, "ide", "--stdio", "-C", case.folder]
        words += ["--resume", resume] if resume else []
        words += ["--mode", "yolo"]
        dir = case.host.dir
        known = dir / case.name / "known_hosts"
        host_key = (dir / "host.pub").read_text().strip()
        known.write_text(f"[127.0.0.1]:{case.relay.port} {host_key}\n")
        command = ["ssh", "-F", "none", "-T", "-i", dir / "user", "-p", str(case.relay.port)]
        for o in ("BatchMode=yes", "IdentityAgent=none", "IdentitiesOnly=yes", f"UserKnownHostsFile={known}",
                  "GlobalKnownHostsFile=/dev/null", "ServerAliveInterval=5", "ServerAliveCountMax=12"):
            command += ["-o", o]
        command += [f"{pwd.getpwuid(os.getuid()).pw_name}@127.0.0.1", " ".join(f"'{w}'" for w in words)]
        self.said = open(case.dir / f"ssh-{len(case.links) + 1}.log", "w")
        self.ssh = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=self.said, text=True)
        self.lines = queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        theirs = self.next()
        check(theirs["type"] == "remote_hello", f"no hello: {theirs}")
        ours = {"type": "remote_hello", "protocol": theirs["protocol"], "version": VERSION, "holds": True}
        self.say(ours | ({"attach": attach} if attach else {}))
        # A host whose sessions end with their links says nothing of it.
        self.session = self.until("remote_session") if theirs.get("holds") else None

    def read(self):
        for line in self.ssh.stdout:
            self.lines.put(line)
        self.lines.put(None)

    def say(self, v):
        self.ssh.stdin.write(json.dumps(v) + "\n")
        self.ssh.stdin.flush()

    def next(self):
        try:
            line = self.lines.get(timeout=MOST)
        except queue.Empty:
            raise Failed("the host says nothing") from None
        check(line is not None, "the link ended")
        return json.loads(line)

    def all_until(self, kind):
        end = time.monotonic() + MOST
        all = [self.next()]
        while all[-1]["type"] != kind:
            # Its `alive` alone is no answer.
            check(time.monotonic() < end, f"the host never says {kind}")
            all.append(self.next())
        return all

    def until(self, kind):
        return self.all_until(kind)[-1]


def cut(c):
    """The link is cut while a command runs."""
    l, session, key = c.begin()
    driver = c.drivers()
    c.relay.cut()
    at = time.monotonic()
    c.held()
    c.facts.append(f"the host heard of the cut after {time.monotonic() - at:.1f} s")
    l = c.again(session, key)
    c.ends_once(l)
    check(set(driver) <= set(c.drivers()), "another process runs the session")
    c.quits(l)


def silence(c):
    """The link falls silent, and the next one comes while the host still has the first one open."""
    l, session, key = c.begin()
    first = c.relay.open[:]
    # sshd's process of the first link: its end is the host's hearing of it.
    before = sshd_sessions(c, c.drivers())
    c.relay.silence()
    time.sleep(SILENCE)
    check(c.drivers(), "the session ended with its link")
    heard = any(f.endswith(".held") for f in c.files())
    c.facts.append(f"after {SILENCE:.0f} s of silence the host had {'' if heard else 'not '}heard of it")
    l = c.again(session, key)
    c.relay.open = [x for x in c.relay.open if x not in first]
    for x in first:
        c.relay.close(x)
    waited(lambda: all(stat_of(p)[0] in ("Z", "gone") for p in before), "sshd ends the first link")
    # The first link's end is not the session's, nor its link's.
    c.ends_once(l)
    l.say({"type": "send", "text": "hello", "key": "w-2"})
    l.until("turn_end")
    check(not any(f.endswith(".held") for f in c.files()), "the session is without a link")
    c.quits(l)


def term(c):
    """The host ends its process of the link, as it does when it stops its ssh service."""
    l, session, key = c.begin()
    sessions = sshd_sessions(c, c.drivers())
    check(sessions, "sshd's process of the link was not found")
    for p in sessions:
        os.kill(p, signal.SIGTERM)
    c.held()
    l = c.again(session, key)
    c.ends_once(l)
    c.quits(l)


def quits(c):
    """The window closes while a command runs: its session ends with it, at once."""
    l, _, _ = c.begin()
    c.quits(l)
    check(c.count() == 1, f"the command ran {c.count()} times")


# The files a new account has, as Debian's are: `.bashrc` is read by a login shell through `.profile`, and by an
# interactive one alone.
PROFILE = 'if [ -n "$BASH_VERSION" ] && [ -f "$HOME/.bashrc" ]; then . "$HOME/.bashrc"; fi\n'
BASHRC = "case $- in *i*) ;; *) return;; esac\n"


def tools(c, bashrc):
    """A home whose `.bashrc` puts a folder with a `cargo` of its own on the PATH, and a folder whose task, language
    server and dev server are found there alone."""
    dir = c.home / "tools"
    dir.mkdir()
    for name, does in {"cargo": 'echo "cargo for $1" >> "$2"', "a-language-server": "exec cat",
                       # Its number, and then the server itself: what is stopped later is that process and no other.
                       "a-dev-server": f"echo $$ > {c.home}/server\nexec {shutil.which('python3')} -m http.server --bind "
                                       "127.0.0.1 $1"}.items():
        (dir / name).write_text(f"#!/bin/sh\n{does}\n")
        (dir / name).chmod(0o755)
    (c.home / ".profile").write_text(PROFILE)
    (c.home / ".bashrc").write_text(BASHRC + bashrc)
    file = c.home / "config/settings.json"
    server = {"theirs": {"command": ["a-language-server"], "languages": ["plaintext"]}}
    file.write_text(json.dumps(json.loads(file.read_text()) | {"languageServers": server}))
    (c.folder / ".vscode").mkdir()
    task = {"label": "build", "type": "process", "command": "cargo", "args": ["the-task", "found"]}
    (c.folder / ".vscode/tasks.json").write_text(json.dumps({"version": "2.0.0", "tasks": [task]}))


def found(c):
    f = c.folder / "found"
    return f.read_text().splitlines() if f.exists() else []


def told(l, words):
    """The window is told `words`."""
    end = time.monotonic() + 30
    while words not in l.until("notice")["text"]:
        check(time.monotonic() < end, f"never told: {words}")


def variables(c):
    """The agent, a task and a language server find what only the person's `.bashrc` puts on the PATH."""
    # It prints, as people's do, to both; and what it leaves running holds its output open.
    tools(c, 'echo Welcome; echo oh >&2; sleep 300 &\necho $! > "$HOME/left"\nexport PATH="$HOME/tools:$PATH" '
             "SEEN='a b'\n")
    at = time.monotonic()
    l = c.link(shell="/bin/bash")
    c.facts.append(f"the hello came after {time.monotonic() - at:.1f} s")
    l.say({"type": "hello"})
    session = l.until("state")["session"]
    l.say({"type": "send", "text": "run: cargo the-agent found; echo \"$SEEN\" >> found", "key": "w-1"})
    l.until("turn_end")
    check(found(c) == ["cargo for the-agent", "a b"], f"the agent did not find it: {found(c)}")
    l.say({"type": "task_run", "label": "build"})
    waited(lambda: "cargo for the-task" in found(c), "the task finds it")
    l.say({"type": "lsp_start", "server": "theirs", "client": "w"})
    state = l.until("lsp_state")
    check(state["state"] == "running", f"the language server was not found: {state}")
    drivers = c.drivers()
    check(len(drivers) == 1, f"one process runs the session: {drivers}")
    # A window that comes back to it has the shell asked nothing, and the same session.
    (c.home / ".bashrc").write_text(BASHRC + 'touch "$HOME/asked"; sleep 300\n')
    key = l.session["key"]
    c.relay.cut()
    c.held()
    at = time.monotonic()
    l = c.link({"key": key}, session, shell="/bin/bash")
    c.facts.append(f"taken up again after {time.monotonic() - at:.1f} s")
    check((l.session or {}).get("attached") is True, f"the session was not taken up as it is: {l.session}")
    check(not (c.home / "asked").exists(), "the login shell was asked for a session that goes on")
    left = int((c.home / "left").read_text())
    check(stat_of(left)[0] not in ("Z", "gone"), "what the person's file left running was ended")
    os.kill(left, signal.SIGKILL)
    c.quits(l)


def slow_shell(c):
    """A login shell that hangs costs 5 seconds, and the window says so."""
    tools(c, 'export PATH="$HOME/tools:$PATH"; sleep 300\n')
    at = time.monotonic()
    l = c.link(shell="/bin/bash")
    took = time.monotonic() - at
    c.facts.append(f"the hello came after {took:.1f} s")
    check(5 <= took < 15, f"it took {took:.1f} s")
    l.say({"type": "hello"})
    told(l, "/bin/bash took longer than 5 seconds to start on this host")
    l.say({"type": "send", "text": "run: cargo the-agent found || echo none > found", "key": "w-1"})
    l.until("turn_end")
    check(found(c) == ["none"], f"it has the short PATH: {found(c)}")
    c.quits(l)


def ports(c):
    """A server the agent starts is said to the window and offered, one refused is not, and one from elsewhere is unsaid."""
    tools(c, 'export PATH="$HOME/tools:$PATH"\n')
    free = socket.create_server(("127.0.0.1", 0))
    # Below those the system picks, as a person's are.
    port = next(p for p in range(20000 + os.getpid() % 5000, 30000) if can_listen(p))
    l = c.link(shell="/bin/bash")
    l.say({"type": "hello"})
    l.until("state")
    def about(done, what):
        while True:
            items = {i["port"]: i for i in l.until("ports")["items"]}
            check(free.getsockname()[1] not in items, "a program that is not the session's is said")
            if done(items.get(port)):
                return
    # On Linux it is found when it has left the command that started it; elsewhere only while that one runs.
    leaves, lasts = ("setsid ", 5) if PROC.is_dir() else ("", 20)
    l.say({"type": "send", "text": f"run: {leaves}a-dev-server {port} >/dev/null 2>&1 & sleep {lasts}", "key": "w-1"})
    about(lambda i: i and i["offer"], "offered")
    l.say({"type": "ports_never", "port": port})
    about(lambda i: i and not i["offer"], "refused")
    os.kill(int((c.home / "server").read_text()), signal.SIGKILL)
    about(lambda i: i is None, "gone")
    c.quits(l)
    free.close()


def can_listen(port):
    try:
        socket.create_server(("127.0.0.1", port)).close()
        return True
    except OSError:
        return False


def sshd_sessions(c, drivers):
    """sshd's own processes above the drivers, but for the one that listens."""
    found = set()
    for p in drivers:
        while (p := stat_of(p)[1]) > 1 and p != c.host.sshd.pid:
            if pathlib.Path(f"/proc/{p}/comm").read_text().startswith("sshd"):
                found.add(p)
    return found


CASES = {"cut": cut, "silence": silence, "term": term, "quit": quits, "variables": variables, "slow_shell": slow_shell,
         "ports": ports}


def main():
    names = os.environ.get("CASES", " ".join(CASES)).split()
    dir = pathlib.Path(tempfile.mkdtemp(prefix="ssh-drop-")).resolve()
    host, results = None, {}
    print(f"ssh_drop: Code Arena {VERSION}, {subprocess.run(['ssh', '-V'], capture_output=True, text=True).stderr.strip()}")
    if shutil.which("loginctl"):
        said = subprocess.run(["loginctl", "show-session", "--property=KillUserProcesses"], capture_output=True, text=True)
        said = said.stdout.strip() or "not known (the login service did not say)"
        print(f"ssh_drop: the login service here: {said}. Where it is yes, a session ends with its login all the same; the "
              "sshd of this check makes no login, so that is not checked.")

    def run(name):
        case = None
        try:
            case = Case(name, host)
            CASES[name](case)
            results[name] = None
        except Exception as e:
            results[name] = f"{e}" if isinstance(e, Failed) else f"{type(e).__name__}: {e}"
        finally:
            for fact in case.facts if case else ():
                print(f"ssh_drop: {name}: {fact}")
            if case:
                case.close()

    try:
        host = Host(dir)
        threads = [threading.Thread(target=run, args=(name,)) for name in names]
        for t in threads:
            t.start()
        for t in threads:
            t.join()
    finally:
        if host:
            host.sshd.terminate()
            host.sshd.wait()
        if os.environ.get("KEEP"):
            print(f"ssh_drop: the logs are in {dir}")
        else:
            shutil.rmtree(dir, ignore_errors=True)
    for name in names:
        print(f"{'FAIL' if results[name] else 'ok  '} {name}: {CASES[name].__doc__}{' ' + results[name] if results[name] else ''}")
    sys.exit(any(results.values()))


main()
