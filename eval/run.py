#!/usr/bin/env python3
"""Code Arena eval runner.

Runs each task of eval/tasks/ (or, with --suite, of eval/suite/) N times with one pinned model, in a Docker container per run, records the agent's
trajectory (`--output stream-json` lines) and its numbers, verifies the result with the task's check command, and
writes results.json. Python 3 standard library only.

The model and its address come from the environment, never from a task:
  EVAL_MODEL     model id (required)
  EVAL_BASE_URL  gateway address, passed to the agent as ARENA_GATEWAY_URL (required)
  EVAL_API_KEY   key for it, passed as ARENA_API_KEY (never written to any output file)
  EVAL_PROJECT   Arena project the runs count for, by its id, passed as ARENA_PROJECT (default eval, which a gateway that
                 is not Arena's does not look at)
  EVAL_IMAGE     container image for the tasks (default python:3.12-slim)
  EVAL_IMAGE_RUST, EVAL_IMAGE_GO, EVAL_IMAGE_TYPESCRIPT, EVAL_IMAGE_PYTHON
                 the image for a task of that language (see IMAGES below)

With --compare A B (two binaries), or --set-a and --set-b (one binary, two sets of settings), each task is done by both,
one after the other, and the two are set side by side (compare.py).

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
import urllib.request

import compare

HERE = os.path.dirname(os.path.abspath(__file__))
IMAGES = {"rust": "rust:1-slim", "go": "golang:1", "typescript": "node:24-slim"}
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


def records(lines):
    """The lines that are JSON objects."""
    for raw in lines:
        try:
            v = json.loads(raw)
        except ValueError:
            continue
        if isinstance(v, dict):
            yield v


def last_result(lines):
    return next((v for v in records(reversed(lines)) if v.get("type") == "result"), None)


def image_of(task, a):
    lang = task.get("lang") or ""
    return os.environ.get(f"EVAL_IMAGE_{lang.upper()}") or IMAGES.get(lang) or a.image


def check_task(task, work, home, a):
    """Whether the check passes in a folder, and all it said: in a container with no network, but for --agent-cmd."""
    command = ["sh", "-c", task["check"]]
    env = None
    if a.agent_cmd:
        env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1"}
    else:
        command = container_cmd(command, work, home, image_of(task, a), None, [], network=False)
    try:
        c = subprocess.run(command, cwd=work if a.agent_cmd else None, env=env, capture_output=True, text=True, timeout=task.get("check_timeout_s", 120))
    except subprocess.TimeoutExpired:
        return False, "the check timed out"
    return c.returncode == 0, c.stdout + c.stderr


def lay_out(task):
    """A copy of a task's files in a new folder."""
    work = tempfile.mkdtemp(prefix="eval-work-")
    files = os.path.join(task["dir"], "files")
    if os.path.isdir(files):
        shutil.copytree(files, work, dirs_exist_ok=True)
    os.chmod(work, 0o777)
    return work


def passed_before(task, a):
    """The tests of a task that pass before any work; asked once."""
    if not task.get("tests"):
        return set()
    if "passed_before" not in task:
        work, home = lay_out(task), tempfile.mkdtemp(prefix="eval-home-")
        task["passed_before"] = compare.passed_tests(check_task(task, work, home, a)[1])
        shutil.rmtree(work, ignore_errors=True)
        shutil.rmtree(home, ignore_errors=True)
    return task["passed_before"]


def put_tests_back(task, work):
    """The tests as the task has them: what was done to them does not count."""
    for path in task.get("keep", []):
        at = work
        # A link, or a file in a folder's place, would have it written somewhere else, or not at all.
        for part in path.split("/"):
            if at != work:
                os.makedirs(at, exist_ok=True)
            at = os.path.join(at, part)
            if os.path.islink(at) or os.path.isfile(at):
                os.unlink(at)
        shutil.rmtree(at, ignore_errors=True)
        shutil.copyfile(os.path.join(task["dir"], "files", *path.split("/")), at)


