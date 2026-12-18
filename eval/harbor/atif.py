"""Code Arena's exported trajectory (`code-arena export --trajectory`) as an ATIF-like document.

ATIF is the trajectory format Harbor-style benchmarks ask for. This module was written from a recalled shape of it
(steps with a source, a message, tool calls, an observation and metrics), NOT checked against the current
specification: no network was used. The document says so in `schema_version` ("ATIF-like"). Before anything is
submitted anywhere, read the current spec and change `to_atif` and `problems` to match it; the tests then say what
broke. Python 3 standard library only.
"""
import json

SCHEMA_VERSION = "ATIF-like"
SOURCES = {"user": "user", "assistant": "agent", "system": "system"}


def read_lines(path):
    with open(path, encoding="utf-8") as f:
        return [json.loads(x) for x in f if x.strip()]


def _metrics(usage):
    if not isinstance(usage, dict):
        return None
    m = {}
    for ours, theirs in (("prompt", "prompt_tokens"), ("completion", "completion_tokens"), ("cached", "cached_tokens"), ("cost", "cost_usd")):
        if usage.get(ours) is not None:
            m[theirs] = usage[ours]
    return m or None


def _output(step):
    """What a tool answered: the whole output when the export holds it, else what the model was shown."""
    full = step.get("output_full") or {}
    if full.get("text") is not None:
        return full["text"], None
    if full.get("file"):
        return step.get("content", ""), full["file"]
    return step.get("content", ""), None


def to_atif(lines, agent_version="unknown", extra=None):
    """`lines`: the parsed lines of an export. Tool results become the observation of the step that called them."""
    head = next((l for l in lines if l.get("type") == "session"), {})
    steps, by_call = [], {}
    for l in lines:
        if l.get("type") != "step":
            continue
        role = l.get("role")
        if role == "tool":
            owner = by_call.get(l.get("tool_call_id"))
            text, file = _output(l)
            res = {"source_call_id": l.get("tool_call_id"), "content": text}
            if file:
                res["content_file"] = file
            if owner is not None:
                owner.setdefault("observation", {"results": []})["results"].append(res)
            else:  # a result with no call before it: kept as a step of its own, not dropped
                steps.append({"step_id": len(steps) + 1, "source": "system", "message": text, "observation": {"results": [res]}})
            continue
        s = {"step_id": len(steps) + 1, "source": SOURCES.get(role, "system"), "message": l.get("content", "")}
        if l.get("reasoning"):
            s["reasoning_content"] = l["reasoning"]
        if head.get("model") and role == "assistant":
            s["model_name"] = head["model"]
        calls = l.get("tool_calls") or []
        if calls:
            s["tool_calls"] = []
            for c in calls:
                try:
                    args = json.loads(c.get("arguments") or "{}")
                except ValueError:
                    args = {"raw": c.get("arguments")}
                s["tool_calls"].append({"tool_call_id": c.get("id"), "function_name": c.get("name"), "arguments": args})
                by_call[c.get("id")] = s
        m = _metrics(l.get("usage"))
        if m:
            s["metrics"] = m
        steps.append(s)
    totals = {}
    for s in steps:
        for k, v in (s.get("metrics") or {}).items():
            totals[k] = totals.get(k, 0) + v
    doc = {
        "schema_version": SCHEMA_VERSION,
        "session_id": head.get("session"),
        "agent": {"name": "code-arena", "version": agent_version, "model_name": head.get("model")},
        "steps": steps,
        "final_metrics": {"total_steps": len(steps), **{"total_" + k: v for k, v in totals.items()}},
    }
    if extra:
        doc["extra"] = extra
    return doc


def problems(doc):
    """What is wrong with a document, as a list of sentences (empty: it is as this module means it)."""
    out = []
    if doc.get("schema_version") != SCHEMA_VERSION:
        out.append("schema_version is not " + SCHEMA_VERSION)
    for k in ("session_id", "agent", "steps", "final_metrics"):
        if k not in doc:
            out.append("missing " + k)
    ids = [s.get("step_id") for s in doc.get("steps") or []]
    if ids != list(range(1, len(ids) + 1)):
        out.append("step_id values are not 1, 2, 3 ...")
    for s in doc.get("steps") or []:
        if s.get("source") not in ("user", "agent", "system"):
            out.append(f"step {s.get('step_id')}: a source of {s.get('source')!r}")
        for c in s.get("tool_calls") or []:
            for k in ("tool_call_id", "function_name", "arguments"):
                if k not in c:
                    out.append(f"step {s.get('step_id')}: a tool call without {k}")
        calls = {c.get("tool_call_id") for c in s.get("tool_calls") or []}
        for r in (s.get("observation") or {}).get("results", []):
            if r.get("source_call_id") not in calls:
                out.append(f"step {s.get('step_id')}: a result for a call the step did not make")
    return out
