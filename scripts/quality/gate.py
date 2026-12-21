#!/usr/bin/env python3
"""The quality gate: runs T10 and R6 against a built `code-arena`, as the person's own setup runs it.

    BIN=/path/to/code-arena python3 scripts/quality/gate.py run [--suite t10|t11|r6|long|feat|all] [--runs N] \
        [--windows 16384,32768] [--tasks NAME,...] [--goal] [--out DIR]
    python3 scripts/quality/gate.py selfcheck      # offline: each judge fails as made, passes once fixed
    python3 scripts/quality/gate.py summary --out DIR
    python3 scripts/quality/gate.py report --out DIR [--out DIR2 ...]   # one markdown table, printed

It builds nothing. Each run gets its repository fresh in a temp folder and runs
`$BIN -p <task> --mode yolo --output stream-json -C <repo>` with a time limit, then judges the repository. One JSON
line per run goes to OUT/results.jsonl, and OUT/summary.md has the table.

Isolation. Each run has its own Code Arena home (CODE_ARENA_HOME, a temp folder outside OUT, removed when the run
ends; a task's follow-up session shares it). Its data folder starts empty but for the engine windows: no session
store, history, memory or plugins of the person's. Its config folder links to the person's login (never copied) and
holds their settings without their own MCP servers, hooks and plugins, with Context7, chat sync and the update check
off and the command sandbox on. Their real folders are hidden from the run's commands (CODE_ARENA_SANDBOX_HIDE). What comes with the login is not isolated: Arena's and Core Intel's tools, and what Arena keeps for the account
(memory, skills).

A run that failed because the gateway or the engine was not there is marked `infra`: not counted as run or failed,
and made again by the next run of the gate.

R6's windows. At ca-cli 0.8.0 `agent.context` is only used when the gateway lists no window for the model
(`window_for` in crates/ca-cli/src/session.rs), and it is a user-scope setting a project cannot set. So a window is
forced through the engine-window record Code Arena keeps in its data folder (`engine-windows.json`: "the engine holds
N tokens, not what the gateway says"), which the gate writes into the run's own data folder for every model the
gateway lists. The person's files are not changed.

Requests, tokens and compactions come from the stream: `step_end` lines (one per main request; summary requests are
not among them), the `result` line's usage (the main requests'; a sub-agent's own requests are not in it), and the
notices ("Compacting…" per compaction, "Cleared earlier tool results…" per clearing). With CODE_ARENA_USAGE_LOG (set
on every run) a binary that supports it also writes one line per request, and those are summed too.
"""

from __future__ import annotations

import argparse
import contextlib
import io
import json
import os
import re
import secrets
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import tasks as T  # noqa: E402
import usage_report as U  # noqa: E402

GIT = ["git", "-c", "user.name=gate", "-c", "user.email=gate@example.invalid", "-c", "commit.gpgsign=false"]


def make_repo(task: T.Task, nonce: str) -> Path:
    repo = Path(tempfile.mkdtemp(prefix=f"gate-{task.name}-"))
    for path, text in task.files(nonce).items():
        p = repo / path
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
    subprocess.run(GIT + ["init", "-q", "-b", "main"], cwd=repo, check=True)
    subprocess.run(GIT + ["add", "-A"], cwd=repo, check=True)
    subprocess.run(GIT + ["commit", "-qm", "start"], cwd=repo, check=True)
    for path, text in (task.untracked(nonce) if task.untracked else {}).items():
        (repo / path).write_text(text)
    if task.setup:
        task.setup(repo, nonce)
    return repo


# ------------------------------------------------------------------------------------------------ the run's own home

# The person's files a run reads, by link: the login and the company's CA.
LINKED = ("credentials.json", "arena-ca.pem")
# Settings left out of a run's copy (their values are never written anywhere: they may hold tokens), and those it sets.
# Arena's own tools stay as the person has them: they come with the login, and are what a signed-in run is offered.
DROPPED = ("mcpServers", "hooks", "plugins.enabled")
# `tools.sandbox` is on: without a sandbox nothing would be hidden from a run's commands, so a run does not start.
FORCED = {"mcp.context7": False, "arena.syncChats": False, "update.check": False, "tools.sandbox": "on"}
# The program's variable that names more folders its sandbox hides (crates/ca-cli/src/app.rs, `private_paths`).
HIDE = "CODE_ARENA_SANDBOX_HIDE"


def person_folders() -> tuple[Path, Path]:
    """The person's config and data folders, as Code Arena finds them (`Paths::resolve`)."""
    home = os.environ.get("CODE_ARENA_HOME")
    if home:
        return Path(home).resolve() / "config", Path(home).resolve() / "data"
    config = os.environ.get("XDG_CONFIG_HOME") or str(Path.home() / ".config")
    data = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local" / "share")
    return Path(config).resolve() / "code-arena", Path(data).resolve() / "code-arena"


def hidden_from_a_run() -> list[str]:
    """What a run's commands must not see of the person's: the config and data folders Code Arena uses for them, the
    system's usual ones too (a portable copy leaves those behind), and where a linked file of the login really is.
    And this folder: the tasks' references and the staged tasks' stages, whole and uncompressed, are here. (Copies in
    other worktrees and in git's objects stay readable: for a strict run, start the gate from a copy outside the
    repository.)"""
    config, data = person_folders()
    usual = (Path.home() / ".config" / "code-arena", Path.home() / ".local" / "share" / "code-arena")
    found = [config, data, *(p.resolve() for p in usual), *((config / n).resolve() for n in LINKED),
             Path(__file__).resolve().parent]
    more = os.environ.get(HIDE, "").split(os.pathsep)
    return list(dict.fromkeys([str(p) for p in found] + [m for m in more if m]))


def parse_jsonc(text: str):
    """JSON with comments and trailing commas, as Code Arena reads its settings."""
    string = r'("(?:\\.|[^"\\])*")'
    text = re.sub(string + r"|//[^\n]*|/\*.*?\*/", lambda m: m.group(1) or " ", text, flags=re.S)
    text = re.sub(string + r"|,(?=\s*[}\]])", lambda m: m.group(1) or "", text)
    return json.loads(text)


def run_settings(person: dict) -> dict:
    """The person's settings for a run: DROPPED and FORCED keys taken out however they are written (dotted, or nested
    as `{"mcp": {"context7": true}}`), then FORCED set."""
    ours = (*DROPPED, *FORCED)

    def strip(table: dict, prefix: str) -> dict:
        out = {}
        for k, v in table.items():
            key = f"{prefix}{k}"
            if key in ours:
                continue
            if isinstance(v, dict) and any(o.startswith(key + ".") for o in ours):
                v = strip(v, key + ".")
            out[k] = v
        return out
    return {**strip(person, ""), **FORCED}


def make_home(windows: dict | None) -> Path:
    """A Code Arena home for one run (`config/`, `data/`), readable by its owner only. `windows` is the engine-window
    record to start with (None: the person's own, which says what their engines were found to hold)."""
    config, data = person_folders()
    settings: dict = {}
    if (config / "settings.json").exists():
        try:
            settings = parse_jsonc((config / "settings.json").read_text())
            assert isinstance(settings, dict)
        except (ValueError, AssertionError):
            # Not run with a guess: a file the gate cannot read may name MCP servers Code Arena would start.
            sys.exit(f"gate: {config / 'settings.json'} could not be read as settings; nothing was run")
    home = Path(tempfile.mkdtemp(prefix="gate-home-"))
    (home / "config").mkdir()
    (home / "data").mkdir()
    for name in LINKED:
        if (config / name).exists():
            (home / "config" / name).symlink_to(config / name)
    with open(os.open(home / "config" / "settings.json", os.O_WRONLY | os.O_CREAT, 0o600), "w") as f:
        json.dump(run_settings(settings), f, indent=2)
    (home / "data" / "engine-windows.json").write_text(
        json.dumps(person_windows(data) if windows is None else windows, indent=2))
    return home


def person_secrets() -> list[str]:
    """The keys and tokens in the person's `credentials.json`, to keep them out of what a run writes."""
    found: list[str] = []

    def walk(v, name: str) -> None:
        if isinstance(v, dict):
            for k, x in v.items():
                walk(x, k)
        elif isinstance(v, list):
            for x in v:
                walk(x, name)
        elif isinstance(v, str) and len(v) >= 8 and re.search(r"key|token|secret|password|cookie", name, re.I):
            found.append(v)
    try:
        walk(json.loads((person_folders()[0] / "credentials.json").read_text()), "")
    except (OSError, ValueError):
        pass
    return found


def redact(run_dir: Path) -> int:
    """Takes the person's keys out of a run's files; returns how many files held one. A second guard: the person's
    folders are hidden from a run's commands only by a binary that knows how (`supports_hiding`)."""
    keys, held = [k.encode() for k in person_secrets()], 0
    for path in run_dir.iterdir():
        data = clean = path.read_bytes()
        for k in keys:
            clean = clean.replace(k, b"[redacted]")
        if clean != data:
            path.write_bytes(clean)
            held += 1
    return held


def person_windows(data: Path) -> dict:
    try:
        return json.loads((data / "engine-windows.json").read_text())
    except (OSError, ValueError):
        return {}


# ------------------------------------------------------------------------------------------------ the window lever

def gateway_base(bin_: str, env: dict) -> str:
    """The gateway's address as `code-arena doctor` says it (no key is in that line)."""
    if os.environ.get("GATE_GATEWAY"):
        return os.environ["GATE_GATEWAY"].rstrip("/")
    out = subprocess.run([bin_, "doctor"], capture_output=True, text=True, timeout=120, env=env).stdout
    m = re.search(r"^\s*gateway\s+(\S+)", out, re.M)
    if not m:
        sys.exit("gate: `code-arena doctor` names no gateway, so no window can be forced (set GATE_GATEWAY)")
    g = m.group(1).rstrip("/")
    return g[:-3] if g.endswith("/v1") else g


