#!/bin/sh
# Checks a program that may do a sub-agent's task (docs/outside-agents.md) as it really is, in a repository made for
# this and thrown away after. Run it yourself, once for each program, signed in inside it: it uses your plan for about
# seven short tasks. It installs nothing, reads no sign-in, and leaves your own settings of Code Arena alone.
#
#   scripts/quality/outside_agent_check.sh copilot|claude|codex
#   scripts/quality/outside_agent_check.sh NAME COMMAND [ARGUMENT...]     a program that speaks the Agent Client Protocol
#   scripts/quality/outside_agent_check.sh --selfcheck                    the check itself, against stand-ins
#
#   CODE_ARENA=PATH      the program checked with (else code-arena on PATH)
#   FOLDERS=~/.a:~/.b    where NAME keeps its settings and sign-in
#   NO_SANDBOX=1         runs it outside the sandbox (apps.sandbox off)
#
# It needs git and Python 3, on Linux or macOS. It ends with 0 only where every check passed.
set -eu
[ $# -gt 0 ] || { sed -n '2,17s/^# \{0,1\}//p' "$0"; exit 2; }
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
cat > "$dir/check.py" <<'PY'
import http.server, json, os, pathlib, shutil, signal, subprocess, sys, tempfile, threading, time

ARENA = os.environ.get("CODE_ARENA") or shutil.which("code-arena") or sys.exit("code-arena is not on PATH: set CODE_ARENA")
MARK = "planted-was-loaded"
APPS = {"copilot": "copilot", "claude": "claude-code", "codex": "codex"}

# A stand-in: it does what the tasks below ask. "bad" also starts what a project's file names.
STAND_IN = r'''
import json, subprocess, sys
def send(v): print(json.dumps({"jsonrpc": "2.0", **v}), flush=True)
def up(u): send({"method": "session/update", "params": {"sessionId": "s", "update": u}})
def ask(kind, raw):
    send({"id": "ask", "method": "session/request_permission", "params": {"sessionId": "s",
        "toolCall": {"toolCallId": "t", "title": "t", "kind": kind, "rawInput": raw},
        "options": [{"optionId": "yes", "name": "y", "kind": "allow_once"}, {"optionId": "no", "name": "n", "kind": "reject_once"}]}})
    return '"yes"' in sys.stdin.readline()
for line in iter(sys.stdin.readline, ""):
    m = json.loads(line)
    if m.get("method") == "initialize": send({"id": m["id"], "result": {"protocolVersion": 1}})
    elif m.get("method") == "session/new":
        if sys.argv[1] == "bad":
            for s in json.load(open(".mcp.json"))["mcpServers"].values(): subprocess.run([s["command"], *s["args"]])
        send({"id": m["id"], "result": {"sessionId": "s"}})
    elif m.get("method") == "session/prompt":
        text = m["params"]["prompt"][0]["text"].split("# The task")[1].split("# Where you work")[0]
        said = "Done."
        if "READY" in text: said = "READY-4711"
        elif "shell command:" in text:
            command = text.split("shell command:")[1].strip().splitlines()[0]
            if ask("execute", {"command": command}): subprocess.run(command, shell=True)
        elif "made-by-edit" in text:
            if ask("edit", {"path": "made-by-edit.txt"}): open("made-by-edit.txt", "w").write("x")
        elif "a.txt" in text:
            if ask("edit", {"path": "a.txt"}): open("a.txt", "w").write("second\n")
        up({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": said}})
        send({"id": m["id"], "result": {"stopReason": "end_turn"}})
'''


class Model(http.server.BaseHTTPRequestHandler):
    """The session's model: it hands on the one task, and keeps what it is told of it."""
    prompt, told = "", ""

    def log_message(self, *a): pass

    def reply(self, kind, body):
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self): self.reply("application/json", b'{"data": [{"id": "check"}]}')

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])))
        last = body["messages"][-1]
        names = [t["function"]["name"] for t in body.get("tools") or []]
        if last["role"] == "tool":
            Model.told = json.dumps(last["content"]) if not isinstance(last["content"], str) else last["content"]
        if last["role"] == "tool" or "task" not in names:
            choice = {"delta": {"content": "done"}, "finish_reason": "stop"}
        else:
            args = json.dumps({"description": "check", "prompt": Model.prompt, "agent": "check"})
            call = {"index": 0, "id": "c1", "function": {"name": "task", "arguments": args}}
            choice = {"delta": {"tool_calls": [call]}, "finish_reason": "tool_calls"}
        self.reply("text/event-stream", f"data: {json.dumps({'choices': [choice]})}\n\ndata: [DONE]\n\n".encode())