def run_one(task, n, a, prices, outdir, arm=None):
    """One run of one task. Returns the run's record (no secrets)."""
    arm = arm or {}
    binary = arm.get("binary") or a.binary
    before = passed_before(task, a)
    work = lay_out(task)
    home = tempfile.mkdtemp(prefix="eval-home-")
    if arm.get("settings"):
        os.makedirs(os.path.join(home, "config"))
        with open(os.path.join(home, "config", "settings.json"), "w", encoding="utf-8") as f:
            json.dump(arm["settings"], f, indent=2)
    env = dict(os.environ)
    env.update(
        ARENA_GATEWAY_URL=a.base_url,
        ARENA_MODEL=a.model,
        ARENA_API_KEY=a.api_key or "",
        ARENA_URL=env.get("ARENA_URL", "https://arena.invalid"),
        ARENA_PROJECT=os.environ.get("EVAL_PROJECT") or "eval",
        CODE_ARENA_HOME=home,
    )
    args = agent_args(task, a.model, {"max_turns": a.max_turns, "max_seconds": a.max_seconds}, a.benchmark)
    names = ["ARENA_GATEWAY_URL", "ARENA_MODEL", "ARENA_API_KEY", "ARENA_URL", "ARENA_PROJECT"]
    if a.agent_cmd:  # tests and local debugging: the agent runs on this machine in the task's folder
        cmd = [x.replace("{binary}", binary or "") for x in a.agent_cmd.split()] + args
        env["EVAL_TASK"] = task["id"]  # for a stand-in; an agent in its container is not told
        cwd = work
    else:
        cmd = container_cmd(["code-arena"] + args, work, home, image_of(task, a), binary, names)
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
    put_tests_back(task, work)
    passed, check_out = check_task(task, work, home, a)
    broken = sorted(before - compare.passed_tests(check_out))
    lines = [x for x in out.splitlines() if x.strip()]
    res = last_result(lines) or {}
    key = "-".join(str(x) for x in (task["id"], arm.get("name"), arm.get("window"), n) if x)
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
        "edit_failures": compare.edit_failures(records(lines)),
        "tests_broken": broken,
        **({"arm": arm["name"], "window": arm["window"]} if arm else {}),
        "check_tail": check_out[-2000:] if not passed else "",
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


def pairs_of(words):
    """KEY=VALUE words as settings: a value that is JSON is read so, any other is text."""
    out = {}
    for w in words or []:
        key, eq, value = w.partition("=")
        if not eq or not key:
            raise SystemExit(f"{w}: a setting is KEY=VALUE")
        try:
            out[key] = json.loads(value)
        except ValueError:
            out[key] = value
    return out


def windows_of(text):
    out = []
    for w in (text or "full").split(","):
        w = w.strip()
        if w != "full" and not (w.isascii() and w.isdigit() and int(w) > 0):
            raise SystemExit(f"--windows takes token counts and full, not {w!r}")
        if w not in out:
            out.append(w)
    return out


def arms_of(a):
    """The two arms, or none where nothing is compared: a name, a binary, settings."""
    if not a.compare and not a.set_a and not a.set_b:
        return None
    sets = [pairs_of(a.set_a), pairs_of(a.set_b)]
    binaries = a.compare or [a.binary, a.binary]
    said = [", ".join(f"{k}={json.dumps(v)}" for k, v in s.items()) for s in sets]
    if a.compare:
        said = [" with ".join(x for x in (os.path.basename(b), s) if x) for b, s in zip(binaries, said)]
        if said[0] == said[1]:
            said = list(binaries)
    if said[0] == said[1]:
        raise SystemExit("The two are the same: nothing to compare.")
    return [{"name": n, "says": w or "as it comes", "binary": b, "settings": s} for n, w, b, s in zip("ab", said, binaries, sets)]


def named_window(a):
    """The window the gateway names for the model, when it can be asked: it goes before the setting."""
    try:
        r = urllib.request.Request(a.base_url.rstrip("/") + "/v1/models", headers={"authorization": f"Bearer {a.api_key or ''}"})
        with urllib.request.urlopen(r, timeout=5) as answer:
            for m in json.load(answer)["data"]:
                if m.get("id") == a.model:
                    return m.get("context_length") or m.get("max_model_len")
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        pass
    return None