def listed_models(bin_: str, env: dict) -> list[tuple[str, int | None]]:
    out = subprocess.run([bin_, "models"], capture_output=True, text=True, timeout=120, env=env).stdout
    models = []
    for line in out.splitlines():
        m = re.match(r"^(\S+)\s+(?:([\d,]+) tokens|its window not said)", line)
        if m:
            models.append((m.group(1), int(m.group(2).replace(",", "")) if m.group(2) else None))
    if not models:
        print("gate: `code-arena models` lists no model (infrastructure, no task was run)", file=sys.stderr)
        sys.exit(3)
    return models


def window_record(bin_: str, window: int) -> tuple[dict, dict]:
    """The engine-window record that says the engine holds `window` tokens, and the models it forces."""
    record = person_windows(person_folders()[1])
    home = make_home(None)  # asking writes caches: into a home of its own, not the person's
    try:
        env = {**os.environ, "CODE_ARENA_HOME": str(home)}
        base = gateway_base(bin_, env)
        models = listed_models(bin_, env)
        settings = json.loads((home / "config" / "settings.json").read_text())
        configured = settings.get("agent.context") or (settings.get("agent") or {}).get("context")
    finally:
        shutil.rmtree(home, ignore_errors=True)
    forced = {}
    for model, said in models:
        said = said or configured or 32768  # no window listed: agent.context, else the program's fallback
        if window < said:
            record[f"{base} {model}"] = {"said": said, "holds": window}
            forced[model] = window
    return record, forced


# ------------------------------------------------------------------------------------------------------ goal mode

# --goal: a long task's text is the run's goal and `python3 verify.py` its check, so the product itself carries the
# run on until the check passes. `--goal TEXT --check CMD` is one argument, split on spaces by the program
# (crates/ca-cli/src/goals.rs, `parse`): these words in a task's text would be taken for the goal's own.
GOAL_CHECK = "python3 verify.py"
# `--chat`: the prompt goes through `ide --stdio --client vscode` (chat_driver.py), as an editor sends it, not `-p`.
CHAT = False
CHAT_DRIVER = Path(__file__).resolve().parent / "chat_driver.py"
GOAL_START = "Start on the goal above, and work until its check passes."
GOAL_WORDS = {"--check", "--when", "--steps", "--minutes", "--tokens", "--until-met"}


def in_goal_mode(task: T.Task, goal: bool) -> bool:
    return goal and task.suite == "long"


def prompt_args(task: T.Task, text: str, goal: bool) -> list[str]:
    if not in_goal_mode(task, goal):
        return ["-p", text]
    assert not GOAL_WORDS & set(text.split()), f"{task.name}: its text holds a word of the goal's own"
    return ["-p", GOAL_START, "--goal", f"{text} --check {GOAL_CHECK}"]


# ------------------------------------------------------------------------------------------------------ one run

def supports_usage_log(bin_: str) -> bool:
    with open(bin_, "rb") as f:
        return b"CODE_ARENA_USAGE_LOG" in f.read()


def supports_hiding(bin_: str) -> bool:
    with open(bin_, "rb") as f:
        return HIDE.encode() in f.read()


# The texts the program writes that the failure signals are counted from (crates/ca-agent/src/{mend,repeats,turn}.rs).
MENDED_NOTE = "This call was mended before it ran"
# The three levels of the repeat guard.
REPEAT_NOTES = ("The model is repeating itself", "The model is still repeating itself",
                "The model kept repeating itself")
# Both clearings: the earlier turns' results, and this turn's older ones.
CLEARING_NOTES = ("Cleared earlier tool results", "Cleared this turn's older tool results")
# A notice that the program is waiting to ask the gateway again (crates/ca-llm/src/gateway.rs).
WAITING_NOTE = re.compile(r": trying again in \d+ s \(\d+ of \d+\)$|Waiting in its line: asking again"
                          r"|: waiting for the gateway, trying again in \d+ s \(")
# How a turn's error starts when the gateway or the engine failed it, not the task (the words of
# crates/ca-llm/src/gateway.rs, crates/ca-net/src/lib.rs and crates/ca-cli/src/session.rs).
INFRA_ERRORS = [
    ("gateway unreachable", r"the gateway could not be reached|https?://\S+ could not be reached"
     r"|https?://\S+ did not answer in time|the name in \S+ does not resolve|the certificate of \S+ is not trusted"
     r"|the stream broke before it began"),
    ("no model for the key", r"the gateway lists no model for your key"),
    ("key or sign-in", r"the gateway refused your API key|not signed in|\S+ has no OpenAI API \(404\)"),
    ("engine down", r"the gateway answered (?:408|429|5\d\d)\b|the model is overloaded|the answer stalled"
     r"|the stream ended with an error that may pass|a streamed event came garbled"
     r"|(?s:.{0,300}? is busy.{0,300}?Try again in )"),
]


# Errors that are the gateway's or the engine's answer to what the program sent: the task's failure, though no request
# was answered with a step.
REFUSED = re.compile(r"Arena's safeguards|the window refused the request|the gateway answered 4(?!08|29)\d\d\b")


def infra_reason(error: str | None) -> str | None:
    """Which infrastructure failure a turn's error text is, if it is one."""
    return next((name for name, rx in INFRA_ERRORS if re.match(rx, error or "")), None)


def infra_of(row: dict) -> str | None:
    """Why a recorded run is no run of its task (None: it counts). A pass counts, whatever ended it. Rows written
    before the `infra` field are read by their error text."""
    if "infra" in row:
        return row["infra"]
    if row.get("pass"):
        return None
    reason = infra_reason(row.get("result")) if row.get("is_error") else None
    unanswered = row.get("no_engine") and not REFUSED.match(row.get("result") or "")
    return reason or ("no request answered" if unanswered else None)


def merge_streams(a: dict, b: dict) -> dict:
    """Two sessions of one task as one run: counts added, the second's answer and usage last."""
    out = dict(b)
    for k in ("requests", "compactions", "clearings", "compact_noop", "mended", "repeats"):
        out[k] = a[k] + b[k]
    for k in ("tools", "tool_errors"):
        out[k] = {n: a[k].get(n, 0) + b[k].get(n, 0) for n in {**a[k], **b[k]}}
    for k in ("run_code", "plan_outputs", "shell"):
        out[k] = a[k] + b[k]
    for k in ("prompt", "cached", "completion"):
        out[k] = None if a[k] is None and b[k] is None else (a[k] or 0) + (b[k] or 0)
    return out


def failure_signals(s: dict) -> dict:
    """The record's EV3 fields, from a parsed stream."""
    errs = s["tool_errors"]
    return {"tool_errors": errs, "tool_error_total": sum(errs.values()),
            "edit_errors": errs.get("edit_file", 0) + errs.get("write_file", 0), "mended": s["mended"],
            "repeats": s["repeats"]}


