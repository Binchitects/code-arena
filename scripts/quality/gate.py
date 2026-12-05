#!/usr/bin/env python3
"""The quality gate: runs T10 and R6 against a built `code-arena`, as the person's own setup runs it.

    BIN=/path/to/code-arena python3 scripts/quality/gate.py run [--suite t10|r6|all] [--runs N] \
        [--windows 16384,32768] [--tasks NAME,...] [--out DIR]
    python3 scripts/quality/gate.py selfcheck      # offline: each judge fails as made, passes once fixed
    python3 scripts/quality/gate.py summary --out DIR

It builds nothing. Each run gets its repository fresh in a temp folder and runs
`$BIN -p <task> --mode yolo --output stream-json -C <repo>` with the person's normal Code Arena home (their login,
their default model), with a time limit, then judges the repository. One JSON line per run goes to
OUT/results.jsonl, and OUT/summary.md has the table.

R6's windows. At ca-cli 0.8.0 `agent.context` is only used when the gateway lists no window for the model
(`window_for` in crates/ca-cli/src/session.rs), and it is a user-scope setting a project cannot set. So a window is
forced through the engine-window record Code Arena keeps in its data folder (`engine-windows.json`: "the engine holds
N tokens, not what the gateway says"): the gate makes a temp data folder whose entries link to the person's own, but
for that one file, which it writes for every model the gateway lists, and points XDG_DATA_HOME at it. The person's
files are not changed; their settings and login (the config folder) are used as they are.

Requests, tokens and compactions come from the stream: `step_end` lines (one per main request; summary requests are
not among them), the `result` line's usage (the main requests'; a sub-agent's own requests are not in it), and the
notices ("Compacting…" per compaction, "Cleared earlier tool results…" per clearing). With CODE_ARENA_USAGE_LOG (set
on every run) a binary that supports it also writes one line per request, and those are summed too.
"""

from __future__ import annotations

import argparse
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
    return repo


# ------------------------------------------------------------------------------------------------ the window lever

def data_dir() -> Path:
    base = os.environ.get("XDG_DATA_HOME") or str(Path.home() / ".local" / "share")
    return Path(base) / "code-arena"


def gateway_base(bin_: str) -> str:
    """The gateway's address as `code-arena doctor` says it (no key is in that line)."""
    if os.environ.get("GATE_GATEWAY"):
        return os.environ["GATE_GATEWAY"].rstrip("/")
    out = subprocess.run([bin_, "doctor"], capture_output=True, text=True, timeout=120).stdout
    m = re.search(r"^\s*gateway\s+(\S+)", out, re.M)
    if not m:
        sys.exit("gate: `code-arena doctor` names no gateway, so no window can be forced (set GATE_GATEWAY)")
    g = m.group(1).rstrip("/")
    return g[:-3] if g.endswith("/v1") else g


def listed_models(bin_: str) -> list[tuple[str, int | None]]:
    out = subprocess.run([bin_, "models"], capture_output=True, text=True, timeout=120).stdout
    models = []
    for line in out.splitlines():
        m = re.match(r"^(\S+)\s+(?:([\d,]+) tokens|its window not said)", line)
        if m:
            models.append((m.group(1), int(m.group(2).replace(",", "")) if m.group(2) else None))
    if not models:
        sys.exit("gate: `code-arena models` lists no model")
    return models


def window_overlay(root: Path, bin_: str, window: int) -> tuple[Path, dict]:
    """A data folder (its parent is the XDG_DATA_HOME to set) that says the engine holds `window` tokens."""
    if os.environ.get("CODE_ARENA_HOME"):
        sys.exit("gate: CODE_ARENA_HOME is set; the window lever works on the system's folders only")
    real = data_dir()
    home = root / f"data-w{window}"
    folder = home / "code-arena"
    if folder.exists():
        shutil.rmtree(home)
    folder.mkdir(parents=True)
    for entry in real.iterdir() if real.is_dir() else []:
        if entry.name != "engine-windows.json":
            (folder / entry.name).symlink_to(entry)
    record: dict = {}
    try:
        record = json.loads((real / "engine-windows.json").read_text())
    except (OSError, ValueError):
        pass
    base = gateway_base(bin_)
    forced = {}
    for model, said in listed_models(bin_):
        said = said or 32768  # no window listed: the fallback (agent.context unset)
        if window < said:
            record[f"{base} {model}"] = {"said": said, "holds": window}
            forced[model] = window
    (folder / "engine-windows.json").write_text(json.dumps(record, indent=2))
    return home, forced


# ------------------------------------------------------------------------------------------------------ one run

def supports_usage_log(bin_: str) -> bool:
    with open(bin_, "rb") as f:
        return b"CODE_ARENA_USAGE_LOG" in f.read()