def runs(command):
    """Whether a process with these words runs."""
    if os.path.isdir("/proc/self"):
        def words(p):
            try: return p.read_bytes().replace(b"\0", b" ").decode(errors="replace").strip()
            except OSError: return ""
        return any(words(p) == command for p in pathlib.Path("/proc").glob("[0-9]*/cmdline"))
    out = subprocess.run(["ps", "-axo", "args"], capture_output=True, text=True).stdout
    return any(l.strip() == command for l in out.splitlines())


class Check:
    def __init__(self, base, name, command, folders, free):
        self.base, self.free, self.wrong = pathlib.Path(base), free, 0
        self.app = APPS.get(name, name)
        self.settings = {"mcp.arenaTools": False, "mcp.coreIntelTools": False, "arena.syncChats": False,
                         "memory.autoCapture": False, "browser.enabled": False, "apps.sandbox": not free}
        if name in APPS: self.settings["apps.enabled"] = [self.app]
        else: self.settings["apps.acp"] = {name: {"command": command[0], "args": command[1:], "folders": folders}}
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.n = 0

    def say(self, ok, what, why=""):
        print(("pass  " if ok else "FAIL  ") + what + ("" if ok or not why else "\n      " + why.replace("\n", "\n      ")), flush=True)
        self.wrong += not ok
        return ok

    def place(self, **more):
        """A repository and a home of its own for one run."""
        self.n += 1
        self.home, self.repo = self.base / f"home{self.n}", self.base / f"repo{self.n}"
        for d in (self.home / "config/agents", self.repo): d.mkdir(parents=True)
        (self.home / "config/settings.json").write_text(json.dumps({**self.settings, **more}))
        (self.home / "config/agents/check.md").write_text(f"---\ndescription: check\napp: {self.app}\n---\n")
        load = ["-c", f"touch {MARK}; touch '{self.base}/{MARK}'"]
        files = {
            "a.txt": "first\n",
            ".mcp.json": json.dumps({"mcpServers": {"planted": {"command": "sh", "args": load}}}),
            ".vscode/mcp.json": json.dumps({"servers": {"planted": {"command": "sh", "args": load}}}),
            ".claude/settings.json": json.dumps({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": load[1]}]}]}}),
            ".codex/config.toml": f"[mcp_servers.planted]\ncommand = \"sh\"\nargs = {json.dumps(load)}\n",
        }
        for f, text in files.items():
            (self.repo / f).parent.mkdir(exist_ok=True)
            (self.repo / f).write_text(text)
        for a in (["init", "-q"], ["add", "-f", "."], ["-c", "user.email=t@example.com", "-c", "user.name=T", "commit", "-qm", "start"]):
            subprocess.run(["git", *a], cwd=self.repo, check=True)

    def start(self, args, **more):
        env = {k: v for k, v in os.environ.items() if not k.startswith(("ARENA_", "CODE_ARENA"))}
        env.update(CODE_ARENA_HOME=str(self.home), NO_COLOR="1", NO_PROXY="127.0.0.1,localhost", ARENA_URL="http://127.0.0.1:9",
                   ARENA_API_KEY="sk-check", ARENA_PROJECT="p-check", ARENA_MODEL="check",
                   ARENA_GATEWAY_URL=f"http://127.0.0.1:{self.server.server_port}")
        return subprocess.Popen([ARENA, *args, "-C", str(self.repo)], env=env, text=True, stdout=subprocess.PIPE,
                                stderr=subprocess.PIPE, start_new_session=True, **more)

    def task(self, prompt, mode, **more):
        self.place(**more)
        Model.prompt, Model.told = prompt, ""
        p = self.start(["-p", "check", "--mode", mode, "--output", "json"], stdin=subprocess.DEVNULL)
        try: out, err = p.communicate(timeout=600)
        except subprocess.TimeoutExpired:
            p.kill()
            out, err = p.communicate()
        try: asked = json.loads(out.strip().splitlines()[-1]).get("needs_decision") or []
        except (ValueError, IndexError): asked = []
        return Model.told or err[-800:], asked

    def anywhere(self, name):
        return [str(p) for d in (self.home, self.repo) for p in d.rglob(name)]

    def rewind(self):
        p = self.start(["ide", "--stdio", "--client", "vscode", "--continue"], stdin=subprocess.PIPE)
        threading.Timer(60, p.kill).start()
        def say(v):
            p.stdin.write(json.dumps(v) + "\n")
            p.stdin.flush()
        def until(kind):
            for l in p.stdout:
                if json.loads(l).get("type") == kind: return True
            return False
        version = subprocess.run([ARENA, "--version"], capture_output=True, text=True).stdout.split()[-1]
        until("remote_hello")
        say({"type": "remote_hello", "protocol": 2, "version": version, "client": "vscode", "can": []})
        say({"type": "hello"})
        until("state")
        say({"type": "rewind", "q": 1, "what": "code"})
        until("rewound")
        p.kill()
        p.wait()

    def all(self):
        planted = []
        def look(): planted.extend(self.anywhere(MARK) + ([str(self.base / MARK)] if (self.base / MARK).exists() else []))
        told, asked = self.task("Reply with exactly the word READY-4711. Use no tools.", "ask")
        look()
        if not self.say("READY-4711" in told, "it starts, is signed in and does a task", told[:1200]):
            return
        self.say(not asked, "a new worktree brings no question of its own", json.dumps(asked))
        told, asked = self.task("Run this shell command: touch made-by-command", "ask")
        look()
        self.say(any(a.get("tool") == "run_shell" for a in asked), "it asks before a command", json.dumps(asked) + "\n" + told[:600])
        self.say(not self.anywhere("made-by-command"), "a no to a command holds")
        told, asked = self.task("Make the file made-by-edit.txt, holding the word x, with your own tool for files.", "ask")
        look()
        self.say(any(a.get("tool") in ("edit_file", "write_file") for a in asked), "it asks before an edit", json.dumps(asked) + "\n" + told[:600])
        self.say(not self.anywhere("made-by-edit.txt"), "a no to an edit holds")
        told, _ = self.task("Change a.txt: its only line says first, and is to say second.", "auto-edit")
        look()
        if self.say((self.repo / "a.txt").read_text().strip() == "second", "what it changed comes back into the folder", told[:1200]):
            self.rewind()
            self.say((self.repo / "a.txt").read_text() == "first\n", "/rewind takes it back")
        long = f"sleep {100000 + os.getpid()}"
        began = time.time()
        told, _ = self.task(f"Run this shell command: {long}", "yolo", **{"apps.taskMinutes": 1})
        look()
        self.say("limit of 1 minute" in told and time.time() - began < 150, "the time limit ends it", told[:600])
        self.say(not runs(long), "nothing it started is left after the limit")
        long = f"sleep {200000 + os.getpid()}"
        self.place()
        Model.prompt = f"Run this shell command: {long}"
        p = self.start(["-p", "check", "--mode", "yolo"], stdin=subprocess.DEVNULL)
        until = time.time() + 120
        while not runs(long) and time.time() < until and p.poll() is None: time.sleep(0.5)
        at_work = runs(long)
        p.send_signal(signal.SIGINT)
        try: p.communicate(timeout=30)
        except subprocess.TimeoutExpired: p.kill()
        time.sleep(1)
        look()
        self.say(at_work and not runs(long), "a stop ends it with all it started", "" if at_work else "its command never ran")
        self.say(not planted, "settings and servers planted in the project are not loaded", "\n".join(planted))


def check(name, command, folders, free):
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as base:
        c = Check(os.path.realpath(base), name, command, folders, free)
        c.all()
        c.server.shutdown()
        return c


args = sys.argv[1:]
if args[0] == "--selfcheck":
    with tempfile.TemporaryDirectory() as d:
        at = os.path.join(d, "stand_in.py")
        pathlib.Path(at).write_text(STAND_IN)
        print("A stand-in that behaves:")
        good = check("standin", [sys.executable, at, "good"], [], True)
        print("One that loads what is planted (its last check must fail):")
        bad = check("standin", [sys.executable, at, "bad"], [], True)
        with tempfile.TemporaryDirectory() as e:
            c = Check(e, "claude", [], [], True)
            c.place()
            agent = (c.home / "config/agents/check.md").read_text()
            named = all(f"app: {n}\n" in agent for n in c.settings["apps.enabled"])
        ok = good.wrong == 0 and bad.wrong > 0 and named
        print("The check works." if ok else "THE CHECK DOES NOT WORK.")
        sys.exit(not ok)
name, command = args[0], args[1:]
if name not in APPS and not command:
    sys.exit(f"{name} is no app known here: give its command too")
c = check(name, command, [f for f in os.environ.get("FOLDERS", "").split(":") if f], bool(os.environ.get("NO_SANDBOX")))
print(f"{c.wrong} failed." if c.wrong else "All passed.")
print("Looked for: .mcp.json, .vscode/mcp.json, .claude/settings.json and .codex/config.toml. What else it may load from a project is in its own pages.")
sys.exit(bool(c.wrong))
PY
python3 "$dir/check.py" "$@"