def parse_stream(path: Path) -> dict:
    r = {"model": None, "edition": None, "requests": 0, "compactions": 0, "clearings": 0, "compact_noop": 0,
         "tools": {}, "run_code": [], "session": None, "result": None, "is_error": None, "prompt": None, "cached": None, "completion": None,
         # What the failure signals are counted from (EV3): tool errors by tool, mended calls, repeat notes, and what
         # the t11 judges read: the plan tool's results, the shell commands, the whole final answer.
         "tool_errors": {}, "mended": 0, "repeats": 0, "plan_outputs": [], "shell": [], "result_full": None,
         # The last line, when it says the program was waiting for the gateway.
         "waiting": None}
    for line in path.read_text(errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        t = v.get("type")
        r["waiting"] = v.get("text") if t == "notice" and WAITING_NOTE.search(v.get("text", "")) else None
        if t == "start":
            r["model"], r["edition"], r["session"] = v.get("model"), v.get("edition"), v.get("session")
        elif t == "step_end":
            r["requests"] += 1
        elif t == "notice":
            text = v.get("text", "")
            if text.startswith("Compacting"):
                r["compactions"] += 1
            elif text.startswith(CLEARING_NOTES):
                r["clearings"] += 1
            elif text.startswith("Nothing older to summarize") or text.startswith("The conversation could not be"):
                r["compact_noop"] += 1
            elif text.startswith(REPEAT_NOTES):
                r["repeats"] += 1
        elif t == "tool_start":
            r["tools"][v.get("name")] = r["tools"].get(v.get("name"), 0) + 1
            if v.get("name") == "run_code":
                r["run_code"].append((v.get("subject") or "")[:200])
            elif v.get("name") == "run_shell":
                r["shell"].append((v.get("subject") or "")[:300])
        elif t == "tool_end":
            out = v.get("output") or ""
            if v.get("is_error"):
                r["tool_errors"][v.get("name")] = r["tool_errors"].get(v.get("name"), 0) + 1
            if MENDED_NOTE in out:
                r["mended"] += 1
            if v.get("name") == "plan" and not v.get("is_error"):
                r["plan_outputs"].append(out)
        elif t == "result":
            u = v.get("usage") or {}
            r["result"] = (v.get("result") or "")[:300]
            r["result_full"] = (v.get("result") or "")[:4000]
            r["is_error"] = v.get("is_error")
            r["prompt"], r["cached"], r["completion"] = u.get("input_tokens"), u.get("cached_tokens"), u.get("output_tokens")
    return r


def parse_usage_log(path: Path) -> dict | None:
    if not path.exists():
        return None
    out = {"log_requests": 0, "log_main_requests": 0, "log_summary_requests": 0, "log_side_requests": 0,
           "log_prompt": 0, "log_cached": 0, "log_completion": 0, "log_reasoning": 0, "log_peak_prompt": 0,
           "log_summary_prompt": 0, "log_summary_completion": 0, "log_cut": 0}
    for line in path.read_text(errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        out["log_requests"] += 1
        purpose = v.get("purpose")
        if purpose in ("main", "summary", "side"):
            out[f"log_{purpose}_requests"] += 1
        for k in ("prompt", "cached", "completion", "reasoning"):
            out[f"log_{k}"] += int(v.get(k) or 0)
        out["log_peak_prompt"] = max(out["log_peak_prompt"], int(v.get("prompt") or 0))
        if purpose == "summary":
            out["log_summary_prompt"] += int(v.get("prompt") or 0)
            out["log_summary_completion"] += int(v.get("completion") or 0)
        out["log_cut"] += v.get("finish") == "length"
    out.update(time_and_cache(U.read_lines(path)))
    return out


def time_and_cache(lines: list[dict]) -> dict:
    """What the log says of re-reading and of time: the flags are usage_report.py's. The times are None for a log
    whose lines carry none."""
    rows = U.classify(lines)
    timed = any(r["ms"] is not None for r in rows)

    def total(k: str) -> int:
        return sum(r[k] or 0 for r in rows)
    out = {"log_reread": total("reread"), "log_reread_of": sum(r["prompt"] for r in rows if r["reread"] is not None)}
    for flag, key in (("cold", "log_cold"), ("fell back", "log_fell")):
        found = [r for r in rows if r["flag"] == flag]
        out[key], out[f"{key}_tok"] = len(found), sum(r["reread"] for r in found)
    out["log_ms"] = total("ms") if timed else None
    out["log_first_ms"] = total("first_ms") if timed else None
    out["log_write_ms"] = sum(r["ms"] - r["first_ms"] for r in rows
                              if r["ms"] is not None and r["first_ms"] is not None) if timed else None
    out["log_waited_ms"] = total("waited_ms") if timed else None
    out["log_by_what"] = U.by_what(rows)
    out["log_flags"] = [{k: r[k] for k in ("index", "what", "agent", "prompt", "cached", "flag", "cause")}
                        for r in rows if r["flag"] in ("cold", "fell back")]
    return out


def infra_of_run(sessions: list[dict], passed: bool, timed_out: bool, no_engine: bool) -> str | None:
    """Whether a run just made is an infrastructure failure, from its parsed streams: a session ended on one, the
    limit came while the program waited for the gateway, or nothing answered. A pass counts."""
    if passed:
        return None
    reason = next(filter(None, (infra_reason(s["result_full"]) for s in sessions if s["is_error"])), None)
    if not reason and timed_out and sessions[-1]["waiting"]:
        reason = "timed out waiting for the gateway"
    return reason or ("no request answered" if no_engine else None)


def run_one(bin_: str, sha: str, task: T.Task, n: int, window: int | None, out: Path, windows: dict | None,
            keep: bool, timeout_scale: float, goal: bool = False) -> dict:
    home = make_home(windows)
    try:
        return run_in(home, bin_, sha, task, n, window, out, keep, timeout_scale, goal)
    finally:
        shutil.rmtree(home, ignore_errors=True)  # links are removed, never followed


def run_in(home: Path, bin_: str, sha: str, task: T.Task, n: int, window: int | None, out: Path, keep: bool,
           timeout_scale: float, goal: bool) -> dict:
    nonce = secrets.token_hex(4)
    label = f"{task.name}" + (f"-w{window}" if window else "") + f"-r{n}"
    run_dir = out / "runs" / label
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)
    repo = make_repo(task, nonce)
    env = dict(os.environ)
    env["CODE_ARENA_USAGE_LOG"] = str(run_dir / "usage.jsonl")
    env["CODE_ARENA_HOME"] = str(home)
    env[HIDE] = os.pathsep.join(hidden_from_a_run())
    limit = int(task.timeout * timeout_scale)
    started = time.monotonic()
    # One session, or two: a task with a follow-up runs it as a fresh session in the same repository once the first
    # has ended (the usage log is appended to by both; each has its own stream).
    prompts = ([task.prompt(nonce)] + ([task.followup(nonce)] if task.followup else [])
               + (task.followups(nonce) if task.followups else []))
    timed_out, code = False, 0
    for i, text in enumerate(prompts):
        suffix = "" if i == 0 else str(i + 1)
        cmd = [bin_, *prompt_args(task, text, goal), "--mode", task.mode or "yolo", "--output", "stream-json",
               "-C", str(repo)]
        if CHAT:
            cmd = [sys.executable, str(CHAT_DRIVER), bin_, task.mode or "yolo", str(repo), text]
        with open(run_dir / f"stream{suffix}.jsonl", "wb") as so, open(run_dir / f"stderr{suffix}.txt", "wb") as se:
            p = subprocess.Popen(cmd, stdout=so, stderr=se, stdin=subprocess.DEVNULL, env=env, start_new_session=True)
            try:
                code = p.wait(timeout=limit)
            except subprocess.TimeoutExpired:
                timed_out = True
                os.killpg(p.pid, signal.SIGTERM)
                try:
                    code = p.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    os.killpg(p.pid, signal.SIGKILL)
                    code = p.wait()
        if timed_out:
            break
    wall = round(time.monotonic() - started, 1)
    if redact(run_dir):
        print(f"gate: {label} printed a key of the person's login; it was taken out of the run's files", flush=True)
    sessions = [parse_stream(run_dir / "stream.jsonl")]
    sessions += [parse_stream(run_dir / f"stream{i}.jsonl") for i in range(2, len(prompts) + 1)
                 if (run_dir / f"stream{i}.jsonl").exists()]
    s = sessions[0]
    for later in sessions[1:]:
        s = merge_streams(s, later)
    s = {k: v for k, v in s.items() if k != "waiting"}
    record = {"task": task.name, "suite": task.suite, "window": window, "run": n, "sha256": sha, "nonce": nonce}
    if in_goal_mode(task, goal):
        record["goal"] = True
    passed, detail = task.judge(repo, nonce, s)
    record.update({
        # `judged`: the repository's state alone; `pass` also needs the run to have ended within its limit.
        "pass": bool(passed) and not timed_out, "judged": bool(passed), "detail": detail, "exit": code, "timed_out": timed_out,
        "limit_s": limit, "wall_s": wall, **s, **failure_signals(s),
    })
    # The judge's own evidence (the plan's text, the whole answer) is in the stream file: a record keeps it short.
    record["plan_outputs"] = [o[:300] for o in s["plan_outputs"]][:3]
    record["result_full"] = (s["result_full"] or "")[:300]
    u = parse_usage_log(run_dir / "usage.jsonl")
    record["usage_log"] = u is not None
    if u:
        record.update(u)
    # No request answered and the turn ended on an error: nothing is there to ask, so the gate stops.
    record["no_engine"] = (bool(s["is_error"]) and s["requests"] == 0 and not (u or {}).get("log_requests")
                           and not REFUSED.match(s["result"] or ""))
    # An infrastructure failure: either session ended on one, or the limit came while the program waited for the
    # gateway. Kept in results.jsonl for the record, but no run of the task: not counted, and made again.
    infra = record["infra"] = infra_of_run(sessions, record["pass"], timed_out, record["no_engine"])
    verdict = f"INFRA ({infra})" if infra else "PASS" if record["pass"] else "FAIL"
    (run_dir / "judge.txt").write_text(f"{verdict}: {detail}\n")
    if keep:
        record["repo"] = str(repo)
    else:
        shutil.rmtree(repo, ignore_errors=True)
    return record


# ------------------------------------------------------------------------------------------------------ summary

def fmt(n) -> str:
    if n is None:
        return "-"
    return f"{n / 1000:.1f}k" if n >= 1000 else str(n)


def read_results(out: Path) -> list[dict]:
    """The runs recorded in OUT/results.jsonl; a line cut short (a run killed while writing it) is skipped."""
    rows = []
    path = out / "results.jsonl"
    for line in (path.read_text().splitlines() if path.exists() else []):
        try:
            rows.append(json.loads(line))
        except ValueError:
            continue
    return rows


def runs_of(rows: list[dict], sha: str | None, legacy: str | None) -> list[dict]:
    """The rows of the binary SHA. A row with no sha256 (written before the field was) belongs to LEGACY, the binary
    meta.json named before this run: an OUT holds one binary."""
    return [r for r in rows if sha is not None and r.get("sha256", legacy) == sha]


def latest_runs(rows: list[dict], sha: str | None, legacy: str | None) -> list[dict]:
    """The counted runs: one row per (task, window, run), the last written that is no infrastructure failure."""
    last: dict[tuple, dict] = {}
    for r in runs_of(rows, sha, legacy):
        if not infra_of(r):
            last[(r["task"], r["window"], r["run"])] = r
    return list(last.values())


def by_group(item):
    (suite, task, window) = item[0]
    return suite, task, window or 0


def counts_table(counted: list[dict], lost: list[dict]) -> list[str]:
    """Pass counts per task over the repeats, with each run's outcome; infrastructure failures stand apart."""
    table: dict[tuple, dict] = {}
    for r in lost:  # an attempt lost to infrastructure shows until the run is made
        table.setdefault((r["suite"], r["task"], r["window"]), {})[r["run"]] = "infra"
    for r in counted:
        outcome = "pass" if r["pass"] else "timeout" if r["timed_out"] else "fail"
        table.setdefault((r["suite"], r["task"], r["window"]), {})[r["run"]] = outcome
    lines = ["Pass counts per task (`infra`: attempts lost to the gateway or the engine, not counted as runs).\n",
             "| task | window | passed/run | by run | infra |", "|---|---|---|---|---|"]
    for (suite, task, window), runs in sorted(table.items(), key=by_group):
        made = [o for o in runs.values() if o != "infra"]
        infra = sum((r["task"], r["window"]) == (task, window) for r in lost)
        lines.append(f"| {task} | {window or 'as listed'} | {made.count('pass')}/{len(made)} "
                     f"| {', '.join(f'{n} {o}' for n, o in sorted(runs.items()))} | {infra} |")
    return lines


def signals_table(groups: dict, logged: bool) -> list[str]:
    """The failure signals beside the pass columns (EV3): sums over a row's runs, but the peak prompt (the largest) and
    tokens per solved task (the row's prompt and completion tokens over its passes)."""
    lines = ["Failure signals, summed over the runs of a row: `tool errors` are the tool calls that came back as "
             "errors, by tool (edit_file+write_file / all others); `mended` the calls the program mended; `repeats` the "
             "notes that asked the model to try another way; `summary share` the share of prompt tokens the summary "
             "requests took; `tokens/solved` prompt and completion tokens over the passes.\n",
             "| task | window | requests | tool errors edit+write / other | mended | repeats | compactions "
             "| summary share | peak prompt | tokens/solved |", "|---|---|---|---|---|---|---|---|---|---|"]
    for (suite, task, window), rs in sorted(groups.items(), key=lambda kv: (kv[0][0], kv[0][1], kv[0][2] or 0)):
        def tot(k):
            return sum(int(r.get(k) or 0) for r in rs)
        edit = tot("edit_errors")
        other = tot("tool_error_total") - edit
        prompt = tot("log_prompt") if logged else tot("prompt")
        summary = tot("log_summary_prompt")
        peak = max((r.get("log_peak_prompt") or 0) for r in rs) if logged else 0
        spent = prompt + (tot("log_completion") if logged else tot("completion"))
        passes = sum(bool(r["pass"]) for r in rs)
        if not any("tool_error_total" in r for r in rs):  # a row written before these were counted
            edit = other = "-"
        lines.append(f"| {task} | {window or 'as listed'} | {tot('requests')} | {edit} / {other} "
                     f"| {tot('mended') if edit != '-' else '-'} | {tot('repeats') if edit != '-' else '-'} "
                     f"| {tot('compactions')} "
                     f"| {f'{summary * 100 / prompt:.0f}%' if logged and prompt else '-'} "
                     f"| {fmt(peak) if logged else '-'} | {fmt(spent // passes) if passes and spent else '-'} |")
    return lines


def time_tables(groups: dict) -> list[str]:
    """Where the time and the re-read prompt tokens went: by task and window, by what the requests were for, and each
    cold request. A row written before these were counted shows `-`."""
    lines = ["Re-reading and time, as means per run. `re-read` are prompt tokens the cache did not hold; `cold` and "
             "`fell back` are usage_report.py's flags (requests/tokens); `request s` the answered attempts, of which "
             "`to first token` (queue and prompt reading) and `writing`; `waited` is retries and the model's line; "
             "the last column is the wall time outside requests and waits (`-` where requests ran at once and add up "
             "to more than the wall time).\n",
             "| task | window | re-read tok | re-read % | cold n/tok | fell back n/tok | request s | to first token s "
             "| writing s | waited s | wall minus requests s |", "|---|---|---|---|---|---|---|---|---|---|---|"]
    totals: dict = {}
    cold = []
    for (suite, task, window), rs in sorted(groups.items(), key=lambda kv: (kv[0][0], kv[0][1], kv[0][2] or 0)):
        counted = [r for r in rs if r.get("log_reread") is not None]
        timed = [r for r in rs if r.get("log_ms") is not None]

        def mean(of: list, k: str, per: int = 1) -> str:
            return f"{statistics.mean(r[k] for r in of) / per:.0f}" if of else "-"

        def pair(key: str) -> str:
            if not counted:
                return "-"
            return f"{statistics.mean(r[key] for r in counted):.1f}/{fmt(round(statistics.mean(r[key + '_tok'] for r in counted)))}"
        reread = sum(r["log_reread"] for r in counted)
        of = sum(r["log_reread_of"] for r in counted)
        outside = (statistics.mean(r["wall_s"] - (r["log_ms"] + r["log_waited_ms"]) / 1000 for r in timed)
                   if timed else None)
        lines.append(f"| {task} | {window or 'as listed'} "
                     f"| {fmt(round(reread / len(counted))) if counted else '-'} "
                     f"| {f'{reread * 100 / of:.0f}%' if of else '-'} | {pair('log_cold')} | {pair('log_fell')} "
                     f"| {mean(timed, 'log_ms', 1000)} | {mean(timed, 'log_first_ms', 1000)} "
                     f"| {mean(timed, 'log_write_ms', 1000)} | {mean(timed, 'log_waited_ms', 1000)} "
                     f"| {f'{outside:.0f}' if outside is not None and outside >= 0 else '-'} |")
        for r in sorted(rs, key=lambda r: r["run"]):
            U.add(totals, r.get("log_by_what") or {})
            cold += [(task, window, r["run"], f) for f in r.get("log_flags") or [] if f["flag"] == "cold"]
    if totals:
        lines.append("\nBy what the requests were for, over every run. `thought chars` counts the reasoning text that "
                     "came with the answers; `completion tok/s` is over the time after the first token; "
                     "`re-read tok/s` is approximate (the time to the first token includes queueing).\n")
        lines += U.what_table(totals)
    if cold:
        lines.append("\nCold requests (`#` is the line in the run's usage log):\n")
        lines += ["| task | window | run | # | what | prompt tok | cached | cause |", "|---|---|---|---|---|---|---|---|"]
        lines += [f"| {task} | {window or 'as listed'} | {run} | {f['index']} | {f['what']} | {f['prompt']:,} "
                  f"| {f['cached']:,} | {f['cause']} |" for task, window, run, f in cold]
    return lines


def summarize(out: Path) -> str:
    meta = {}
    if (out / "meta.json").exists():
        meta = json.loads((out / "meta.json").read_text())
    every = read_results(out)
    rows = latest_runs(every, meta.get("sha256"), meta.get("sha256"))
    lost = [r for r in runs_of(every, meta.get("sha256"), meta.get("sha256")) if infra_of(r)]
    logged = any(r.get("usage_log") for r in rows)
    groups: dict[tuple, list] = {}
    for r in rows:
        groups.setdefault((r["suite"], r["task"], r["window"]), []).append(r)
    lines = []
    if meta:
        lines.append(f"Binary `{meta.get('bin')}` sha256 `{meta.get('sha256')}`; usage log "
                     f"{'supported' if meta.get('usage_log') else 'not supported by this binary'}.\n")
    if meta.get("goal"):
        lines.append(f"The long tasks ran in goal mode: their text as `--goal`, `{GOAL_CHECK}` as its `--check`.\n")
    if meta.get("halted"):
        lines.append(f"Stopped after runs in a row went past their limit, at window(s): "
                     f"{', '.join(str(w or 'as listed') for w in meta['halted'])}.\n")
    lines.append("`pass` needs the judge to pass and the run to end within its limit; `judged` is the judge alone; "
                 "`errors` counts runs whose last answer was an error (the judge still reads the repository).\n")
    if logged:
        lines.append("Token columns are the usage log's (every request: main, summary and side, sub-agents' "
                     "included), as means per run; `req main/sum/side` are its request counts; `peak prompt` is "
                     "the largest prompt of one request; `steps` are the stream's `step_end` lines.\n")
        lines.append("| task | window | pass | judged | errors | wall s (median) | steps (mean) "
                     "| req main/sum/side (mean) | prompt tok | cached | completion | summary prompt | peak prompt "
                     "| compactions per run | clearings | timeouts |")
        lines.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    else:
        lines.append("| task | window | pass | judged | errors | wall s (median) | requests (mean) | prompt tok (mean) "
                     "| cached (mean) | completion (mean) | compactions per run | clearings | timeouts |")
        lines.append("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
    totals: dict[tuple, list[int]] = {}
    for (suite, task, window), rs in sorted(groups.items(), key=lambda kv: (kv[0][0], kv[0][1], kv[0][2] or 0)):
        rs.sort(key=lambda r: r["run"])
        passes = sum(r["pass"] for r in rs)
        t = totals.setdefault((suite, window), [0, 0, 0, 0, 0, 0])
        t[0] += passes
        t[1] += len(rs)
        for i, k in ((2, "log_prompt"), (3, "log_cached"), (4, "log_completion"), (5, "compactions")):
            t[i] += sum(int(r.get(k) or 0) for r in rs)

        def mean(k):
            vals = [r[k] for r in rs if r.get(k) is not None]
            return round(statistics.mean(vals)) if vals else None
        head = (f"| {task} | {window or 'as listed'} | {passes}/{len(rs)} "
                f"| {sum(r.get('judged', r['pass']) for r in rs)} | {sum(bool(r.get('is_error')) for r in rs)} "
                f"| {statistics.median(r['wall_s'] for r in rs):.0f} ")
        tail = (f"| {' '.join(str(r['compactions']) for r in rs)} | {' '.join(str(r['clearings']) for r in rs)} "
                f"| {sum(r['timed_out'] for r in rs)} |")
        if logged:
            lines.append(head + f"| {mean('requests')} | {mean('log_main_requests')}/{mean('log_summary_requests')}/"
                         f"{mean('log_side_requests')} | {fmt(mean('log_prompt'))} | {fmt(mean('log_cached'))} "
                         f"| {fmt(mean('log_completion'))} | {fmt(mean('log_summary_prompt'))} "
                         f"| {fmt(max((r.get('log_peak_prompt') or 0) for r in rs))} " + tail)
        else:
            lines.append(head + f"| {mean('requests')} | {fmt(mean('prompt'))} | {fmt(mean('cached'))} "
                         f"| {fmt(mean('completion'))} " + tail)
    lines.append("")
    lines += counts_table(rows, lost)
    lines.append("")
    lines += signals_table(groups, logged)
    lines.append("")
    if logged:
        lines += time_tables(groups)
        lines.append("")
    for (suite, window), (p, n, pr, ca, co, comp) in sorted(totals.items(), key=lambda kv: (kv[0][0], kv[0][1] or 0)):
        line = f"- {suite.upper()}{f' at {window}' if window else ''}: {p}/{n} passed"
        if logged:
            share = f" ({ca * 100 / pr:.1f}% cached)" if pr else ""
            line += (f"; {pr:,} prompt tokens{share}, {co:,} completion, {comp} compactions, over {n} runs "
                     f"(the usage log)")
        lines.append(line)
    if lost:
        made = {(r["task"], r["window"], r["run"]) for r in rows}
        lines.append("\nInfrastructure failures (not counted; running the gate again makes the pending ones):\n")
        for r in lost:
            state = "made since" if (r["task"], r["window"], r["run"]) in made else "pending"
            lines.append(f"- {r['task']} at {r['window'] or 'as listed'}, run {r['run']}: {infra_of(r)} ({state})")
    text = "\n".join(lines) + "\n"
    (out / "summary.md").write_text(text)
    return text


# ------------------------------------------------------------------------------------------------------ report

def report(folders: list[Path]) -> str:
    """One markdown table over OUT folders, for publishing: a row for each build, model, setup, suite and window. Runs
    of the same row in several folders are added up; those of different binaries never are. Writes no file."""
    groups: dict[tuple, dict] = {}
    for out in dict.fromkeys(folders):
        try:
            meta = json.loads((out / "meta.json").read_text())
        except (OSError, ValueError):
            sys.exit(f"gate: {out} has no meta.json: not a folder the gate wrote")
        sha = meta.get("sha256")
        every = read_results(out)
        counted = latest_runs(every, sha, sha)
        lost = [r for r in runs_of(every, sha, sha) if infra_of(r)]
        models = {r["model"] for r in counted + lost if r.get("model")}
        only = next(iter(models)) if len(models) == 1 else "-"  # a run that never started names none
        # The binary's own version may lag its source, so its file's name is said too.
        name = Path(meta.get("bin", "?")).name
        build = f"{meta.get('version', '?')}, {name} ({str(sha)[:8]})"
        setup = "isolated" if "isolation" in meta else "person's own"
        for rows, kind in ((counted, "counted"), (lost, "lost")):
            for r in rows:
                model = r.get("model") or only
                window = "as listed"
                if r["window"]:
                    forced = meta.get("forced", {}).get(str(r["window"]), {})
                    held = model in forced if model != "-" else bool(forced)
                    window = f"{r['window']:,}" + ("" if held else " (not forced)")
                how = setup + (", goal mode" if r.get("goal") else "")
                key = (build, model, how, r["suite"], r["window"] or 0, window)
                groups.setdefault(key, {"counted": [], "lost": []})[kind].append(r)
    lines = ["| build | model | setup | suite | window | passed/run | infra failures | median time | median prompt tokens |",
             "|---|---|---|---|---|---|---|---|---|"]
    partial = False
    for (build, model, setup, suite, _, window), g in sorted(groups.items()):
        runs = g["counted"]
        walls = [r["wall_s"] for r in runs]
        # The usage log counts every request; without it, the turn's main requests, which a cut-off run does not say.
        prompts = [r.get("log_prompt") if r.get("usage_log") else r.get("prompt") for r in runs]
        mark = "" if all(r.get("usage_log") for r in runs) else " *"
        known = [x for x in prompts if x is not None]
        partial = partial or bool(mark and known)
        lines.append(f"| {build} | {model} | {setup} | {suite.upper()} | {window} "
                     f"| {sum(bool(r['pass']) for r in runs)}/{len(runs)} | {len(g['lost'])} "
                     f"| {f'{statistics.median(walls):.0f} s' if walls else '-'} "
                     f"| {fmt(round(statistics.median(known))) + mark if known else '-'} |")
    lines.append("")
    lines.append("A run passes when its judge passes within its time limit; medians are over the runs counted, a "
                 "time-out at its limit. Infrastructure failures are attempts lost to the gateway or the engine, not "
                 "counted as runs. Setup `person's own`: runs made before each had a home of its own.")
    if partial:
        lines.append("\n\\* No usage log: the main requests' tokens only, of the runs that reported them.")
    return "\n".join(lines) + "\n"


def selfcheck_report() -> int:
    check, failed = checker("report")
    root = Path(tempfile.mkdtemp(prefix="gate-selfcheck-"))
    try:
        def folder(name: str, sha: str, rows: list[dict], **meta) -> Path:
            out = root / name
            out.mkdir()
            (out / "meta.json").write_text(json.dumps({"sha256": sha, "version": "code-arena 9", "bin": "/x/ca-9", **meta}))
            (out / "results.jsonl").write_text("".join(json.dumps({"sha256": sha, **r}) + "\n" for r in rows))
            return out

        def row(run: int, ok: bool, wall: float, prompt: int, window: int | None = 16384, **more) -> dict:
            return {"task": "r6-skill", "suite": "r6", "window": window, "run": run, "pass": ok, "wall_s": wall,
                    "timed_out": False, "usage_log": True, "log_prompt": prompt, "model": "m", **more}
        down = row(2, False, 5, 0, is_error=True, result="the gateway could not be reached (x)", infra="gateway unreachable")
        new = {"isolation": {}, "forced": {"16384": {"m": 16384}, "131072": {}}}
        a = folder("a", "aaaaaaaaaa", [row(1, True, 100, 2000), down, row(1, True, 50, 900, 131072)], **new)
        b = folder("b", "aaaaaaaaaa", [row(1, False, 300, 6000)], **new)
        never = {**row(1, False, 0, 0), "model": None, "is_error": True, "no_engine": True,
                 "result": "the gateway lists no model for your key", "usage_log": False, "log_prompt": None}
        c = folder("c", "cccccccccc", [never])
        got = report([a, b, c, a]).splitlines()
        head = "| code-arena 9, ca-9 (aaaaaaaa) | m | isolated | R6 |"
        check("folders of one binary add up, a folder given twice counts once", got[2],
              f"{head} 16,384 | 1/2 | 1 | 200 s | 4.0k |")
        check("a window that was not forced says so", got[3], f"{head} 131,072 (not forced) | 1/1 | 0 | 50 s | 900 |")
        check("another binary apart; infrastructure only", got[4],
              "| code-arena 9, ca-9 (cccccccc) | - | person's own | R6 | 16,384 (not forced) | 0/0 | 1 | - | - |")
        check("no summary is written", [p.name for p in a.glob("summary.md")], [])
    finally:
        shutil.rmtree(root, ignore_errors=True)
    return failed[0]


# ------------------------------------------------------------------------------------------------------ commands

FIXTURES = Path(__file__).resolve().parent / "fixtures"


def selfcheck_metrics() -> int:
    """Replays the recorded stream and usage log in fixtures/ through the extraction and the summary, offline, and
    the prefix breakdown through its fixture request; returns how many checks failed."""
    bad = 0

    def check(what: str, got, want) -> None:
        nonlocal bad
        ok = got == want
        bad += not ok
        print(f"{'ok  ' if ok else 'BAD '} metrics: {what}: {got!r}" + ("" if ok else f" (wanted {want!r})"))
    s = parse_stream(FIXTURES / "stream_edit_errors.jsonl")
    sig = failure_signals(s)
    check("tool errors by tool", sig["tool_errors"], {"edit_file": 2, "write_file": 1, "grep": 1})
    check("edit_file and write_file errors", sig["edit_errors"], 3)
    check("mended-call notices", sig["mended"], 1)
    check("repeat notes", sig["repeats"], 1)
    check("requests (step_end lines)", s["requests"], 4)
    check("compactions, and clearings of both kinds", (s["compactions"], s["clearings"]), (1, 2))
    check("shell commands", s["shell"], ["python3 -m unittest discover -s tests -t ."])
    check("stream tokens", (s["prompt"], s["cached"], s["completion"]), (30000, 20000, 900))
    u = parse_usage_log(FIXTURES / "usage_log.jsonl") or {}
    check("usage log: requests by purpose", (u.get("log_main_requests"), u.get("log_summary_requests")), (3, 1))
    check("usage log: prompt tokens", u.get("log_prompt"), 33000)
    check("usage log: summary prompt, peak prompt", (u.get("log_summary_prompt"), u.get("log_peak_prompt")), (13000, 13000))
    check("usage log: answers cut at their length", u.get("log_cut"), 1)
    check("usage log without times: none are made up",
          (u.get("log_ms"), u.get("log_first_ms"), u.get("log_write_ms"), u.get("log_waited_ms")), (None,) * 4)
    t = parse_usage_log(FIXTURES / "usage_log_timed.jsonl") or {}
    check("timed log: cold requests and their tokens", (t.get("log_cold"), t.get("log_cold_tok")), (2, 21000))
    check("timed log: fell back and its tokens", (t.get("log_fell"), t.get("log_fell_tok")), (2, 12000))
    check("timed log: flags and causes (a sub-agent's first, an unsaid cache and a completion have none)",
          [(f["index"], f["flag"], f["cause"]) for f in t.get("log_flags", [])],
          [(3, "cold", "summary request"), (4, "fell back", "after summary"), (5, "cold", "tools changed"),
           (9, "fell back", "history rewritten")])
    rows = U.classify(U.read_lines(FIXTURES / "usage_log_timed.jsonl"))
    check("timed log: the firsts", [r["index"] for r in rows if r["flag"] == "first"], [1, 6])
    check("timed log: re-read tokens and the prompts they are of",
          (t.get("log_reread"), t.get("log_reread_of")), (52000, 70000))
    check("timed log: time sums",
          (t.get("log_ms"), t.get("log_first_ms"), t.get("log_write_ms"), t.get("log_waited_ms")),
          (105500, 51000, 54000, 2000))
    whats = t.get("log_by_what", {})
    check("timed log: by what", sorted(whats), ["completion|session", "summary|session", "turn|session", "turn|sub-agent"])
    check("timed log: thought characters", (whats["turn|session"]["thought_chars"], whats["turn|sub-agent"]["thought_chars"]),
          (300, 50))
    # The summary: one passing run built from the fixtures prints the new columns.
    out = Path(tempfile.mkdtemp(prefix="gate-selfcheck-"))
    try:
        row = {"task": "t11-edit-drift", "suite": "t11", "window": None, "run": 1, "sha256": "x", "pass": True,
               "judged": True, "wall_s": 10.0, "timed_out": False, "usage_log": True, "no_engine": False, **s, **sig, **u}
        (out / "results.jsonl").write_text(json.dumps(row) + "\n")
        (out / "meta.json").write_text(json.dumps({"sha256": "x", "bin": "fixture", "usage_log": True}))
        text = summarize(out)
        want = "| t11-edit-drift | as listed | 4 | 3 / 1 | 1 | 1 | 1 | 39% | 13.0k | 34.6k |"
        check("summary row", want in text.splitlines(), True)
        check("a log without times shows - for them", "| - | - | - | - | - |" in text, True)
        (out / "results.jsonl").write_text(json.dumps({**row, **t}) + "\n")
        text = summarize(out)
        check("timed summary: the task's row", "| t11-edit-drift | as listed | 52.0k | 74% | 2.0/21.0k | 2.0/12.0k "
              "| 106 | 51 | 54 | 2 | - |" in text.splitlines(), True)
        check("timed summary: by what, with thought characters",
              any(l.startswith("| turn | sub-agent | 1 | 5,000 | 5,000 | 100 | 50 | 6 |") for l in text.splitlines()), True)
        check("timed summary: each cold request",
              "| t11-edit-drift | as listed | 1 | 5 | turn | 9,000 | 0 | tools changed |" in text.splitlines(), True)
        older = {k: v for k, v in row.items() if k not in time_and_cache([])}
        (out / "results.jsonl").write_text(json.dumps(older) + "\n")
        check("a row from before these were counted",
              "| t11-edit-drift | as listed | - | - | - | - | - | - | - | - | - |" in summarize(out).splitlines(), True)
    finally:
        shutil.rmtree(out, ignore_errors=True)
    import prefix_breakdown as P
    b = P.breakdown(json.loads((FIXTURES / "first_request.json").read_text()))
    check("prefix breakdown: tools and sizes", (b["tool_count"], b["system_bytes"] > 5000, b["tools_bytes"] > 10000), (37, True, True))
    check("prefix breakdown: skills note is a part", "skills note" in dict(b["system"]), True)
    return bad

def checker(area: str):
    """A `check(what, got, want)` that prints, and the count of those that failed."""
    failed = [0]

    def check(what: str, got, want) -> None:
        ok = got == want
        failed[0] += not ok
        print(f"{'ok  ' if ok else 'BAD '} {area}: {what}: {got!r}" + ("" if ok else f" (wanted {want!r})"))
    return check, failed


# The program's words the gate counts or classifies by, and the source that writes each: a reworded notice or error
# would otherwise go uncounted in silence.
SOURCE_WORDS = {
    "crates/ca-agent/src/turn.rs": [*CLEARING_NOTES, "Compacting"],
    "crates/ca-agent/src/repeats.rs": list(REPEAT_NOTES),
    "crates/ca-agent/src/mend.rs": [MENDED_NOTE],
    "crates/ca-llm/src/gateway.rs": [
        "the gateway could not be reached", ": trying again in {} s ({counted} of {})",
        ": waiting for the gateway, trying again in {} s (",
        "Waiting in its line: asking again", "the gateway answered {status}", "the model is overloaded",
        "the stream ended with an error that may pass", "a streamed event came garbled",
        "the stream broke before it began", "the answer stalled", "the gateway refused your API key",
        "has no OpenAI API (404)"],
    "crates/ca-net/src/lib.rs": ["{url} could not be reached", "{url} did not answer in time", "does not resolve",
                                 "is not trusted"],
    "crates/ca-cli/src/session.rs": ["the gateway lists no model for your key"],
}


def selfcheck_infra() -> int:
    """Which errors are the infrastructure's and which the task's, and the program's words they are told by."""
    check, failed = checker("infra")
    root = Path(__file__).resolve().parents[2]
    for path, words in SOURCE_WORDS.items() if (root / "crates").is_dir() else ():
        text = (root / path).read_text() if (root / path).exists() else ""
        check(f"{path} still writes what the gate reads", [w for w in words if w not in text], [])
    url = "https://gateway.example/v1/chat/completions"
    for error, want in [
        (f"the gateway could not be reached ({url} could not be reached: refused), and still after 5 tries",
         "gateway unreachable"),
        (f"{url} did not answer in time", "gateway unreachable"),
        ("the gateway lists no model for your key", "no model for the key"),
        ("the gateway refused your API key (401): make a new one", "key or sign-in"),
        ("not signed in: run code-arena login --url https://YOUR-ARENA", "key or sign-in"),
        ("the gateway answered 503 (no healthy deployment), and still after 5 tries", "engine down"),
        ("the answer stalled: nothing came for 600 s", "engine down"),
        ("qwen is busy: 2 answers of the chat wait for it. Try again in 30 seconds.", "engine down"),
        ("Arena's safeguards refused the request: it holds a password.", None),
        ("the window refused the request: too long", None),
        ("the gateway answered 422: a bad request", None),
        ("The tests still fail: the gateway could not be reached by the code.", None),
    ]:
        check(error[:60], infra_reason(error), want)
    down = {"pass": False, "is_error": True, "result": "the gateway could not be reached (x)", "no_engine": False}
    check("an old row that ended on an outage", infra_of(down), "gateway unreachable")
    check("a run whose judge passed counts", infra_of({**down, "pass": True}), None)
    check("a plain time-out counts", infra_of({"pass": False, "is_error": None, "timed_out": True}), None)
    check("an old no_engine row", infra_of({"pass": False, "no_engine": True, "result": "?"}), "no request answered")
    check("an old no_engine row the window refused",
          infra_of({"pass": False, "no_engine": True, "result": "the window refused the request: too long"}), None)
    # A time limit that came while the program waited: told from the stream's last line, with no clock here.
    stream = Path(tempfile.mkdtemp(prefix="gate-selfcheck-")) / "stream.jsonl"
    try:
        retry = {"type": "notice", "text": "the gateway answered 503: trying again in 60 s (1 of 5)"}
        busy = {"type": "notice", "text": "m is busy. Waiting in its line: asking again every 30 s (Stop ends it)."}
        away = {"type": "notice", "text": "the gateway answered 503: waiting for the gateway, trying again in 30 s "
                                          "(60 s of at most 600 s waited; Ctrl+C or Stop ends the wait)"}
        for what, lines, want in [
            ("a limit reached while waiting out an outage", [away], "timed out waiting for the gateway"),
            ("a limit reached while trying again", [retry], "timed out waiting for the gateway"),
            ("a limit reached while waiting in the line", [busy], "timed out waiting for the gateway"),
            ("a limit reached once the model answered again", [retry, {"type": "thinking", "text": "So"}], None),
        ]:
            stream.write_text("".join(json.dumps(x) + "\n" for x in lines))
            check(what, infra_of_run([parse_stream(stream)], False, True, False), want)
    finally:
        shutil.rmtree(stream.parent, ignore_errors=True)
    return failed[0]


# A stand-in for the binary: it does what GATE_FAKE says and notes what its run could see.
FAKE_BIN = r"""#!/usr/bin/env python3
import json, os, sys, time
from pathlib import Path
if sys.argv[1] == "doctor":
    print("  gateway   http://gw.invalid/v1")
    sys.exit(0)
if sys.argv[1] == "models":
    print("big  131,072 tokens\nunsaid  its window not said")
    sys.exit(0)
if "--version" in sys.argv:
    print("code-arena 0.0.0-fake")
    sys.exit(0)
home = Path(os.environ["CODE_ARENA_HOME"])
repo = Path(sys.argv[sys.argv.index("-C") + 1])
seen = {"argv": sys.argv[1:], "home": str(home), "config": sorted(p.name for p in (home / "config").iterdir()),
        "data": sorted(p.name for p in (home / "data").iterdir()),
        "linked": (home / "config" / "credentials.json").is_symlink(),
        "settings": json.loads((home / "config" / "settings.json").read_text()),
        "hide": os.environ.get("CODE_ARENA_SANDBOX_HIDE", "").split(os.pathsep)}
with open(os.environ["GATE_FAKE_SEEN"], "a") as f:
    f.write(json.dumps(seen) + "\n")
(home / "data" / "sessions.db").write_text("this run's")
def line(**v):
    print(json.dumps(v), flush=True)
line(type="start", model="fake-model", session="s")
mode = os.environ["GATE_FAKE"]
down = "the gateway could not be reached (http://127.0.0.1:9 could not be reached: refused), and still after 5 tries"
if mode == "refused":
    line(type="result", result="the window refused the request: 20000 tokens, it holds 16384", is_error=True)
    sys.exit(1)
if mode == "busy":
    line(type="notice", text="the gateway answered 503: trying again in 60 s (1 of 5)")
    time.sleep(60)
if mode == "leak":
    key = json.loads((home / "config" / "credentials.json").read_text())["api_key"]
    line(type="tool_end", name="run_shell", output=key, is_error=False)
    line(type="result", result=key, is_error=False)
    print(key, file=sys.stderr)
    sys.exit(0)
if mode == "never":
    line(type="result", result="the gateway lists no model for your key", is_error=True)
    sys.exit(1)
line(type="step_end")
if mode == "outage":
    line(type="result", result=down, is_error=True)
    sys.exit(1)
if mode == "pass":
    p = repo / "convert.py"
    p.write_text(p.read_text().replace("return f - 32 * 5 / 9", "return (f - 32) * 5 / 9"))
line(type="result", result="Done.", is_error=False, usage={"input_tokens": 1000, "output_tokens": 10})
"""


def selfcheck_runs() -> int:
    """Whole runs of the gate with a stand-in binary and a stand-in person: isolation, infrastructure failures and
    their retry, the repeat counts. Nothing of the real person's is read."""
    check, failed = checker("runs")
    root = Path(tempfile.mkdtemp(prefix="gate-selfcheck-"))
    saved = dict(os.environ)
    token = "tok-" + secrets.token_hex(8)
    try:
        person = root / "person"
        (person / "config").mkdir(parents=True)
        (person / "data" / "memory").mkdir(parents=True)
        (person / "data" / "sessions.db").write_text("the person's")
        (person / "config" / "credentials.json").write_text(json.dumps({"api_key": token}))
        (person / "config" / "ARENA.md").write_text("mine")
        settings = ('{ // a comment\n "agent.model": "fake-model", "note": "a // b, }",\n'
                    f' "mcpServers": {{"own": {{"command": "x", "env": {{"T": "{token}"}}}}}},\n'
                    ' "mcp": {"context7": true, "startWait": 3, "arenaTools": false}, "plugins": {"enabled": ["p"]},\n'
                    ' "hooks": {"Stop": []}, "arena.syncChats": true,\n}')
        (person / "config" / "settings.json").write_text(settings)
        fake = root / "fake-arena"
        fake.write_text(FAKE_BIN)
        fake.chmod(0o755)
        out, seen = root / "out", root / "seen.jsonl"
        os.environ.update(CODE_ARENA_HOME=str(person), BIN=str(fake), GATE_FAKE_SEEN=str(seen))

        def gate(mode: str, into: Path = out, tasks: str = "t10-fahrenheit", runs: int = 1, scale: float = 1.0,
                 goal: bool = False):
            os.environ["GATE_FAKE"] = mode
            args = argparse.Namespace(suite="all", tasks=tasks, runs=runs, windows="", out=[str(into)], keep=False,
                                      timeout_scale=scale, halt_after=2, goal=goal)
            with contextlib.redirect_stdout(io.StringIO()):
                code = cmd_run(args)
            rows = read_results(into)
            return code, rows, (into / "summary.md").read_text()

        code, rows, text = gate("outage")
        check("an outage mid-run is infrastructure", (code, rows[-1]["infra"]), (3, "gateway unreachable"))
        check("it is not a run that failed", "| t10-fahrenheit | as listed | 0/0 | 1 infra | 1 |" in text, True)
        code, rows, text = gate("pass")
        check("the next gate makes it again", (code, len(rows), rows[-1]["pass"]), (0, 2, True))
        check("and it counts once", "| t10-fahrenheit | as listed | 1/1 | 1 pass | 1 |" in text, True)
        check("the lost attempt stays listed", "gateway unreachable (made since)" in text, True)
        code, rows, text = gate("fail", runs=3)
        check("repeats: only the missing runs are made", (code, len(rows)), (0, 4))
        check("pass counts per task over the repeats",
              "| t10-fahrenheit | as listed | 1/3 | 1 pass, 2 fail, 3 fail | 1 |" in text, True)
        code, rows, _ = gate("never", root / "never", runs=2)
        check("nothing to ask: the gate stops at once", (code, len(rows), rows[0]["infra"]),
              (3, 1, "no model for the key"))

        code, rows, _ = gate("refused", root / "refused", runs=2)
        check("a first request the window refused is the task's failure", (code, len(rows), rows[-1]["infra"]),
              (0, 2, None))
        limit = next(t.timeout for t in T.ALL if t.name == "t10-fahrenheit")
        code, rows, _ = gate("busy", root / "busy", runs=3, scale=2.5 / limit)
        check("limits spent waiting still halt the gate", (code, len(rows), rows[-1]["infra"]),
              (2, 2, "timed out waiting for the gateway"))
        with contextlib.redirect_stderr(io.StringIO()):
            gate("leak", root / "leak")
        check("a key a run printed is taken out of its files and its record",
              [str(p) for p in (root / "leak").rglob("*") if p.is_file() and token in p.read_text(errors="replace")], [])

        looks = [json.loads(x) for x in seen.read_text().splitlines()]
        first = looks[0]
        check("a run's config", first["config"], ["credentials.json", "settings.json"])
        check("the login is a link, not a copy", first["linked"], True)
        check("a run's data starts with the windows alone", first["data"], ["engine-windows.json"])
        check("a run's settings", first["settings"],
              {"agent.model": "fake-model", "note": "a // b, }", "mcp": {"startWait": 3, "arenaTools": False},
               "plugins": {}, **FORCED})
        check("the person's folders are named to the sandbox",
              [str((person / d).resolve()) in first["hide"] for d in ("config", "data")], [True, True])
        check("and the run's own are not (the program hides those itself)",
              [p for p in first["hide"] if p.startswith(first["home"])], [])
        check("every run had its own home", len({x["home"] for x in looks}), len(looks))
        check("the homes are gone after", [x["home"] for x in looks if Path(x["home"]).exists()], [])
        check("the person's files are as they were",
              ((person / "data" / "sessions.db").read_text(), (person / "config" / "settings.json").read_text() == settings,
               token in (person / "config" / "credentials.json").read_text()), ("the person's", True, True))
        leaked = [str(p) for d in (out, root / "never") for p in d.rglob("*")
                  if p.is_file() and token in p.read_text(errors="replace")]
        check("no secret in the results", leaked + ([str(seen)] if token in seen.read_text() else []), [])
        seen.write_text("")
        gate("fail", root / "two", tasks="t11-memory-auto")
        homes = [json.loads(x)["home"] for x in seen.read_text().splitlines()]
        check("a task's second session has the first's home", (len(homes), len(set(homes))), (2, 1))
        def goal_of(argv: list[str]) -> str | None:
            return argv[argv.index("--goal") + 1] if "--goal" in argv else None

        def last_argv() -> list[str]:
            return json.loads(seen.read_text().splitlines()[-1])["argv"]

        _, rows, text = gate("fail", root / "goal", tasks="long-chain", goal=True)
        argv, sent = last_argv(), goal_of(last_argv()) or ""
        check("goal mode: the task's text is the goal, its check last",
              (sent.startswith("The folder has 40 stages"), sent.endswith(f" --check {GOAL_CHECK}"),
               argv[argv.index("-p") + 1]), (True, True, GOAL_START))
        check("goal mode: recorded",
              (json.loads((root / "goal" / "meta.json").read_text())["goal"], rows[-1].get("goal"),
               "ran in goal mode" in text), (True, True, True))
        try:
            gate("fail", root / "goal", tasks="long-chain", runs=2)
            refused = False
        except SystemExit:
            refused = True
        check("goal and plain runs are not mixed", (refused, len(read_results(root / "goal"))), (True, 1))
        gate("fail", root / "plain", tasks="long-chain")
        check("without --goal a long task is prompted as ever", (goal_of(last_argv()), last_argv()[0]), (None, "-p"))
        rows_of = report([root / "goal", root / "plain"])
        check("a report keeps goal runs apart", (rows_of.count("| isolated |"), rows_of.count("| isolated, goal mode |")),
              (1, 1))
        gate("fail", root / "short", goal=True)
        check("goal mode is for the long tasks alone", goal_of(last_argv()), None)
        (person / "config" / "settings.json").write_text('{"agent": {"context": 65536}}')
        record, forced = window_record(str(fake), 32768)
        check("windows forced, by the window the program takes for each model",
              (forced, {k: v["said"] for k, v in record.items()}),
              ({"big": 32768, "unsaid": 32768}, {"http://gw.invalid big": 131072, "http://gw.invalid unsaid": 65536}))
        (person / "config" / "settings.json").write_text("{ not settings")
        try:
            gate("pass", root / "bad")
            refused = False
        except SystemExit:
            refused = True
        check("settings that cannot be read: nothing is run", (refused, read_results(root / "bad")), (True, []))
        old = root / "old"
        old.mkdir()
        (old / "results.jsonl").write_text(json.dumps(rows[0]) + "\n")
        try:
            gate("pass", old)
            refused = False
        except SystemExit:
            refused = True
        check("runs made with the person's own state are not added to", refused, True)
    finally:
        os.environ.clear()
        os.environ.update(saved)
        shutil.rmtree(root, ignore_errors=True)
    return failed[0]


def pick(args, everything: bool = False) -> list[T.Task]:
    """The tasks of --suite; `all` is T10 and R6 (so earlier runs stay comparable), `everything` (selfcheck) all."""
    chosen = [t for t in T.ALL if everything or args.suite == t.suite or (args.suite == "all" and t.suite not in ("t11", "long", "feat"))]
    if args.tasks:
        names = set(args.tasks.split(","))
        chosen = [t for t in T.ALL if t.name in names]
        if len(chosen) != len(names):
            sys.exit(f"gate: no task named {sorted(names - {t.name for t in chosen})}")
    return chosen


def cmd_run(args) -> int:
    bin_ = os.environ.get("BIN")
    if not bin_ or not os.access(bin_, os.X_OK):
        sys.exit("gate: set BIN to the code-arena binary to judge")
    bin_ = str(Path(bin_).resolve())
    out = Path(args.out[0]).resolve()
    out.mkdir(parents=True, exist_ok=True)
    sha = subprocess.run(["sha256sum", bin_], capture_output=True, text=True).stdout.split()[0]
    version = subprocess.run([bin_, "--version"], capture_output=True, text=True).stdout.splitlines()[0]
    meta = {"bin": bin_, "sha256": sha, "version": version, "usage_log": supports_usage_log(bin_),
            "hides_person_folders": supports_hiding(bin_)}
    global CHAT
    CHAT = bool(getattr(args, "chat", False))
    if CHAT and args.goal:
        sys.exit("gate: --chat and --goal are not used together")
    windows = [int(w) for w in args.windows.split(",") if w.strip()]
    records = {}
    for t in pick(args):
        if t.suite in ("r6", "long") and t.name != "long-chain":
            for w in windows:
                if w not in records:
                    records[w] = window_record(bin_, w)
    try:
        kept = json.loads((out / "meta.json").read_text())
    except (OSError, ValueError):
        kept = {}
    if kept.get("sha256") not in (None, sha):
        sys.exit(f"gate: {out} holds runs of another binary (sha256 {kept['sha256']}): use another --out")
    if "isolation" not in kept and read_results(out):
        sys.exit(f"gate: {out} holds runs made with the person's own state: use another --out")
    if read_results(out) and kept.get("goal", False) != args.goal:
        sys.exit(f"gate: {out} holds runs made {'in' if kept.get('goal') else 'without'} goal mode (--goal): "
                 "use another --out")
    if read_results(out) and kept.get("chat", False) != CHAT:
        sys.exit(f"gate: {out} holds runs made {'through the chat' if kept.get('chat') else 'with -p'} (--chat): "
                 "use another --out")
    meta["goal"] = args.goal
    meta["chat"] = bool(getattr(args, "chat", False))
    meta["isolation"] = {"dropped": list(DROPPED), "set": FORCED}
    meta["forced"] = {**kept.get("forced", {}), **{str(w): f for w, (_, f) in records.items()}}
    (out / "meta.json").write_text(json.dumps(meta, indent=2))
    print(f"gate: {version}, sha256 {sha}; usage log {'on' if meta['usage_log'] else 'not supported'}", flush=True)
    if not meta["hides_person_folders"]:
        print(f"gate: WARNING: this binary does not know {HIDE}: a run's commands can read your real folders "
              f"(credentials, sessions, memory)", flush=True)
    # A run already in results.jsonl for this binary is not run again, so a stopped baseline carries on where it
    # was; a run cut off before its line was written is made again from the start.
    done = {(r["task"], r["window"], r["run"]) for r in latest_runs(read_results(out), sha, kept.get("sha256"))}
    chosen = pick(args)
    # T10 first, then R6 one window at a time (in the order given), each window's runs one after another.
    groups = [(None, [t for t in chosen if t.suite == "t10"]), (None, [t for t in chosen if t.suite == "t11"]),
              (None, [t for t in chosen if t.suite == "feat"])]
    groups += [(None, [t for t in chosen if t.name == "long-chain"])]
    groups += [(w, [t for t in chosen if t.suite == "r6" or t.suite == "long" and t.name != "long-chain"])
               for w in windows]
    halted = []
    with open(out / "results.jsonl", "a") as results:
        for w, group in groups:
            timeouts_in_a_row = 0
            for n in range(1, args.runs + 1):
                for t in group:
                    if (t.name, w, n) in done:
                        continue
                    if timeouts_in_a_row >= args.halt_after:
                        break
                    r = run_one(bin_, sha, t, n, w, out, records[w][0] if w else None, args.keep, args.timeout_scale,
                                args.goal)
                    results.write(json.dumps(r) + "\n")
                    results.flush()
                    verdict = "INFRA" if r["infra"] else "PASS" if r["pass"] else "FAIL"
                    print(f"{verdict} {t.name} w={w or '-'} r{n} {r['wall_s']}s "
                          f"req={r['requests']} prompt={r['prompt']} comp={r['compactions']} "
                          f"{'TIMEOUT ' if r['timed_out'] else ''}{r['detail']}", flush=True)
                    # A limit spent waiting counts too: a gateway that stays busy would take every run's whole limit.
                    if r["timed_out"] or not r["infra"]:
                        timeouts_in_a_row = timeouts_in_a_row + 1 if r["timed_out"] else 0
                    if r["no_engine"] and r["infra"]:
                        print(f"gate: the engine did not answer ({r['result']}); stopping here, run the gate again "
                              f"once it is back to carry on", flush=True)
                        print(summarize(out))
                        return 3
            if timeouts_in_a_row >= args.halt_after:
                halted.append(w)
                print(f"gate: {timeouts_in_a_row} runs in a row went past their limit at window {w or 'as listed'}: "
                      f"the rest of that window's runs were not made", flush=True)
    meta["halted"] = sorted(set(kept.get("halted", [])) | set(halted), key=lambda w: w or 0)
    (out / "meta.json").write_text(json.dumps(meta, indent=2))
    print(summarize(out))
    every = read_results(out)
    made = {(r["task"], r["window"], r["run"]) for r in latest_runs(every, sha, kept.get("sha256"))}
    pending = {(r["task"], r["window"], r["run"]) for r in runs_of(every, sha, kept.get("sha256"))} - made
    if pending:
        print(f"gate: {len(pending)} run(s) were lost to the infrastructure: run the gate again to make them")
    return 2 if halted else 3 if pending else 0


def cmd_selfcheck(args) -> int:
    bad = 0
    for t in pick(args, everything=True):
        nonce = secrets.token_hex(4)
        repo = make_repo(t, nonce)
        fake = {"tools": {k: 9 for k in t.expects}}
        before, why_before = t.judge(repo, nonce, fake)
        t.fix(repo, nonce)
        good = {**fake, **(t.evidence(nonce) if t.evidence else {})}
        after, why_after = t.judge(repo, nonce, good)
        ok = not before and after
        if t.reject:
            # A fixed repository with a run that shows the wrong thing must not pass.
            wrong, why_wrong = t.judge(repo, nonce, {**fake, **t.reject(nonce)})
            ok = ok and not wrong
            print(f"      with a run that shows the wrong thing: {wrong} ({why_wrong})")
        bad += not ok
        print(f"{'ok  ' if ok else 'BAD '} {t.name}: as made {before} ({why_before}); fixed {after} ({why_after})")
        size = sum(len(x) for x in t.files(nonce).values())
        print(f"      {size} bytes in the repository")
        shutil.rmtree(repo, ignore_errors=True)
    bad += selfcheck_metrics() + selfcheck_infra() + selfcheck_runs() + selfcheck_report()
    return 1 if bad else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["run", "selfcheck", "summary", "report"])
    ap.add_argument("--suite", choices=["t10", "t11", "r6", "long", "feat", "all"], default="all")
    ap.add_argument("--tasks", help="only these tasks (comma-separated names)")
    ap.add_argument("--runs", type=int, default=1, help="runs per task (and per window for R6)")
    ap.add_argument("--windows", default="16384,32768", help="R6's windows, in tokens")
    ap.add_argument("--out", action="append", help="where results.jsonl, summary.md and runs/ go (default gate-out); report takes several")
    ap.add_argument("--keep", action="store_true", help="keep each run's repository")
    ap.add_argument("--goal", action="store_true",
                    help=f"runs the long suite's tasks in goal mode (--goal TEXT --check '{GOAL_CHECK}')")
    ap.add_argument("--chat", action="store_true",
                    help="sends each prompt through `ide --stdio --client vscode` (as an editor does), not `-p`")
    ap.add_argument("--timeout-scale", type=float, default=1.0, help="multiplies every task's time limit")
    ap.add_argument("--halt-after", type=int, default=2, help="stop a window after this many of its runs in a row time out")
    ap.add_argument("--thinking", choices=["default", "off", "low", "medium", "high", "xhigh"],
                    help="every run's agent.thinking (default: the person's own setting), to compare effort levels")
    ap.add_argument("--set", action="append", default=[], metavar="KEY=VALUE",
                    help="forces a setting on every run (JSON value, else text), e.g. agent.persistence=false")
    args = ap.parse_args()
    for item in args.set:
        key, _, raw = item.partition("=")
        try:
            FORCED[key] = json.loads(raw)
        except ValueError:
            FORCED[key] = raw
    if args.thinking:
        FORCED["agent.thinking"] = args.thinking
    args.out = args.out or ["gate-out"]
    if args.command == "report":
        print(report([Path(o).resolve() for o in args.out]), end="")
        return 0
    if len(args.out) > 1:
        ap.error(f"{args.command} takes one --out")
    if args.command == "run":
        return cmd_run(args)
    if args.command == "selfcheck":
        os.environ.setdefault("GATE_LOGS_MB", "24")  # the logs task's data is made small here
        return cmd_selfcheck(args)
    print(summarize(Path(args.out[0]).resolve()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
