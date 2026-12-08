#!/usr/bin/env python3
"""Where a usage log's time and re-read prompt tokens went: `python3 usage_report.py USAGE.jsonl [...]`.

Reads the log a run writes when CODE_ARENA_USAGE_LOG names a file (a line per request: counts and times, no words),
prints a line per request and the totals, and flags the requests whose prompt the engine had to read again although
the conversation had been there before. A log written before lines carried times and labels is read too: its times
show as `-`, and its conversations are told apart by the system prompt's size alone."""

from __future__ import annotations

import json
import sys
from pathlib import Path

# A re-read under this many tokens is not worth a flag.
SMALL_REREAD = 2000
# Cold: at most this share of the prompt came from the cache.
COLD_SHARE = 0.10
# Fell back: less than this share of the conversation's previous prompt came from the cache.
FELL_SHARE = 0.80
# The requests that carry a conversation on, and so are classified: by `what`, and in an old log by `purpose`.
CONVERSATION = ("turn", "wrapup", "summary")
OLD_CONVERSATION = ("main", "summary")


def read_lines(path: Path) -> list[dict]:
    out = []
    for line in path.read_text(errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        if isinstance(v, dict):
            out.append(v)
    return out


def classify(lines: list[dict]) -> list[dict]:
    """One row per line: what it was, its counts and times, and its flag (`first`, `cold`, `fell back` or none)."""
    previous: dict[tuple, dict] = {}
    rows = []
    for index, v in enumerate(lines, 1):
        old = "what" not in v
        what = v.get("purpose") if old else v.get("what")
        prompt, cached = int(v.get("prompt") or 0), v.get("cached")
        row = {"index": index, "what": what or v.get("purpose") or "-",
               "agent": v.get("agent"), "sort": "-" if old else ("sub-agent" if v.get("agent") else "session"),
               "prompt": prompt, "cached": cached,
               "reread": None if cached is None else max(prompt - int(cached), 0),
               "completion": int(v.get("completion") or 0), "thought_chars": v.get("thought_chars"),
               "ms": v.get("ms"), "first_ms": v.get("first_ms"), "waited_ms": v.get("waited_ms"),
               "flag": "", "cause": ""}
        rows.append(row)
        if what not in (OLD_CONVERSATION if old else CONVERSATION):
            continue
        lane = (v.get("system_bytes"),) if old else (v.get("session"), v.get("agent"))
        before = previous.get(lane)
        previous[lane] = v
        if cached is None or row["reread"] < SMALL_REREAD:
            continue
        if before is None:
            row["flag"] = "first"
        elif cached <= COLD_SHARE * prompt:
            row["flag"] = "cold"
            if v.get("purpose") == "summary" and what != "wrapup":
                row["cause"] = "summary request"
            elif v.get("tools_bytes") != before.get("tools_bytes"):
                row["cause"] = "tools changed"
            elif v.get("system_bytes") != before.get("system_bytes"):
                row["cause"] = "system changed"
            elif v.get("think") != before.get("think"):
                row["cause"] = "thinking changed"
            else:
                row["cause"] = "unexplained"
        elif cached < FELL_SHARE * int(before.get("prompt") or 0):
            row["flag"] = "fell back"
            summed = before.get("purpose") == "summary" and before.get("what") != "wrapup"
            row["cause"] = "after summary" if summed else "history rewritten"
    return rows


# The sums kept by `what` and by whose it was; all plain numbers, so that they go into the gate's results as they are.
SUMS = ("requests", "prompt", "reread", "completion", "timed", "ms", "write_ms", "write_completion", "first_ms",
        "first_reread", "thought_lines", "thought_chars")


def by_what(rows: list[dict]) -> dict:
    """Sums by `what|session or sub-agent`."""
    out: dict[str, dict] = {}
    for r in rows:
        s = out.setdefault(f"{r['what']}|{r['sort']}", dict.fromkeys(SUMS, 0))
        s["requests"] += 1
        s["prompt"] += r["prompt"]
        s["reread"] += r["reread"] or 0
        s["completion"] += r["completion"]
        if r["thought_chars"] is not None:
            s["thought_lines"] += 1
            s["thought_chars"] += r["thought_chars"]
        if r["ms"] is not None:
            s["timed"] += 1
            s["ms"] += r["ms"]
        if r["ms"] is not None and r["first_ms"] is not None:
            s["write_ms"] += r["ms"] - r["first_ms"]
            s["write_completion"] += r["completion"]
        if r["first_ms"] is not None and r["reread"] is not None:
            s["first_ms"] += r["first_ms"]
            s["first_reread"] += r["reread"]
    return out


def add(into: dict, more: dict) -> None:
    for key, sums in more.items():
        s = into.setdefault(key, dict.fromkeys(SUMS, 0))
        for k in SUMS:
            s[k] += sums.get(k, 0)


def rate(count: int, ms: int) -> str:
    return f"{count * 1000 / ms:.1f}" if ms > 0 else "-"


def what_table(totals: dict) -> list[str]:
    """The totals by `what` as a markdown table."""
    lines = ["| what | whose | requests | prompt tok | re-read tok | completion tok | thought chars | request s "
             "| completion tok/s | re-read tok/s |", "|---|---|---|---|---|---|---|---|---|---|"]
    for key, s in sorted(totals.items()):
        what, sort = key.split("|", 1)
        lines.append(f"| {what} | {sort} | {s['requests']} | {s['prompt']:,} | {s['reread']:,} | {s['completion']:,} "
                     f"| {format(s['thought_chars'], ',') if s['thought_lines'] else '-'} "
                     f"| {format(s['ms'] / 1000, '.0f') if s['timed'] else '-'} "
                     f"| {rate(s['write_completion'], s['write_ms'])} | {rate(s['first_reread'], s['first_ms'])} |")
    return lines


def secs(ms) -> str:
    return "-" if ms is None else f"{ms / 1000:.1f}"


def report(path: Path) -> str:
    rows = classify(read_lines(path))

    def shown(v) -> str:
        return "-" if v is None else str(v)
    out = [f"{path}: {len(rows)} requests",
           f"{'#':>4} {'what':<14} {'agent':<18} {'prompt':>8} {'cached':>8} {'re-read':>8} {'compl.':>7} "
           f"{'thought':>8} {'seconds':>8}  flag"]
    for r in rows:
        flag = r["flag"] + (f": {r['cause']}" if r["cause"] else "")
        out.append(f"{r['index']:>4} {r['what']:<14} {r['agent'] or '-':<18} {r['prompt']:>8} {shown(r['cached']):>8} "
                   f"{shown(r['reread']):>8} {r['completion']:>7} {shown(r['thought_chars']):>8} "
                   f"{secs(r['ms']):>8}  {flag}".rstrip())
    out.append("")
    prompt = sum(r["prompt"] for r in rows if r["reread"] is not None)
    reread = sum(r["reread"] or 0 for r in rows)
    out.append(f"re-read {reread:,} of {prompt:,} prompt tokens" + (f" ({reread * 100 / prompt:.0f}%)" if prompt else "")
               + " in the requests that said what was cached")
    for flag in ("cold", "fell back"):
        found = [r for r in rows if r["flag"] == flag]
        out.append(f"{flag}: {len(found)} requests, {sum(r['reread'] for r in found):,} tokens re-read")
    out.append("")
    out += what_table(by_what(rows))
    return "\n".join(out) + "\n"


def main() -> int:
    if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
        print(__doc__)
        return 2
    for name in sys.argv[1:]:
        print(report(Path(name)))
    return 0


if __name__ == "__main__":
    sys.exit(main())
