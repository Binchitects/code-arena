# A stand-in for Arena's gateway for UI tests: an OpenAI-compatible /v1/models and a streaming /v1/chat/completions (and /v1/completions for code completion)
# that answer by what the last message asks, so a test can make the agent stream Markdown, edit a file, run a
# command or make a plan without a real model. No key is checked; nothing leaves the machine.
#
#   python3 scripts/ui/fake-model.py 18733
#
# The last user message decides: "delegate" starts two sub-agents (each thinks, reads src/main.rs and reports),
# "edit" edits src/main.rs, "run" runs `ls -la`, "plan" makes a plan, "ask" runs a command that needs an approval
# in ask mode ("quiet ask" the same with no words before the call, and a command that runs 6 s), "guest" runs `uname -a` in the VM test-vm (vm_run: a fake VBoxManage on PATH has it ask the sign-in),
# "which" asks the person two questions with options (ask_person),
# "picture" runs a command that makes a picture in .code-arena/media/,
# "python" runs a full run_code program that lists the folder through `import arena` and sums, "safe python" a safe
# one that sums, writes its scratch folder and is refused the network,
# "kebab test" adds a test to the heck crate's src/kebab.rs and "misspell" breaks its build (scripts/ui/journey.sh),
# "slow edit" writes for 8 seconds, then edits src/main.rs as "edit" does,
# "browse URL" drives the browser there, a call a step (open, snapshot, fill its first textbox, click its first
# button, screenshot),
# "build" runs a command with no time limit (some seconds of output; its end is answered with a line),
# "fail" runs a command that fails (exit code 3), "mixed" is a turn of six steps, some of calls only (a read, a
# search, two commands, the second failing, an edit and a check),
# "persian" answers in right-to-left and mixed text,
# "think" thinks for some seconds before it answers (with its usage), "long code" answers a block of 300 lines,
# "halfway" is a turn whose second and third steps are calls only (a file written, then a 60 s command, there to
# be stopped: a turn stopped in a step of calls only),
# "longturn N" (scripts/ui/perf.sh longturn) is one turn of N steps: each a paragraph and one call (run_shell of
# echo or ls, read_file, a small write_file in turn), the last step its answer; "longturn N calls" the same with a
# paragraph only every tenth step (the others calls only, so they join the line of the step before them),
# "wslow KB S" streams a Markdown answer KB long over some S seconds (a long answer read back while it streams),
# anything else streams a Markdown answer with a code block. A tool's
# result is answered with a short line, so each turn ends. The plan's reminder after a step's results is answered as
# those results are (a scripted turn goes on), and its send-back after an answer with a line.
#
# A long turn's steps are counted in the calls' ids (lt-STEP-N, lc-STEP-N for "calls"), so a compaction of the
# turn's earlier steps does not lose the count. Each request of it is logged as a JSON line in /tmp/longturn.jsonl
# (when it came, when the answer began and ended, the request's bytes and messages); while /tmp/longturn.hold holds a
# step's number, the request for that step waits (its number written to /tmp/longturn.held) until the file says
# another or is gone.
import http.server
import json
import os
import re
import sys
import time

n = [0]

LT_LOG, LT_HOLD, LT_HELD = "/tmp/longturn.jsonl", "/tmp/longturn.hold", "/tmp/longturn.held"

# A step's paragraph, as a model writes one before a call: some 200 to 400 bytes, with no newline at its end.
LT_WORDS = ("Next I check what the last call showed against what the task asks, so that the change stays small and "
            "each file keeps its own shape. The output looked as expected, nothing failed, and the folder still holds "
            "the same files as before. I will look once more before I change anything else in it.")


# "mixed": a turn of steps with words and steps of calls only (whose calls join the line before them), a failing
# command among them: each step's words (empty: none), its tool and its arguments.
MIXED = [
    ("I'll read the cart first.", "read_file", {"path": "src/main.rs"}),
    ("", "grep", {"pattern": "fn", "path": "src"}),
    ("", "run_shell", {"command": "ls src"}),
    ("", "run_shell", {"command": "echo 'test cart::total ... FAILED' >&2; exit 101"}),
    ("The test fails; I'll change the greeting and check again.", "edit_file",
     {"path": "src/main.rs", "old_string": "\"hello\"", "new_string": "\"hello, cart\""}),
    ("", "run_shell", {"command": "echo checked"}),
]


