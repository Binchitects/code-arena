"""What two arms of eval/run.py say of each other: the same tasks, done by each, set side by side. Python 3 standard
library only.

The interval is that of a difference in paired shares, with half a task added to each of the four ways a pair can end
(Agresti and Min's), at 95%. A task done several times counts once, by its share of passes: its runs are not
independent of each other.
"""
import re
import statistics

# Below this many tasks nothing is decided, whatever the interval says.
FEWEST = 20
Z = 1.959964

# What an edit that failed says of why, in the words of the tools; the first that fits.
EDIT_KINDS = [
    ("text not found", r"was not found in|is not there as written, and fits 0"),
    ("text in several places", r"is in .* \d+ times|fits \d+ places"),
    ("changed since it was read", r"changed since|has changed|was changed"),
    ("edits overlap", r"overlap"),
    ("wrong arguments", r"needs old_string|must be a list|not both|goes with old_string|as strings"),
    ("not allowed", r"not allowed|refused|denied"),
]
EDIT_TOOLS = ("edit_file", "write_file", "undo_edit", "code_change")


def edit_failures(records):
    """{kind: how often} for the edits of a run's stream-json lines that failed."""
    out = {}
    for r in records:
        if r.get("type") != "tool_end" or not r.get("is_error") or r.get("name") not in EDIT_TOOLS:
            continue
        said = str(r.get("output") or "")
        kind = next((k for k, fits in EDIT_KINDS if re.search(fits, said)), "other")
        out[kind] = out.get(kind, 0) + 1
    return out


def passed_tests(text):
    """The names of the tests a check's output says passed: Python's, Rust's, Go's and TAP."""
    out = set()
    for line in text.splitlines():
        for form in (
            r"(test\w* \([\w.]+\))(?: \.\.\.|.*\.\.\.) ok$",
            r"test (\S+)(?: - should panic)? \.\.\. ok$",
            r"\s*--- PASS: (\S+) ",
            r"\s*ok \d+ - (.+?)(?: # .*)?$",
        ):
            m = re.match(form, line)
            if m and not re.search(r"# (SKIP|TODO)\b", line):
                out.add(m.group(1))
                break
    return out


def interval(differences):
    """(the mean, its lower and upper end) of one difference in -1..1 for each task; None for no task."""
    n = len(differences)
    if n == 0:
        return None
    total, squares = sum(differences), sum(d * d for d in differences) + 1
    middle = total / (n + 2)
    wide = Z * max(squares - total * total / (n + 2), 0) ** 0.5 / (n + 2)
    return total / n, max(-1.0, middle - wide), min(1.0, middle + wide)


def by_task(runs):
    out = {}
    for r in runs:
        out.setdefault(r["task"], []).append(r)
    return out


def totals(runs):
    kinds = {}
    for r in runs:
        for k, n in (r.get("edit_failures") or {}).items():
            kinds[k] = kinds.get(k, 0) + n
    known = [r for r in runs if r.get("output_tokens") is not None]
    costs = [r["cost_usd"] for r in runs if r.get("cost_usd") is not None]
    return {
        "runs": len(runs),
        "passed": sum(1 for r in runs if r["passed"]),
        "edit_failures": dict(sorted(kinds.items())),
        "tests_broken": sum(len(r.get("tests_broken") or []) for r in runs),
        "input_tokens": sum(r["input_tokens"] or 0 for r in known),
        "output_tokens": sum(r["output_tokens"] or 0 for r in known),
        "tokens_unknown": len(runs) - len(known),
        "wall_ms": sum(r["wall_ms"] for r in runs),
        "cost_usd": round(sum(costs), 6) if costs else None,
    }


def paired(runs_a, runs_b):
    """What the runs both arms made say; a run only one of them made is left out and counted."""
    a, b = ({(r["task"], r["run"]): r for r in runs} for runs in (runs_a, runs_b))
    both = [k for k in a if k in b]
    of_a, of_b = [a[k] for k in both], [b[k] for k in both]
    tasks_a, tasks_b = by_task(of_a), by_task(of_b)
    share = lambda runs: sum(r["passed"] for r in runs) / len(runs)  # noqa: E731
    differences = {t: share(tasks_b[t]) - share(tasks_a[t]) for t in tasks_a}
    span = interval(list(differences.values()))
    out = {
        "tasks": len(differences),
        "pairs": len(both),
        "unpaired": len(a) + len(b) - 2 * len(both),
        "a": totals(of_a),
        "b": totals(of_b),
        "only_a_passed": sorted(t for t, d in differences.items() if d < 0),
        "only_b_passed": sorted(t for t, d in differences.items() if d > 0),
        "difference": None,
        "interval": None,
        "verdict": verdict(span, len(differences)),
    }
    if span:
        out["difference"], *out["interval"] = (round(x, 4) for x in span)
    for key in ("output_tokens", "input_tokens", "wall_ms"):
        both_known = [y[key] - x[key] for x, y in zip(of_a, of_b) if x[key] is not None and y[key] is not None]
        out[f"median_{key}_difference"] = statistics.median(both_known) if both_known else None
    return out


def verdict(span, tasks):
    if tasks < FEWEST:
        return f"too small to decide: {tasks} tasks, and fewer than {FEWEST} say nothing"
    _, low, high = span
    if low > 0:
        return "B passes more"
    if high < 0:
        return "A passes more"
    near = round((high - low) / 2 * 100)
    return f"too small to decide: with these {tasks} tasks only a difference of about {near} points or more would show"


def words(c, names):
    """A comparison as text."""
    if not c["pairs"]:
        return "No task was done by both, so there is nothing to compare."
    rows = [["", f"A: {names[0]}", f"B: {names[1]}"]]
    a, b = c["a"], c["b"]
    rows.append(["passed", *(f"{t['passed']} of {t['runs']}" for t in (a, b))])
    for kind in sorted({*a["edit_failures"], *b["edit_failures"]}):
        rows.append([f"failed edits: {kind}", *(str(t["edit_failures"].get(kind, 0)) for t in (a, b))])
    if not a["edit_failures"] and not b["edit_failures"]:
        rows.append(["failed edits", "0", "0"])
    rows.append(["tests broken that passed before", str(a["tests_broken"]), str(b["tests_broken"])])
    for key, name in (("input_tokens", "tokens read"), ("output_tokens", "tokens written")):
        rows.append([name, *(f"{t[key]:,}" + (f" ({t['tokens_unknown']} runs not known)" if t["tokens_unknown"] else "") for t in (a, b))])
    rows.append(["time", *(f"{t['wall_ms'] / 1000:.1f} s" for t in (a, b))])
    if a["cost_usd"] is not None or b["cost_usd"] is not None:
        rows.append(["cost (USD)", *("not known" if t["cost_usd"] is None else f"{t['cost_usd']:.4f}" for t in (a, b))])
    wide = [max(len(r[i]) for r in rows) for i in range(3)]
    out = ["  ".join(x.ljust(w) for x, w in zip(r, wide)).rstrip() for r in rows]
    low, high = c["interval"]
    out.append("")
    out.append(f"Pass rate, B less A: {c['difference'] * 100:+.1f} points (95% interval {low * 100:+.1f} to {high * 100:+.1f}), over {c['tasks']} tasks.")
    out.append(c["verdict"][0].upper() + c["verdict"][1:] + ".")
    for who, tasks in (("A", c["only_a_passed"]), ("B", c["only_b_passed"])):
        if tasks:
            out.append(f"{who} did better at: {', '.join(tasks)}")
    if c["unpaired"]:
        out.append(f"{c['unpaired']} runs had no partner and were left out.")
    return "\n".join(out)