def run_arms(tasks, arms, a, prices):
    """Every task by both arms at each window, turn about, so that a slow hour falls on both: (runs, why it ended early)."""
    runs, spent = [], 0.0
    for window in windows_of(a.windows):
        size = {} if window == "full" else {"agent.context": int(window)}
        turn = 0
        for task in tasks:
            for n in range(1, a.runs + 1):
                # Only whole pairs: half of one says nothing.
                if a.max_cost_usd is not None and spent >= a.max_cost_usd:
                    return runs, f"cost cap of {a.max_cost_usd} USD reached"
                for arm in arms if turn % 2 == 0 else arms[::-1]:
                    r = run_one(task, n, a, prices, a.out, {**arm, "window": window, "settings": {**arm["settings"], **size}})
                    spent += r["cost_usd"] or 0
                    runs.append(r)
                    print(f"{task['id']} #{n} {arm['name'].upper()} ({window}): {'pass' if r['passed'] else 'fail'} ({r['exit_reason']})", flush=True)
                turn += 1
    return runs, None


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tasks", default=os.path.join(HERE, "tasks"))
    ap.add_argument("--suite", action="store_true", help="the coding tasks of eval/suite, in place of the smoke tasks")
    ap.add_argument("--compare", nargs=2, metavar=("A", "B"), help="two binaries, each doing every task")
    ap.add_argument("--set-a", action="append", metavar="KEY=VALUE", help="a setting for the first arm (again for more)")
    ap.add_argument("--set-b", action="append", metavar="KEY=VALUE", help="a setting for the second arm (again for more)")
    ap.add_argument("--windows", metavar="N,N,full", help="when comparing: at each of these windows, by the setting agent.context")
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

    tasks = load_tasks(os.path.join(HERE, "suite") if a.suite else a.tasks, a.task)
    arms = arms_of(a)
    if a.windows and not arms:
        print("--windows goes with --compare, or with --set-a and --set-b.", file=sys.stderr)
        return 2
    windows_of(a.windows)
    if a.list:
        for t in tasks:
            print(t["id"])
        return 0
    if not a.model or not a.base_url:
        print("EVAL_MODEL and EVAL_BASE_URL must be set: the model is pinned by the environment.", file=sys.stderr)
        return 2
    if not a.agent_cmd and not all(b and os.path.isfile(b) for b in (a.compare or [a.binary])):
        print("--binary PATH (a Linux code-arena) is needed to run in Docker.", file=sys.stderr)
        return 2
    if a.max_cost_usd is not None and not a.prices:
        print("--max-cost-usd needs --prices.", file=sys.stderr)
        return 2
    prices = load_prices(a.prices)
    os.makedirs(a.out, exist_ok=True)
    runs, spent, stopped = [], 0.0, None
    if a.windows and named_window(a):
        print(f"The gateway names a window of {named_window(a)} tokens for {a.model}, which goes before the setting agent.context: the sizes of --windows would change nothing.", file=sys.stderr)
        return 2
    started = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())
    if arms:
        runs, stopped = run_arms(tasks, arms, a, prices)
    for task in [] if arms else tasks:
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
        "summary": None if arms else summarise(runs),
        "runs": runs,
    }
    if arms:
        doc["arms"] = {arm["name"]: {k: arm[k] for k in ("says", "binary", "settings")} for arm in arms}
        doc["comparisons"] = {}
        for w in windows_of(a.windows):
            of = [[r for r in runs if r["window"] == w and r["arm"] == arm["name"]] for arm in arms]
            c = doc["comparisons"][w] = compare.paired(*of)
            print(f"\nWindow: {w}\n{compare.words(c, [arm['says'] for arm in arms])}")
        if stopped:
            print(f"\nEnded early: {stopped}.")
    with open(os.path.join(a.out, "results.json"), "w", encoding="utf-8") as f:
        json.dump(doc, f, indent=2)
        f.write("\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
