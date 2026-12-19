#!/usr/bin/env python3
"""Code Arena eval runner (scaffolding).

Runs each task of eval/tasks/ N times with one pinned model, in a Docker container per run, records the agent's
trajectory (`--output stream-json` lines) and its numbers, verifies the result with the task's check command, and
writes results.json. Python 3 standard library only.

The model and its address come from the environment, never from a task:
  EVAL_MODEL     model id (required)
  EVAL_BASE_URL  gateway address, passed to the agent as ARENA_GATEWAY_URL (required)
  EVAL_API_KEY   key for it, passed as ARENA_API_KEY (never written to any output file)
  EVAL_IMAGE     container image for the tasks (default python:3.12-slim)

See eval/README.md.
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
SCHEMA = 1
EXIT_REASONS = {0: "completed", 1: "error", 3: "needs_decision", 4: "limit", 5: "unfinished"}


def load_tasks(root, only):
    tasks = []
    for name in sorted(os.listdir(root)):
        path = os.path.join(root, name, "task.json")
        if not os.path.isfile(path):
            continue
        with open(path, encoding="utf-8") as f:
            t = json.load(f)
        for key in ("id", "instruction", "check"):
            if key not in t:
                raise SystemExit(f"{path}: missing '{key}'")
        t["dir"] = os.path.join(root, name)
        if not only or t["id"] in only:
            tasks.append(t)
    missing = set(only or []) - {t["id"] for t in tasks}
    if missing:
        raise SystemExit("no such task: " + ", ".join(sorted(missing)))
    return tasks


def load_prices(path):
    """{model: {"input": usd per million, "output": usd per million}}; none given means no cost is claimed."""
    if not path:
        return {}
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def cost_usd(prices, model, usage):
    p = prices.get(model)
    if not p or not usage:
        return None
    return round(
        (usage.get("input_tokens", 0) * p["input"] + usage.get("output_tokens", 0) * p["output"]) / 1e6, 6
    )


def agent_args(task, model, limits, benchmark=False):
    a = ["-p", task["instruction"], "--mode", "yolo", "--output", "stream-json", "--model", model]
    if benchmark:
        a.append("--benchmark")
    turns = limits.get("max_turns") or task.get("max_turns")
    if turns:
        a += ["--max-turns", str(turns)]
    secs = limits.get("max_seconds") or task.get("timeout_s")
    if secs:
        a += ["--max-seconds", str(secs)]
    return a


def container_cmd(args, work, home, image, binary, env_names, network=True):
    cmd = ["docker", "run", "--rm", "-u", f"{os.getuid()}:{os.getgid()}", "-v", f"{work}:/work", "-w", "/work"]
    if not network:
        cmd += ["--network", "none"]
    if binary:
        cmd += ["-v", f"{binary}:/usr/local/bin/code-arena:ro"]
    cmd += ["-v", f"{home}:/home-arena", "-e", "CODE_ARENA_HOME=/home-arena", "-e", "HOME=/home-arena"]
    for n in env_names:
        cmd += ["-e", n]  # by name: the value is taken from the environment, not put in the command line
    return cmd + [image] + args


def last_result(lines):
    for raw in reversed(lines):
        try:
            v = json.loads(raw)
        except ValueError:
            continue
        if isinstance(v, dict) and v.get("type") == "result":
            return v
    return None


def run_one(task, n, a, prices, outdir):
    """One run of one task. Returns the run's record (no secrets)."""
    work = tempfile.mkdtemp(prefix="eval-work-")
    home = tempfile.mkdtemp(prefix="eval-home-")
    files = os.path.join(task["dir"], "files")
    if os.path.isdir(files):
        shutil.copytree(files, work, dirs_exist_ok=True)
    os.chmod(work, 0o777)
    env = dict(os.environ)
    env.update(
        ARENA_GATEWAY_URL=a.base_url,
        ARENA_MODEL=a.model,
        ARENA_API_KEY=a.api_key or "",
        ARENA_URL=env.get("ARENA_URL", "https://arena.invalid"),
        CODE_ARENA_HOME=home,
    )
    args = agent_args(task, a.model, {"max_turns": a.max_turns, "max_seconds": a.max_seconds}, a.benchmark)
    names = ["ARENA_GATEWAY_URL", "ARENA_MODEL", "ARENA_API_KEY", "ARENA_URL"]
    if a.agent_cmd:  # tests and local debugging: the agent runs on this machine in the task's folder
        cmd = a.agent_cmd.split() + args
        check = ["sh", "-c", task["check"]]
        cwd = work
    else:
        cmd = container_cmd(["code-arena"] + args, work, home, a.image, a.binary, names)
        check = container_cmd(["sh", "-c", task["check"]], work, home, a.image, None, [], network=False)
        cwd = None
    limit = (a.max_seconds or task.get("timeout_s") or 600) + 60
    t0 = time.monotonic()
    timed_out = False
    try:
        p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=limit)
        code, out, err = p.returncode, p.stdout, p.stderr
    except subprocess.TimeoutExpired as e:
        timed_out, code = True, 124
        out = (e.stdout or b"").decode() if isinstance(e.stdout, bytes) else (e.stdout or "")
        err = ""
    wall = time.monotonic() - t0
    try:
        c = subprocess.run(check, cwd=cwd, capture_output=True, text=True, timeout=120)
        passed, check_out = c.returncode == 0, (c.stdout + c.stderr)[-2000:]
    except subprocess.TimeoutExpired:
        passed, check_out = False, "the check timed out"
    lines = [x for x in out.splitlines() if x.strip()]
    res = last_result(lines) or {}
    key = f"{task['id']}-{n}"
    traj = os.path.join(outdir, "trajectories", key + ".jsonl")
    os.makedirs(os.path.dirname(traj), exist_ok=True)
    with open(traj, "w", encoding="utf-8") as f:
        f.write("\n".join(scrub(lines, a.api_key)) + ("\n" if lines else ""))
    shutil.rmtree(work, ignore_errors=True)
    shutil.rmtree(home, ignore_errors=True)
    usage = res.get("usage") or {}
    return {
        "task": task["id"],
        "run": n,
        "passed": bool(passed) and not timed_out,
        "exit_code": code,
        "exit_reason": res.get("exit_reason") or ("timeout" if timed_out else EXIT_REASONS.get(code, "error")),
        "steps": res.get("steps"),
        "tool_calls": res.get("tool_calls"),
        "input_tokens": usage.get("input_tokens"),
        "cached_tokens": usage.get("cached_tokens"),
        "output_tokens": usage.get("output_tokens"),
        "agent_ms": res.get("duration_ms"),
        "wall_ms": round(wall * 1000),
        "cost_usd": cost_usd(prices, a.model, usage),
        "trajectory": os.path.relpath(traj, outdir),
        "check_tail": check_out if not passed else "",
        "stderr_tail": err[-500:] if not passed else "",
    }


