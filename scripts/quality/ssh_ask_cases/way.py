"""A host with no way out of its own and no forwarding asks the models through the window's computer, over the one line of
its ssh; a port of it opens here and a large file comes over the same. Against the real program (HOST_PROGRAM); the models
and Arena are stand-ins on this computer."""

import hashlib
import http.server
import json
import os
import pathlib
import signal
import socket
import threading
import time

WORK = "/config/work"
KEY = "sk-made-up-for-this-1"
# What the window's one ssh runs on the host: a shell that is told the rest, the session among it, over the line.
SHELL = "echo ca_sh"
LARGE = 200


class Asked(http.server.BaseHTTPRequestHandler):
    """Arena, its gateway and the model behind it: `run: COMMAND` in a message has it run that; `slowly` has the answer come
    in two halves, the second once the case says so."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def whole(self, status, kind, body):
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def piece(self, event):
        text = f"data: {event if isinstance(event, str) else json.dumps(event)}\n\n".encode()
        self.wfile.write(f"{len(text):x}\r\n".encode() + text + b"\r\n")
        self.wfile.flush()

    def do_GET(self):
        self.server.asked.append((self.path, dict(self.headers), ""))
        if self.path == "/gw/v1/models":
            self.whole(200, "application/json", b'{"data": [{"id": "stand-in"}]}')
        else:
            self.whole(404, "application/json", b'{"error": "not here"}')

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        self.server.asked.append((self.path, dict(self.headers), body))
        if self.path != "/gw/v1/chat/completions":
            return self.whole(404, "application/json", b'{"error": "not here"}')
        messages = json.loads(body)["messages"]
        last = json.dumps(messages[-1])
        self.send_response(200)
        self.send_header("content-type", "text/event-stream")
        self.send_header("transfer-encoding", "chunked")
        self.end_headers()
        try:
            if "run: " in last:
                command = last.split("run: ")[1].split("|")[0]
                call = {"index": 0, "id": f"c{len(messages)}",
                        "function": {"name": "run_shell", "arguments": json.dumps({"command": command})}}
                self.piece({"choices": [{"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}]})
            else:
                if "slowly" in last:
                    self.piece({"choices": [{"delta": {"content": "First half, "}}]})
                    self.server.go.wait(60)
                self.piece({"choices": [{"delta": {"content": "and all of it."}, "finish_reason": "stop"}]})
            self.piece("[DONE]")
            self.wfile.write(b"0\r\n\r\n")
        except OSError:
            self.server.broken += 1
            self.close_connection = True


def ready(host):
    """The program on a host without a network, and an Arena that only this computer is signed in to."""
    host.program_there()
    check("allowtcpforwarding no" in host.root(f"sshd -T -C user={host.user} 2>/dev/null || $(command -v sshd.pam) -T").lower(),
          "the host's sshd forwards no port")
    done = run(os.environ.get("ENGINE", "docker"), "exec", "--privileged", host.id, "ip", "route", "del", "default")
    check(done.returncode == 0, f"its way out could not be taken: {done.stderr[-300:]}")
    check("default" not in host.root("ip route"), "the host has no way out")
    settings = {"tools.sandbox": "off", "update.check": False}
    host.put("/config/.config/code-arena/settings.json", json.dumps(settings))
    host.put("/config/.local/share/code-arena/trust.json", json.dumps({"folders": {WORK: True}}))
    host.root(f"mkdir -p {WORK} && chown -R sara /config")
    arena = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Asked)
    arena.daemon_threads = True
    arena.asked, arena.go, arena.broken = [], threading.Event(), 0
    threading.Thread(target=arena.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{arena.server_port}"
    config = host.dir / "arena" / "config"
    config.mkdir(parents=True, exist_ok=True)
    (config / "credentials.json").write_text(json.dumps({"url": at, "apiKey": KEY, "gateway": f"{at}/gw"}))
    (config / "credentials.json").chmod(0o600)
    (config / "settings.json").write_text(json.dumps({"arena.project": "p-made-up", "update.check": False}))
    # What would open a file with a program of the person's writes down which.
    bin = host.dir / "bin"
    bin.mkdir()
    (bin / "xdg-open").write_text(f"#!/bin/sh\necho \"$1\" >> '{host.dir}/opened'\n")
    (bin / "xdg-open").chmod(0o755)
    return arena


def window(host, **more):
    before = os.environ["PATH"]
    os.environ["PATH"] = f"{host.dir}/bin:{before}"
    try:
        w = Window(host.trusted(), folder=WORK, **more)
    finally:
        os.environ["PATH"] = before
    w.link("up", 90)
    # The window's own first word.
    w.say({"type": "hello"})
    w.until(lambda m: m["type"] == "state", "the session is there")
    w.say({"type": "remote_model"})
    said = w.until(lambda m: m["type"] == "remote_model", "how its models are asked")
    check((said["uses"], said["own_login"]) == ("here", False), f"through this computer: {said}")
    return w


def turns(arena):
    return [a for a in arena.asked if a[0] == "/gw/v1/chat/completions"]


def says_no_key(host, w):
    for word in (KEY, "Bearer"):
        check(word not in json.dumps(w.messages), "the window's messages have a key in them")
    # In no file, no command line and no environment of the host's.
    # (Files alone: a pipe under /run would be waited for. The words that look do not say what they look for.)
    it = KEY.replace("-", "[-]")
    look = (f"find /config /tmp /var /run /home /root -type f -exec grep -l '{it}' {{}} + 2>/dev/null; "
            f"cat /proc/[0-9]*/cmdline /proc/[0-9]*/environ 2>/dev/null | tr '\\0' '\\n' | grep '{it}'; true")
    found = lambda: host.root(look).strip()
    check(not found(), f"the key is on the host: {found()}")
    host.put("/tmp/one", KEY)
    check(found() == "/tmp/one", "one that is there is found")
    check(KEY not in (host.dir / "window.log").read_text() and KEY not in "\n".join(host.runs()), "it is in a log")


@case
def a_host_with_no_network_answers_and_runs_tools_through_the_window(host):
    arena = ready(host)
    w = window(host)
    w.say({"type": "send", "text": "answer slowly", "key": "m-1"})
    # The first half is seen while the second has not been said.
    w.until(lambda m: "First half, " in json.dumps(m), "the answer streams")
    check(not any("and all of it." in json.dumps(m) for m in w.messages), "it came at once")
    arena.go.set()
    w.until(lambda m: m["type"] == "turn_end", "the turn ends")
    w.say({"type": "mode", "mode": "yolo"})
    w.say({"type": "send", "text": f"run: echo made > {WORK}/made|", "key": "m-2"})
    waited(lambda: host.root(f"cat {WORK}/made 2>/dev/null; true").strip() == "made", "a tool runs on the host")
    w.until(lambda m: m["type"] == "turn_end", "the turn ends")
    asked = turns(arena)
    check(len(asked) == 3 and all(a[1].get("authorization") == f"Bearer {KEY}" for a in asked), f"{len(asked)} turns")
    says_no_key(host, w)
    # Every request came over the one ssh there is, which carries the session too.
    check(len(host.runs()) == 1 and SHELL in host.runs()[0] and " -L " not in host.runs()[0], f"{host.runs()}")
    w.close()


@case
def a_port_opens_and_a_large_file_comes_over_the_same_line(host):
    ready(host)
    w = window(host)
    ssh = len(host.runs())
    # What comes in goes out again.
    host.root("mkfifo /tmp/again; setsid sh -c 'exec nc -lk 127.0.0.1 9200 <>/tmp/again >&0' >/dev/null 2>&1 &")
    waited(lambda: ":23F0" in host.root("cat /proc/net/tcp"), "the host's program listens")
    w.say({"type": "remote_forward", "port": 9200})
    local = w.until(lambda m: m["type"] == "remote_forward", "the port opens")
    check(isinstance(local.get("local"), int), f"{local}")
    with socket.create_connection(("127.0.0.1", local["local"]), 20) as s:
        s.sendall(b"over the line")
        check(s.recv(100) == b"over the line", "it is the host's")
    host.root(f"head -c {LARGE * 1024 * 1024} /dev/urandom > {WORK}/large.bin && chown sara {WORK}/large.bin")
    began = time.monotonic()
    w.say({"type": "media_open", "path": f"{WORK}/large.bin"})
    # The session answers while it comes.
    slowest, opened = 0.0, None
    while not opened:
        asked = time.monotonic()
        w.say({"type": "folders", "path": WORK, "files": True, "key": "k"})
        while True:
            m = w.until(lambda m: m["type"] in ("folders", "media_open"), "the session answers")
            if m["type"] == "folders":
                break
            opened = m
        slowest = max(slowest, time.monotonic() - asked)
        time.sleep(0.02)
    check(not opened.get("error"), f"{opened}")
    took = time.monotonic() - began
    copy = pathlib.Path((host.dir / "opened").read_text().splitlines()[0])
    want = host.root(f"sha256sum {WORK}/large.bin").split()[0]
    with copy.open("rb") as f:
        check(hashlib.file_digest(f, "sha256").hexdigest() == want, "it is the same file")
    print(f"       {LARGE} MB in {took:.1f} s; the session's slowest answer meanwhile {slowest * 1000:.0f} ms", flush=True)
    check(slowest < 2, f"the session waited {slowest:.1f} s behind the file")
    check(len(host.runs()) == ssh, f"no ssh of their own: {host.runs()[ssh:]}")
    w.say({"type": "remote_forward_stop", "port": 9200})
    w.until(lambda m: m["type"] == "remote_forwards" and m["items"] == [], "it is closed")
    try:
        socket.create_connection(("127.0.0.1", local["local"]), 5).close()
        check(False, "the port is open here still")
    except OSError:
        pass
    w.close()


def ssh_of(w):
    """The window's ssh that carries the session."""
    for p in pathlib.Path("/proc").glob("[0-9]*"):
        try:
            parent = int((p / "stat").read_text().rsplit(")", 1)[1].split()[1])
            words = (p / "cmdline").read_text().split("\0")
        except (OSError, ValueError):
            continue
        if parent == w.process.pid and any(SHELL in x for x in words):
            return int(p.name)
    return None


@case
def a_line_cut_in_the_middle_of_an_answer_is_asked_again_when_it_is_back(host):
    arena = ready(host)
    w = window(host)
    w.say({"type": "send", "text": "answer slowly", "key": "m-1"})
    w.until(lambda m: "First half, " in json.dumps(m), "the answer streams")
    os.kill(waited(lambda: ssh_of(w), "its ssh"), signal.SIGKILL)
    w.link("lost")
    arena.go.set()
    w.link("up", 90)
    began = time.monotonic()

    def thread():
        w.say({"type": "state"})
        return w.until(lambda m: m["type"] == "state", "the state")["messages"]

    whole = waited(lambda: (t := thread()) and "and all of it." in json.dumps(t) and t, "the answer comes whole", 90)
    took = time.monotonic() - began
    print(f"       whole {took:.1f} s after the line was back", flush=True)
    check(took < 4, "a question that waits for the line goes with it, not at the next try")
    questions = [m for m in whole if m["role"] == "user" and "answer slowly" in json.dumps(m)]
    check(len(questions) == 1, f"the question is there {len(questions)} times")
    check(len(turns(arena)) == 2, f"it was asked {len(turns(arena))} times")
    says_no_key(host, w)
    w.close()
