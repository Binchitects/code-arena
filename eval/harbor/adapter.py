#!/usr/bin/env python3
"""Runs one task instruction with Code Arena in a Docker container in benchmark mode and writes what a Harbor-style
benchmark asks for: the stream, the exported trajectory (with whole tool outputs), and an ATIF-like document.

    python3 eval/harbor/adapter.py --image IMAGE --binary /path/to/linux/code-arena --instruction TEXT --out DIR \
        [--files DIR] [--network none|bridge] [--max-turns N] [--max-seconds S]

The model and its address come from the environment (ARENA_MODEL, ARENA_GATEWAY_URL, ARENA_API_KEY ...), passed to
the container by name; no value is put on the command line, and the key is replaced in every output file. The image is never pulled (`--pull never`): an image that
is not on this machine is an error. Python 3 standard library only. See eval/README.md.
"""
import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import atif  # noqa: E402

# Passed into the container by name when set here; their values are never written down.
PASS_ENV = ["ARENA_MODEL", "ARENA_GATEWAY_URL", "ARENA_API_KEY", "ARENA_URL", "CODE_ARENA_SEED", "CODE_ARENA_TEMPERATURE"]

# The command inside the container. The instruction is read from the environment, never put into the command line.
INNER = (
    'code-arena -p "$CA_INSTRUCTION" --benchmark --mode yolo --output stream-json ${ARENA_MODEL:+--model "$ARENA_MODEL"} '
    '$CA_LIMITS > /logs/stream.jsonl; rc=$?; '
    "code-arena export --trajectory --out /logs/trajectory.jsonl --spill /logs/spill; exit $rc"
)


def project():
    """The project a run is counted to, as eval/run.py has it: with an ARENA_URL, a session on Arena's models sends
    nothing without one."""
    return os.environ.get("EVAL_PROJECT") or "eval"


def docker_cmd(image, binary, files, logs, home, network, limits):
    cmd = ["docker", "run", "--rm", "--pull", "never", "-u", f"{os.getuid()}:{os.getgid()}", "-w", "/work"]
    cmd += ["-v", f"{files}:/work", "-v", f"{logs}:/logs", "-v", f"{home}:/home-arena"]
    cmd += ["-v", f"{binary}:/usr/local/bin/code-arena:ro", "-e", "CODE_ARENA_HOME=/home-arena", "-e", "HOME=/home-arena"]
    cmd += ["-e", "CODE_ARENA_BENCHMARK=1", "-e", "CA_INSTRUCTION", "-e", "CA_LIMITS=" + limits]
    if network:
        cmd += ["--network", network]
    for n in PASS_ENV:
        if n in os.environ:
            cmd += ["-e", n]
    cmd += ["-e", "ARENA_PROJECT=" + project()]
    return cmd + [image, "sh", "-c", INNER]


SECRET_ENV = ["ARENA_API_KEY"]


def scrub_dir(folder, secrets):
    """Replaces each secret value with [key] in every file under folder (a model may print its environment, and a
    tool's output is kept whole). Returns how many files were changed."""
    secrets = [s.encode() for s in secrets if s]
    changed = 0
    for root, _, names in os.walk(folder):
        for n in names:
            p = os.path.join(root, n)
            with open(p, "rb") as f:
                data = f.read()
            new = data
            for sec in secrets:
                new = new.replace(sec, b"[key]")
            if new != data:
                with open(p, "wb") as f:
                    f.write(new)
                changed += 1
    return changed


def last_result(path):
    last = None
    if os.path.isfile(path):
        with open(path, encoding="utf-8") as f:
            for raw in f:
                try:
                    v = json.loads(raw)
                except ValueError:
                    continue
                if isinstance(v, dict) and v.get("type") == "result":
                    last = v
    return last


def run(args):
    """Returns (exit code of the agent, the ATIF-like document or None, the result line or None)."""
    os.makedirs(args.out, exist_ok=True)
    work = tempfile.mkdtemp(prefix="adapter-work-")
    home = tempfile.mkdtemp(prefix="adapter-home-")
    logs = os.path.abspath(args.out)
    os.chmod(logs, 0o777)
    if args.files:
        shutil.copytree(args.files, work, dirs_exist_ok=True)
    os.chmod(work, 0o777)
    limits = []
    if args.max_turns:
        limits += ["--max-turns", str(args.max_turns)]
    if args.max_seconds:
        limits += ["--max-seconds", str(args.max_seconds)]
    env = dict(os.environ, CA_INSTRUCTION=args.instruction)
    cmd = docker_cmd(args.image, os.path.abspath(args.binary), work, logs, home, args.network, " ".join(limits))
    try:
        p = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=(args.max_seconds or 900) + 120)
        code = p.returncode
        if code not in (0, 3, 4):
            sys.stderr.write(p.stderr[-1000:])
    finally:
        shutil.rmtree(work, ignore_errors=True)
        shutil.rmtree(home, ignore_errors=True)
    scrub_dir(logs, [os.environ.get(n) for n in SECRET_ENV])
    result = last_result(os.path.join(logs, "stream.jsonl"))
    doc = None
    traj = os.path.join(logs, "trajectory.jsonl")
    if os.path.isfile(traj):
        doc = atif.to_atif(atif.read_lines(traj), args.agent_version, extra={"exit_code": code, "result": result})
        with open(os.path.join(logs, "atif.json"), "w", encoding="utf-8") as f:
            json.dump(doc, f, indent=2)
            f.write("\n")
    return code, doc, result


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--image", required=True, help="a Docker image already on this machine (never pulled)")
    ap.add_argument("--binary", required=True, help="a Linux code-arena, mounted read-only into the container")
    ap.add_argument("--instruction", required=True)
    ap.add_argument("--out", required=True, help="folder for stream.jsonl, trajectory.jsonl, spill/ and atif.json")
    ap.add_argument("--files", help="a folder copied into the container's working folder")
    ap.add_argument("--network", help="Docker's --network (none for a dry run; unset: the default)")
    ap.add_argument("--max-turns", type=int)
    ap.add_argument("--max-seconds", type=int)
    ap.add_argument("--agent-version", default="unknown")
    a = ap.parse_args(argv)
    if not os.path.isfile(a.binary):
        print(f"no such binary: {a.binary}", file=sys.stderr)
        return 2
    code, doc, _ = run(a)
    if doc is None:
        print("the run left no trajectory", file=sys.stderr)
        return 1
    for p in atif.problems(doc):
        print("atif: " + p, file=sys.stderr)
    return code


if __name__ == "__main__":
    sys.exit(main())