def scrub(lines, key):
    if not key:
        return lines
    return [x.replace(key, "[key]") for x in lines]


def summarise(runs):
    n = len(runs)
    ok = sum(1 for r in runs if r["passed"])

    def med(k):
        v = [r[k] for r in runs if r.get(k) is not None]
        return statistics.median(v) if v else None

    costs = [r["cost_usd"] for r in runs if r["cost_usd"] is not None]
    return {
        "runs": n,
        "passed": ok,
        "pass_rate": round(ok / n, 4) if n else None,
        "median_wall_ms": med("wall_ms"),
        "median_steps": med("steps"),
        "median_output_tokens": med("output_tokens"),
        "total_input_tokens": sum(r["input_tokens"] or 0 for r in runs),
        "total_output_tokens": sum(r["output_tokens"] or 0 for r in runs),
        "total_cost_usd": round(sum(costs), 6) if costs else None,
    }


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tasks", default=os.path.join(HERE, "tasks"))
    ap.add_argument("--task", action="append", help="run only this task id (again for more)")
    ap.add_argument("--runs", type=int, default=1)
    ap.add_argument("--out", default="eval-out")
    ap.add_argument("--binary", help="path to a code-arena binary for Linux, mounted into each container")
    ap.add_argument("--prices", help="JSON {model: {input, output}} in USD per million tokens; none: no cost claimed")
    ap.add_argument("--max-turns", type=int, help="override the tasks' request limit")
    ap.add_argument("--max-seconds", type=int, help="override the tasks' time limit")
    ap.add_argument("--max-cost-usd", type=float, help="stop starting runs once the suite has cost this (needs --prices)")
    ap.add_argument("--agent-cmd", help="run this command on this machine instead of Docker (tests, debugging)")
    ap.add_argument("--benchmark", action="store_true", help="run the agent in benchmark mode (see docs/benchmarks.md)")
    ap.add_argument("--list", action="store_true", help="list the tasks and exit")
    a = ap.parse_args(argv)
    a.model = os.environ.get("EVAL_MODEL")
    a.base_url = os.environ.get("EVAL_BASE_URL")
    a.api_key = os.environ.get("EVAL_API_KEY")
    a.image = os.environ.get("EVAL_IMAGE", "python:3.12-slim")

    tasks = load_tasks(a.tasks, a.task)
    if a.list:
        for t in tasks:
            print(t["id"])
        return 0
    if not a.model or not a.base_url:
        print("EVAL_MODEL and EVAL_BASE_URL must be set: the model is pinned by the environment.", file=sys.stderr)
        return 2
    if not a.agent_cmd and not (a.binary and os.path.isfile(a.binary)):
        print("--binary PATH (a Linux code-arena) is needed to run in Docker.", file=sys.stderr)
        return 2
    if a.max_cost_usd is not None and not a.prices:
        print("--max-cost-usd needs --prices.", file=sys.stderr)
        return 2
    prices = load_prices(a.prices)
    os.makedirs(a.out, exist_ok=True)
    runs, spent, stopped = [], 0.0, None
    started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    for task in tasks:
        for n in range(1, a.runs + 1):
            if a.max_cost_usd is not None and spent >= a.max_cost_usd:
                stopped = f"cost cap of {a.max_cost_usd} USD reached"
                break
            r = run_one(task, n, a, prices, a.out)
            spent += r["cost_usd"] or 0
            runs.append(r)
            print(f"{task['id']} #{n}: {'pass' if r['passed'] else 'fail'} ({r['exit_reason']})", flush=True)
        if stopped:
            break
    doc = {
        "schema": SCHEMA,
        "started": started,
        "model": a.model,
        "base_url": a.base_url,
        "image": None if a.agent_cmd else a.image,
        "runs_per_task": a.runs,
        "stopped": stopped,
        "summary": summarise(runs),
        "runs": runs,
    }
    with open(os.path.join(a.out, "results.json"), "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=2)
        f.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