def lt_hold(step):
    """Waits while the hold file names this step; True if it waited."""
    def named():
        try:
            return open(LT_HOLD).read().strip() == str(step)
        except OSError:
            return False
    if not named():
        return False
    open(LT_HELD, "w").write(str(step))
    while named():
        time.sleep(0.01)
    return True


# "halfway": a step with words and a read, then two of calls only: a file written and a command to stop.
HALFWAY = [
    ("I'll read the cart, then note what I find.", "read_file", {"path": "src/main.rs"}),
    ("", "write_file", {"path": "notes/halfway.md", "content": "# Halfway\n\nThe cart was read.\n"}),
    ("", "run_shell", {"command": "sleep 60; echo slept"}),
]


def browse_step(step, url, seen=""):
    """A browsing turn's step: its words and its call (none: the answer). The field and the button are the first
    textbox and button the snapshot (`seen`, the turn's results so far) names."""
    def uid(role):
        m = re.search(r"uid=(e\d+) " + role, seen)
        return m.group(1) if m else "e1"
    steps = [
        ("Opening the page.", ("browser_open", {"url": url})),
        ("Reading it.", ("browser_snapshot", {})),
        ("Filling in the email.", ("browser_fill", {"uid": uid("textbox"), "value": "ada@example.com"})),
        ("Joining.", ("browser_click", {"uid": uid("button")})),
        ("Taking a picture.", ("browser_screenshot", {})),
    ]
    if step > len(steps):
        return "The page thanks ada@example.com for joining.", None
    return steps[step - 1]


def lt_step(step, total, calls=False):
    """A long turn's step: its paragraph, then its call (or, the last step, its answer). With `calls`, only every
    tenth step has a paragraph."""
    if step >= total:
        return f"All {total} steps are done: the folder was listed, src/main.rs read and steps.md written.", None
    words = LT_WORDS[: 200 + (step * 37) % 200]
    words = f"Step {step}. " + words[: words.rfind(" ")] + "."
    if calls and step % 10 != 1:
        words = ""
    kind = step % 3
    if kind == 1:
        cmd = "ls -la" if step % 2 == 0 else f"echo step {step}"
        return words, ("run_shell", {"command": cmd})
    if kind == 2:
        return words, ("read_file", {"path": "src/main.rs"})
    return words, ("write_file", {"path": "steps.md", "content": f"# Steps\n\nThe last step written: {step}.\n"})

# A command that draws a 160 x 120 picture (a blue to orange fade) as a PNG in the project's media folder.
PICTURE = """mkdir -p .code-arena/media && python3 - <<'PY'
import struct, zlib
w, h = 160, 120
rows = b"".join(b"\\0" + bytes(c for x in range(w) for c in (40 + x, 90 + y, 220 - x)) for y in range(h))
chunk = lambda t, d: struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
png = b"\\x89PNG\\r\\n\\x1a\\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b"")
open(".code-arena/media/fade.png", "wb").write(png)
PY
echo made .code-arena/media/fade.png"""

ANSWER = """## What I found

The folder holds **two files** and a `src/` folder. Here is the entry point:

```rust
fn main() {
    println!("hello");
}
```

- `notes.txt` says the answer is 42
- `src/main.rs` prints a greeting

Tell me what to change next."""

# Asked with "shell block" in the message: the same answer, its block a shell's (Run in Terminal on its bar).
SHELL = ANSWER.replace("""```rust
fn main() {
    println!("hello");
}
```""", """```sh
cd src
cargo build --release
cargo test
```""")

# Asked with "table" in the message: a table, a code block named for a file, citations and links.
TABLES = """| File | Lines | Kind |
|:--|--:|:-:|
| src/main.rs | 3 | code |
| notes.txt | 10 | text |
| zeta.md | 2 | notes |

See `src/main.rs:2` and notes.txt, or [the docs](https://example.com).

```rust:src/main.rs
fn main() {
    println!("hello");
}
```"""