def parse_stream(path: Path) -> dict:
    r = {"model": None, "edition": None, "requests": 0, "compactions": 0, "clearings": 0, "compact_noop": 0,
         "tools": {}, "run_code": [], "session": None, "result": None, "is_error": None, "prompt": None, "cached": None, "completion": None}
    for line in path.read_text(errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        t = v.get("type")
        if t == "start":
            r["model"], r["edition"], r["session"] = v.get("model"), v.get("edition"), v.get("session")
        elif t == "step_end":
            r["requests"] += 1
        elif t == "notice":
            text = v.get("text", "")
            if text.startswith("Compacting"):
                r["compactions"] += 1
            elif text.startswith("Cleared earlier tool results"):
                r["clearings"] += 1
            elif text.startswith("Nothing older to summarize") or text.startswith("The conversation could not be"):
                r["compact_noop"] += 1
        elif t == "tool_start":
            r["tools"][v.get("name")] = r["tools"].get(v.get("name"), 0) + 1
            if v.get("name") == "run_code":
                r["run_code"].append((v.get("subject") or "")[:200])
        elif t == "result":
            u = v.get("usage") or {}
            r["result"] = (v.get("result") or "")[:300]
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
    return out


def run_one(bin_: str, sha: str, task: T.Task, n: int, window: int | None, out: Path, data_home: Path | None,
            keep: bool, timeout_scale: float) -> dict:
    nonce = secrets.token_hex(4)
    label = f"{task.name}" + (f"-w{window}" if window else "") + f"-r{n}"
    run_dir = out / "runs" / label
    if run_dir.exists():
        shutil.rmtree(run_dir)
    run_dir.mkdir(parents=True)
    repo = make_repo(task, nonce)
    env = dict(os.environ)
    env["CODE_ARENA_USAGE_LOG"] = str(run_dir / "usage.jsonl")
    if data_home:
        env["XDG_DATA_HOME"] = str(data_home)
    limit = int(task.timeout * timeout_scale)
    cmd = [bin_, "-p", task.prompt(nonce), "--mode", "yolo", "--output", "stream-json", "-C", str(repo)]
    started = time.monotonic()
    with open(run_dir / "stream.jsonl", "wb") as so, open(run_dir / "stderr.txt", "wb") as se:
        p = subprocess.Popen(cmd, stdout=so, stderr=se, stdin=subprocess.DEVNULL, env=env, start_new_session=True)
        timed_out = False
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
    wall = round(time.monotonic() - started, 1)
    s = parse_stream(run_dir / "stream.jsonl")
    record = {"task": task.name, "suite": task.suite, "window": window, "run": n, "sha256": sha, "nonce": nonce}
    passed, detail = task.judge(repo, nonce, s)
    record.update({
        # `judged`: the repository's state alone; `pass` also needs the run to have ended within its limit.
        "pass": bool(passed) and not timed_out, "judged": bool(passed), "detail": detail, "exit": code, "timed_out": timed_out,
        "limit_s": limit, "wall_s": wall, **s,
    })
    u = parse_usage_log(run_dir / "usage.jsonl")
    record["usage_log"] = u is not None
    if u:
        record.update(u)
    # No request answered and the turn ended on an error: the engine was not there (the gateway down, or listing no
    # model). Such a run is kept in results.jsonl for the record, but it is no run of the task: not counted, and
    # made again on the next run of the gate.
    record["no_engine"] = bool(s["is_error"]) and s["requests"] == 0 and not (u or {}).get("log_requests")
    (run_dir / "judge.txt").write_text(f"{'PASS' if record['pass'] else 'FAIL'}: {detail}\n")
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


def latest_runs(rows: list[dict], sha: str | None, legacy: str | None) -> list[dict]:
    """One row per (task, window, run), the last written, of the binary SHA only. A row with no sha256 (written
    before the field was) belongs to LEGACY, the binary meta.json named before this run: an OUT holds one binary."""
    last: dict[tuple, dict] = {}
    for r in rows:
        if sha is not None and r.get("sha256", legacy) == sha and not r.get("no_engine"):
            last[(r["task"], r["window"], r["run"])] = r
    return list(last.values())


def summarize(out: Path) -> str:
    meta = {}
    if (out / "meta.json").exists():
        meta = json.loads((out / "meta.json").read_text())
    rows = latest_runs(read_results(out), meta.get("sha256"), meta.get("sha256"))
    logged = any(r.get("usage_log") for r in rows)
    groups: dict[tuple, list] = {}
    for r in rows:
        groups.setdefault((r["suite"], r["task"], r["window"]), []).append(r)
    lines = []
    if meta:
        lines.append(f"Binary `{meta.get('bin')}` sha256 `{meta.get('sha256')}`; usage log "
                     f"{'supported' if meta.get('usage_log') else 'not supported by this binary'}.\n")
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
    for (suite, window), (p, n, pr, ca, co, comp) in sorted(totals.items(), key=lambda kv: (kv[0][0], kv[0][1] or 0)):
        line = f"- {suite.upper()}{f' at {window}' if window else ''}: {p}/{n} passed"
        if logged:
            share = f" ({ca * 100 / pr:.1f}% cached)" if pr else ""
            line += (f"; {pr:,} prompt tokens{share}, {co:,} completion, {comp} compactions, over {n} runs "
                     f"(the usage log)")
        lines.append(line)
    text = "\n".join(lines) + "\n"
    (out / "summary.md").write_text(text)
    return text


# ------------------------------------------------------------------------------------------------------ commands

def pick(args) -> list[T.Task]:
    chosen = [t for t in T.ALL if args.suite in ("all", t.suite)]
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
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    sha = subprocess.run(["sha256sum", bin_], capture_output=True, text=True).stdout.split()[0]
    version = subprocess.run([bin_, "--version"], capture_output=True, text=True).stdout.splitlines()[0]
    meta = {"bin": bin_, "sha256": sha, "version": version, "usage_log": supports_usage_log(bin_)}
    windows = [int(w) for w in args.windows.split(",") if w.strip()]
    overlays = {}
    for t in pick(args):
        if t.suite == "r6":
            for w in windows:
                if w not in overlays:
                    overlays[w] = window_overlay(out, bin_, w)
    try:
        kept = json.loads((out / "meta.json").read_text())
    except (OSError, ValueError):
        kept = {}
    if kept.get("sha256") not in (None, sha):
        sys.exit(f"gate: {out} holds runs of another binary (sha256 {kept['sha256']}): use another --out")
    meta["forced"] = {**kept.get("forced", {}), **{str(w): f for w, (_, f) in overlays.items()}}
    (out / "meta.json").write_text(json.dumps(meta, indent=2))
    print(f"gate: {version}, sha256 {sha}; usage log {'on' if meta['usage_log'] else 'not supported'}", flush=True)
    # A run already in results.jsonl for this binary is not run again, so a stopped baseline carries on where it
    # was; a run cut off before its line was written is made again from the start.
    done = {(r["task"], r["window"], r["run"]) for r in latest_runs(read_results(out), sha, kept.get("sha256"))}
    chosen = pick(args)
    # T10 first, then R6 one window at a time (in the order given), each window's runs one after another.
    groups = [(None, [t for t in chosen if t.suite == "t10"])]
    groups += [(w, [t for t in chosen if t.suite == "r6"]) for w in windows]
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
                    data_home = overlays[w][0] if w else None
                    r = run_one(bin_, sha, t, n, w, out, data_home, args.keep, args.timeout_scale)
                    results.write(json.dumps(r) + "\n")
                    results.flush()
                    print(f"{'PASS' if r['pass'] else 'FAIL'} {t.name} w={w or '-'} r{n} {r['wall_s']}s "
                          f"req={r['requests']} prompt={r['prompt']} comp={r['compactions']} "
                          f"{'TIMEOUT ' if r['timed_out'] else ''}{r['detail']}", flush=True)
                    timeouts_in_a_row = timeouts_in_a_row + 1 if r["timed_out"] else 0
                    if r["no_engine"]:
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
    return 2 if halted else 0


def cmd_selfcheck(args) -> int:
    bad = 0
    for t in pick(args):
        nonce = secrets.token_hex(4)
        repo = make_repo(t, nonce)
        fake = {"tools": {k: 9 for k in t.expects}}
        before, why_before = t.judge(repo, nonce, fake)
        t.fix(repo, nonce)
        after, why_after = t.judge(repo, nonce, fake)
        ok = not before and after
        bad += not ok
        print(f"{'ok  ' if ok else 'BAD '} {t.name}: as made {before} ({why_before}); fixed {after} ({why_after})")
        size = sum(len(x) for x in t.files(nonce).values())
        print(f"      {size} bytes in the repository")
        shutil.rmtree(repo, ignore_errors=True)
    return 1 if bad else 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("command", choices=["run", "selfcheck", "summary"])
    ap.add_argument("--suite", choices=["t10", "r6", "all"], default="all")
    ap.add_argument("--tasks", help="only these tasks (comma-separated names)")
    ap.add_argument("--runs", type=int, default=1, help="runs per task (and per window for R6)")
    ap.add_argument("--windows", default="16384,32768", help="R6's windows, in tokens")
    ap.add_argument("--out", default="gate-out", help="where results.jsonl, summary.md and runs/ go")
    ap.add_argument("--keep", action="store_true", help="keep each run's repository")
    ap.add_argument("--timeout-scale", type=float, default=1.0, help="multiplies every task's time limit")
    ap.add_argument("--halt-after", type=int, default=2, help="stop a window after this many of its runs in a row time out")
    args = ap.parse_args()
    if args.command == "run":
        return cmd_run(args)
    if args.command == "selfcheck":
        return cmd_selfcheck(args)
    print(summarize(Path(args.out).resolve()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
