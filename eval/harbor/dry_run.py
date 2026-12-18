#!/usr/bin/env python3
"""A dry run of the adapter on this machine: a stand-in program (fake-code-arena.sh, no model, no network) is run by
the adapter in a container made from an image that is ALREADY here, and its trajectory is converted and checked.
Nothing is pulled or downloaded. This proves the adapter's plumbing (mounts, environment, export, conversion); it
says nothing about how well Code Arena does a task.

    python3 eval/harbor/dry_run.py [--image alpine:3]

With no image given, the first of alpine:3, alpine:latest, busybox found by `docker images` is used. Exit 0: it
worked; 2: no usable image (nothing was run); 1: a check failed.
"""
import argparse
import json
import os
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import adapter  # noqa: E402
import atif  # noqa: E402

PREFERRED = ["alpine:3", "alpine:latest", "busybox:latest", "busybox"]


def local_images():
    p = subprocess.run(["docker", "images", "--format", "{{.Repository}}:{{.Tag}}"], capture_output=True, text=True)
    return set(p.stdout.split()) if p.returncode == 0 else set()


def dry_run(image, out):
    """Returns a list of what failed (empty: all as expected)."""
    args = argparse.Namespace(
        image=image, binary=os.path.join(HERE, "fake-code-arena.sh"), instruction="make hello.txt", out=out, files=None,
        network="none", max_turns=3, max_seconds=60, agent_version="dry-run",
    )
    code, doc, result = adapter.run(args)
    bad = []
    if code != 0:
        bad.append(f"the agent exited {code}")
    if not result or result.get("exit_reason") != "completed":
        bad.append("no completed result line in stream.jsonl")
    if doc is None:
        return bad + ["no trajectory was exported"]
    bad += atif.problems(doc)
    if len(doc["steps"]) != 3 or doc["steps"][1].get("observation", {}).get("results", [{}])[0].get("source_call_id") != "c1":
        bad.append("the tool result is not the observation of the step that called it")
    spilled = os.path.join(out, "spill", "fake-r1.txt")
    if not os.path.isfile(spilled):
        bad.append("the spill folder did not come out of the container")
    return bad


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--image")
    ap.add_argument("--out", help="keep the outputs here (default: a temporary folder)")
    a = ap.parse_args(argv)
    have = local_images()
    image = a.image or next((i for i in PREFERRED if i in have), None)
    if not image or image not in have:
        print("no image already on this machine to use (nothing was pulled): the dry run was not made", file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory(prefix="adapter-dry-") as tmp:
        out = a.out or tmp
        bad = dry_run(image, out)
        print(json.dumps({"image": image, "ok": not bad, "problems": bad}))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