# Asked with "checklist" in the message: task lists, struck words, a callout, a quote holding a table and code,
# code under a list's item, reference links and notes.
CHECKLIST = """Before the release[^r], see [the guide][g]:

- [x] ~~Write~~ Wrote the notes
- [ ] Run the checks
  ```sh
  cargo test
  ```
- [ ] Tag it

> [!WARNING] Mind the order
> Tag **after** the checks pass.
>
> | Step | Takes |
> |---|--:|
> | tests | 3 min |
>
> > Nested: keep it short.

[g]: https://example.com/guide
[^r]: Version 1.7, rivals and hooks."""

# Asked with "diagram" in the message: a Mermaid diagram, and one that does not parse.
# Right-to-left and mixed text, by the word "persian".
PERSIAN = """این تابع **ورودی** را می‌خواند و `parse` را صدا می‌زند.

- First, the `parse` call
- سپس خطا

1. یک
2. two

> نکته: it retries

```ts
// توضیح: one
const x = 1
```"""

DIAGRAM = """How it flows:

```mermaid
graph TD
  A[Start] --> B{Is it?}
  B -->|Yes| C[OK]
  B -->|No| D[Find out]
```

And one written wrong:

```mermaid
graph TD
  A -->
```"""


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_GET(self):
        # FAKE_MODELS=8 lists that many models (qwen, qwen-large, then model-3 ...), for the model menu's pictures.
        count = int(os.environ.get("FAKE_MODELS", "2"))
        ids = ["qwen", "qwen-large"] + [f"model-{n}" for n in range(3, count + 1)]
        listed = {"data": [{"id": i} for i in ids[: max(count, 2)]]}
        # /tmp/models.json is the list while it is there (written, or written again, at any time: a model served with
        # another window): {"data": [{"id": "a", "model_name": "a", "model_info": {"max_input_tokens": 256000}}]}.
        if os.path.exists("/tmp/models.json"):
            with open("/tmp/models.json", encoding="utf-8") as f:
                listed = json.load(f)
        out = json.dumps(listed).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.endswith("/v1/completions"):
            # Code completion: a short line to show as grey text.
            out = json.dumps({"choices": [{"text": " + 1"}], "usage": {"prompt_tokens": 9, "completion_tokens": 3}})
            out = out.encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)
            return
        n[0] += 1
        last = body["messages"][-1]
        text = last.get("content") or ""
        if isinstance(text, list):
            text = " ".join(p.get("text", "") for p in text if isinstance(p, dict))
        # The plan's reminder (a note after a step's results, or after the person's message at a turn's start) is no
        # new request: what is answered is the message before it, so a scripted turn goes on with its next step.
        def reminder(m):
            c = m.get("content")
            return m["role"] == "user" and isinstance(c, str) and c.startswith(
                ("(Code Arena: your plan", "(Code Arena: your checklist"))

        k = len(body["messages"]) - 1
        while k > 0 and reminder(body["messages"][k]):
            k -= 1
        if k < len(body["messages"]) - 1:
            last = body["messages"][k]
            text = last.get("content") or ""
            if isinstance(text, list):
                text = " ".join(p.get("text", "") for p in text if isinstance(p, dict))
        if last["role"] == "user" and "bad request" in text:
            # A failed turn: the gateway refuses the request with a 400, which is not tried again (nor another model
            # asked while this one is listed), so the turn ends failed and the chat draws its error row.
            out = json.dumps({"error": {"message": "The gateway could not read this request: the screen scripts' "
                                        "model refuses it on purpose, so that the chat shows how a failed turn "
                                        "reads, whole, however narrow it is."}}).encode()
            self.send_response(400)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(out)))
            self.end_headers()
            self.wfile.write(out)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()

        def ev(delta, finish=None):
            chunk = {"choices": [{"delta": delta, "finish_reason": finish}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
            self.wfile.flush()

        def call(name, args):
            ev({"tool_calls": [{"index": 0, "id": f"c{n[0]}", "function": {"name": name, "arguments": json.dumps(args)}}]}, "tool_calls")

        if any(t["function"]["name"] == "replace_selection" for t in body.get("tools") or []):
            # An edit in place (Ctrl+I): each line of the selection said to be changed, with a line put under the
            # last; "long" puts sixty.
            time.sleep(1.5)
            asked, _, words = text.partition("</selection>")
            chosen = asked.partition("<selection>\n")[2].splitlines()
            more = 60 if "long" in words else 1
            lines = [f"{l} // changed" for l in chosen] + [f"\t// new {i + 1}" for i in range(more)]
            call("replace_selection", {"text": "\n".join(lines) + "\n"})
            self.wfile.write(b"data: [DONE]\n\n")
            return
        system = json.dumps(body["messages"][:1])
        lt = None
        if last["role"] == "user" and text.startswith("longturn"):
            lt = (1, int((text.split() + ["300"])[1]), "lc" if "calls" in text.split()[2:] else "lt")
        elif last["role"] == "tool" and (last.get("tool_call_id") or "")[:3] in ("lt-", "lc-"):
            kind, k, total = last["tool_call_id"].split("-")
            lt = (int(k) + 1, int(total), kind)
        if lt:
            step, total, kind = lt
            came = time.time()
            lt_hold(step)
            began = time.time()
            words, tool = lt_step(step, total, kind == "lc")
            for word in words.split(" ") if words else []:
                ev({"content": word + " "})
                time.sleep(0.004)
            if tool:
                ev({"tool_calls": [{"index": 0, "id": f"{kind}-{step}-{total}", "function": {
                    "name": tool[0], "arguments": json.dumps(tool[1])}}]}, "tool_calls")
            else:
                ev({}, "stop")
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
            with open(LT_LOG, "a") as f:
                f.write(json.dumps({"step": step, "came": came, "began": began, "done": time.time(),
                                    "request_bytes": int(self.headers["Content-Length"]),
                                    "messages": len(body["messages"])}) + "\n")
            return
        if last["role"] == "user" and text.startswith("(Code Arena: summarize"):
            # A compaction's summary (a long turn's earlier steps).
            ev({"content": "The folder was listed, src/main.rs read and steps.md written, step after step; nothing failed."})
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("wstream"):
            # "wstream 100": the answer repeated until it is that many KB, a word to a chunk and no wait (scripts/ui/memory.sh).
            kb = float((text.split() + ["1", "1"])[1])
            words = (ANSWER + "\n\n").split(" ")
            sent = 0
            while sent < kb * 1024:
                for w in words:
                    ev({"content": w + " "})
                    sent += len(w) + 1
                    if sent >= kb * 1024:
                        break
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("wslow"):
            # "wslow 150 90": the same answer, 150 KB of it over some 90 s, so the answer is long and still streaming
            # while it is read back (its 'N earlier blocks · Show' pressed).
            kb, secs = (float(x) for x in (text.split() + ["100", "60"])[1:3])
            words = (ANSWER + "\n\n").split(" ")
            sent, pause = 0, secs / (kb * 1024 / 6) * 20
            while sent < kb * 1024:
                for i, w in enumerate(words):
                    ev({"content": w + " "})
                    sent += len(w) + 1
                    if i % 20 == 0:
                        time.sleep(pause)
                    if sent >= kb * 1024:
                        break
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("wtable"):
            # "wtable 40": one table of four columns until it is that many KB, a word to a chunk and no wait.
            kb = float((text.split() + ["1", "1"])[1])
            sent, k = 0, 0
            rows = "| name | kind | size | note |\n|---|---|---|---|\n"
            while sent < kb * 1024:
                for w in rows.split(" "):
                    ev({"content": w + " "})
                    sent += len(w) + 1
                rows = f"| item_{k} | {'file' if k % 2 else 'dir'} | {k * 17 % 9999} | a note of some words |\n"
                k += 1
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("wdense"):
            # "wdense 40": small code blocks (the heaviest views for their bytes) until it is that many KB, a word to
            # a chunk and no wait (scripts/ui/memory.sh).
            kb = float((text.split() + ["1", "1"])[1])
            sent, k = 0, 0
            while sent < kb * 1024:
                for w in f"```rust\nfn f{k}() {{\n    g({k});\n}}\n```\n\n".split(" "):
                    ev({"content": w + " "})
                    sent += len(w) + 1
                k += 1
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("(Code Arena: before you end"):
            # The plan's send-back after an answer: a line, and the turn ends (no new plan is made).
            ev({"content": "The plan's steps left open are said above."})
            ev({}, "stop")
        elif last["role"] == "user" and text.startswith("browse"):
            # Before the words below, which an address may hold.
            words, tool = browse_step(1, (text.split() + [""])[1])
            ev({"content": words})
            ev({"tool_calls": [{"index": 0, "id": "br-1", "function": {
                "name": tool[0], "arguments": json.dumps(tool[1])}}]}, "tool_calls")
        elif last["role"] == "user" and ("# You review code changes" in system or "# You check a code review" in system):
            # The code reviewer (and its checker): a verdict and two findings, as JSON.
            review = {"verdict": "changes", "summary": "The greeting is fine, but the cart's total can overflow.",
                      "findings": [
                          {"path": "src/lib.rs", "line": 6, "end_line": 8, "severity": "error",
                           "title": "total overflows on a large cart",
                           "why": "Summing u32 values panics in debug builds when the sum passes u32::MAX.",
                           "fix": "Sum into a u64, or use checked_add and report the overflow."},
                          {"path": "src/main.rs", "line": 2, "severity": "info", "title": "The greeting has no subject",
                           "why": "It prints a bare hello.", "fix": "Greet the world.",
                           "replacement": {"old": "    println!(\"hello\");", "new": "    println!(\"hello, world\");"}}]}
            for word in ("Reading the changes. ```json\n" + json.dumps(review) + "\n```").split(" "):
                ev({"content": word + " "})
                time.sleep(0.02)
            ev({}, "stop")
        elif last["role"] == "tool" and "survey" in json.dumps(body["messages"][1:2]).lower():
            # A sub-agent's call came back: it reports, slowly.
            for word in "## Findings\nsrc/main.rs prints a greeting and nothing else.".split(" "):
                ev({"content": word + " "})
                time.sleep(0.2)
            ev({}, "stop")
        elif last["role"] == "tool" and (last.get("tool_call_id") or "")[:3] in ("mx-", "hw-"):
            # "mixed", "halfway": the next of its steps, each call's id its step's number.
            kind, k = last["tool_call_id"].split("-")
            script = MIXED if kind == "mx" else HALFWAY
            step = int(k) + 1
            if step < len(script):
                words, name, args = script[step]
                if words:
                    ev({"content": words})
                ev({"tool_calls": [{"index": 0, "id": f"{kind}-{step}", "function": {"name": name, "arguments": json.dumps(args)}}]}, "tool_calls")
            else:
                ev({"content": "The cart's total is fixed; one check failed, and it is said above." if kind == "mx" else "Noted."})
                ev({}, "stop")
        elif last["role"] == "tool" and (last.get("tool_call_id") or "").startswith("br-"):
            step = int(last["tool_call_id"].split("-")[1]) + 1
            asked = [m.get("content") or "" for m in body["messages"] if m["role"] == "user"]
            url = next((w for t in reversed(asked) if isinstance(t, str) for w in t.split() if "://" in w), "")
            seen = " ".join(m.get("content") or "" for m in body["messages"] if m["role"] == "tool" and isinstance(m.get("content"), str))
            words, tool = browse_step(step, url, seen)
            ev({"content": words})
            time.sleep(0.6)
            if tool:
                ev({"tool_calls": [{"index": 0, "id": f"br-{step}", "function": {
                    "name": tool[0], "arguments": json.dumps(tool[1])}}]}, "tool_calls")
            else:
                ev({}, "stop")
        elif last["role"] == "tool" or text.startswith("(Code Arena: the person changed the mode"):
            ev({"content": "Done."})
            ev({}, "stop")
        elif "(Code Arena: job" in text:
            ev({"content": "The build passed."})
            ev({}, "stop")
        elif "slow edit" in text:
            # Some seconds of words before the edit, so the mode can be changed while the model writes.
            for i in range(1, 9):
                ev({"content": f"Reading the code, part {i}. "})
                time.sleep(1)
            call("edit_file", {"path": "src/main.rs", "old_string": "\"hello\"", "new_string": "\"hello, world\""})
        elif "halfway" in text:
            words, name, args = HALFWAY[0]
            ev({"content": words})
            ev({"tool_calls": [{"index": 0, "id": "hw-0", "function": {"name": name, "arguments": json.dumps(args)}}]}, "tool_calls")
        elif "mixed" in text:
            words, name, args = MIXED[0]
            ev({"content": words})
            ev({"tool_calls": [{"index": 0, "id": "mx-0", "function": {"name": name, "arguments": json.dumps(args)}}]}, "tool_calls")
        elif "fail" in text:
            ev({"content": "Running the check."})
            call("run_shell", {"command": "echo checking; echo 'error: the total is off by one' >&2; exit 3"})
        elif "mcp tool" in text:
            # The fake MCP server's slow tool (scripts/ui/fake-mcp.py), as mcpServers.fake.
            call("mcp__fake__slow", {"steps": 5})
        elif "slowly" in text:
            # Lines that come over a while, as a long run's: its output grows while it is watched.
            for i in range(1, 41):
                ev({"content": f"Step {i} of 40 done.\n"})
                time.sleep(0.5)
            ev({}, "stop")
        elif "kebab test" in text:
            # The coding journey's change (scripts/ui/journey.sh, on the heck crate): one more kebab case test.
            ev({"content": "Adding the test."})
            last_test = '    t!(test13: "祝你一天过得愉快" => "祝你一天过得愉快");'
            call("edit_file", {"path": "src/kebab.rs", "old_string": last_test,
                               "new_string": last_test + '\n    t!(test14: "PascalCase" => "pascal-case");'})
        elif "misspell" in text:
            # The journey's broken change: a method name the compiler does not know, for the Problems view.
            ev({"content": "Changing the call."})
            call("edit_file", {"path": "src/kebab.rs", "old_string": "AsKebabCase(self).to_string()",
                               "new_string": "AsKebabCase(self).to_strin()"})
        elif "safe python" in text:
            # A safe run (the default): it computes and writes its scratch folder, and reaches no network.
            ev({"content": "I'll count it in Python, safely."})
            code = ("import os, socket\nprint(sum(range(10)))\ntry:\n    socket.create_connection(('127.0.0.1', 18733), 2)\n"
                    "    print('network: reached')\nexcept OSError:\n    print('network: refused')\n"
                    "open('out.txt', 'w').write('kept')\nprint('wrote', os.path.join(os.getcwd(), 'out.txt'))")
            call("run_code", {"code": code})
        elif "python" in text:
            # A full run: it calls the session's tools through `import arena`.
            ev({"content": "I'll count it in Python."})
            code = "import arena\nfiles = arena.local.list_dir(path='.')\nprint(str(files)[:120])\nsum(range(10))"
            call("run_code", {"code": code, "safe": False})
        elif "long code" in text:
            # A code block of 300 numbered lines, every tenth one long enough to wrap.
            rows = [f"let line_{n} = {n};" + (" // a line long enough to wrap" * 6 if n % 10 == 0 else "") for n in range(1, 301)]
            ev({"content": "A long block:\n\n```rust\n" + "\n".join(rows) + "\n```\n\nThat is all of it."})
            ev({}, "stop")
        elif "burst" in text:
            # A long answer streamed as fast as the socket takes it: thousands of words before the window can draw.
            for word in ((ANSWER + "\n\n") * 40).split(" "):
                ev({"content": word + " "})
            ev({}, "stop")
        elif "dev server" in text:
            # A link to the machine's own dev server (on an SSH host, the window opens it through a forward).
            ev({"content": "The dev server is up at [http://localhost:8765/](http://localhost:8765/)."})
            ev({}, "stop")
        elif "build" in text:
            ev({"content": "Building; it takes a while."})
            steps = "for i in 1 2 3 4 5 6 7 8; do echo compiling part $i; sleep 1; done; echo built"
            call("run_shell", {"command": steps, "no_time_limit": True})
        elif "serve" in text:
            # A job that never ends by itself, as a dev server: it runs until it is stopped.
            ev({"content": "Serving in the background."})
            call("run_shell", {"command": "sleep 1000", "background": True})
        elif "Survey" in text:
            # A sub-agent: it thinks a while, then reads.
            for word in ("Looking at the file first. " * 6).split(" ")[:-1]:
                ev({"reasoning_content": word + " "})
                time.sleep(0.15)
            call("read_file", {"path": "src/main.rs"})
        elif "delegate" in text:
            ev({"content": "Two sub-agents will look."})
            asks = [("Review the greeting", "Survey src/main.rs and report what it prints."),
                    ("Check the tests", "Survey the tests and report what they cover.")]
            ev({"tool_calls": [{"index": i, "id": f"c{n[0]}{i}", "function": {"name": "task", "arguments": json.dumps(
                {"description": d, "prompt": p})}} for i, (d, p) in enumerate(asks)]}, "tool_calls")
        elif "think" in text:
            # Asked without thinking (Skip thinking asks again so): the answer at once.
            thinks = (body.get("thinking_budget_tokens") != 0
                      and body.get("chat_template_kwargs", {}).get("enable_thinking") is not False)
            for word in ("Let me weigh this. " * 40 if thinks else "").split(" ")[:-1]:
                ev({"reasoning_content": word + " "})
                time.sleep(0.08)
            for word in ANSWER.split(" "):
                ev({"content": word + " "})
            done = {"choices": [{"delta": {}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 8600, "completion_tokens": 1200, "prompt_tokens_details": {"cached_tokens": 6278}}}
            self.wfile.write(f"data: {json.dumps(done)}\n\n".encode())
        elif "plan finished" in text:
            # Every step done: the bar over the box goes, the thread's row stays.
            steps = [{"title": t, "status": "done"} for t in ("Read the code", "Change the greeting", "Run the tests")]
            call("plan", {"title": "A friendlier greeting", "steps": steps})
        elif "plan" in text:
            steps = [
                {"title": "Read the code", "status": "done"},
                {"title": "Change the greeting", "status": "doing"},
                {"title": "Run the tests", "status": "todo", "check": "true"},
            ]
            call("plan", {"title": "A friendlier greeting", "steps": steps})
        elif "picture" in text:
            ev({"content": "Drawing it."})
            call("run_shell", {"command": PICTURE})
        elif "guest" in text:
            ev({"content": "I'll look in the guest."})
            call("vm_run", {"vm": "test-vm", "command": "uname -a"})
        elif "long edit" in text:
            # A file written whole, past the 200 changed lines a question lists.
            ev({"content": "Writing the greetings."})
            lines = [f'    println!("hello {n}, {"and " * (n % 40)}welcome");' for n in range(250)]
            call("write_file", {"path": "src/main.rs", "content": "\n".join(["fn main() {", *lines, "}", ""])})
        elif "edit" in text:
            ev({"content": "Changing the greeting."})
            call("edit_file", {"path": "src/main.rs", "old_string": "\"hello\"", "new_string": "\"hello, world\""})
        elif "which" in text:
            # The agent's own questions to the person: one to pick from, one where several may be picked.
            ev({"content": "Two things are yours to decide."})
            call("ask_person", {"questions": [
                {"header": "Database", "question": "Which database should the shop keep its orders in?", "options": [
                    {"label": "SQLite", "description": "One file beside the program: nothing to run, one writer at a time."},
                    {"label": "Postgres", "description": "A server to run and back up; many writers."}]},
                {"header": "Parts", "question": "Which parts come first?", "multi": True, "options": [
                    {"label": "The API"}, {"label": "The page"}, {"label": "The import", "description": "Old orders."}]}]})
        elif "quiet ask" in text:
            # A first step of no words, only a call that waits: for the approval (ask mode), then 6 s of running.
            call("run_shell", {"command": "sleep 6; echo asked"})
        elif "ask" in text:
            ev({"content": "I'll run it."})
            call("run_shell", {"command": "echo asked"})
        elif "run" in text:
            ev({"content": "I'll look at the folder first."})
            call("run_shell", {"command": "ls -la"})
        else:
            answer = (
                SHELL if "shell block" in text else TABLES if "table" in text else CHECKLIST if "checklist" in text else DIAGRAM if "diagram" in text else PERSIAN if "persian" in text else ANSWER
            )
            for word in answer.split(" "):
                ev({"content": word + " "})
                time.sleep(0.005)
            ev({}, "stop")
        self.wfile.write(b"data: [DONE]\n\n")


http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
