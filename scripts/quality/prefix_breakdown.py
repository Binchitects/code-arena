#!/usr/bin/env python3
"""Where a session's first request goes, by part: the system message (how to work, ARENA.md and AGENTS.md, skills,
memory, environment) and the tools (built-in, VM, memory and session, each MCP server's).

    python3 scripts/quality/prefix_breakdown.py REQUEST.json [--usage-log usage.jsonl] [--json]

REQUEST.json is a chat-completions request body, as the gateway received it: the first request of a run. Get one
offline with the test that pins the prefix's bytes (it writes the body it saw when FIRST_REQUEST_OUT is set):

    FIRST_REQUEST_OUT=/tmp/first.json cargo test -p ca-cli --test first_request

or from a recorded gateway log. With --usage-log (CODE_ARENA_USAGE_LOG's file of a run) the first main request's
prompt tokens are printed beside the bytes, so the part of the real prefix the bytes do not explain shows (the
person's own settings, an MCP server's tools and the like add to what the offline fixture has).

Bytes are exact; tokens are estimated at 4 bytes a token unless the usage log gives the real count.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
from pathlib import Path

# Tools of the program itself, by group (a name in no group is "other built-in").
GROUPS = {
    "files and shell": {"read_file", "write_file", "edit_file", "list_dir", "glob", "grep", "run_shell",
                        "command_output", "stop_command", "git", "run_code", "read_result"},
    "code index": {"code_search", "code_symbol", "code_outline"},
    "plan and steps": {"plan", "run_steps", "task", "checklist_check", "goal_check"},
    "memory and sessions": {"remember", "remember_project", "recall", "search_history", "session_search",
                            "session_read", "search_sessions", "open_chat"},
    "skills": {"skill", "skill_save"},
}


def tool_group(name: str) -> str:
    m = re.match(r"mcp__([^_].*?)__", name)
    if m:
        return f"MCP server {m.group(1)}"
    if name.startswith("vm_"):
        return "VM tools"
    for group, names in GROUPS.items():
        if name in names:
            return group
    return "other built-in"


def system_text(body: dict) -> str:
    for m in body.get("messages", []):
        if m.get("role") == "system":
            c = m.get("content")
            if isinstance(c, list):
                return "".join(p.get("text", "") for p in c if isinstance(p, dict))
            return c or ""
    return ""


def split_system(text: str) -> list[tuple[str, int]]:
    """The system message cut into its parts, in order, each with its bytes (the cuts are the program's own
    markers: `<instructions from=…>`, the skills' note, `# Project memory`, `<environment>`)."""
    marks = []
    for m in re.finditer(r'^<instructions from="([^"]*)">$', text, re.M):
        marks.append((m.start(), f"instructions {m.group(1)}"))
    for pat, label in ((r"^Skills: ways of doing tasks", "skills note"), (r"^# Project memory", "project memory"),
                       (r"^# (?:Remembered|Memory)\b", "memory"), (r"^<environment>$", "environment")):
        m = re.search(pat, text, re.M)
        if m:
            marks.append((m.start(), label))
    marks.sort()
    parts, start, label = [], 0, "how to work"
    for at, name in marks:
        if at > start:
            parts.append((label, len(text[start:at].encode())))
        # A skills note or an instructions block ends at the next mark; the blank line before a mark goes to the
        # part before it.
        start, label = at, name
    parts.append((label, len(text[start:].encode())))
    return parts


def first_main_prompt(path: Path) -> int | None:
    for line in path.read_text(errors="replace").splitlines():
        try:
            v = json.loads(line)
        except ValueError:
            continue
        if v.get("purpose") == "main":
            return int(v.get("prompt") or 0)
    return None


def breakdown(body: dict) -> dict:
    text = system_text(body)
    tools = body.get("tools") or []
    by_group: dict[str, list[tuple[str, int]]] = {}
    for t in tools:
        name = (t.get("function") or t).get("name", "?")
        by_group.setdefault(tool_group(name), []).append((name, len(json.dumps(t, separators=(",", ":"), ensure_ascii=False).encode())))
    return {
        "system": split_system(text),
        "system_bytes": len(text.encode()),
        "tools": {g: sum(b for _, b in v) for g, v in by_group.items()},
        "tools_each": {g: v for g, v in by_group.items()},
        "tools_bytes": len(json.dumps(tools, separators=(",", ":"), ensure_ascii=False).encode()),
        "tool_count": len(tools),
    }


def render(b: dict, prompt_tokens: int | None) -> str:
    total = b["system_bytes"] + b["tools_bytes"]
    out = [f"{'part':<46}{'bytes':>8}{'~tokens':>9}{'share':>8}"]

    def row(name: str, n: int) -> None:
        out.append(f"{name:<46}{n:>8,}{n // 4:>9,}{n * 100 / total:>7.1f}%")
    out.append("system message")
    for name, n in b["system"]:
        row("  " + name[:42], n)
    row("  system, all", b["system_bytes"])
    out.append(f"tools ({b['tool_count']})")
    for g, n in sorted(b["tools"].items(), key=lambda kv: -kv[1]):
        row(f"  {g} ({len(b['tools_each'][g])})", n)
    row("  tool block, all (JSON array)", b["tools_bytes"])
    row("system + tools", total)
    if prompt_tokens:
        out.append(f"first main request's prompt tokens (usage log): {prompt_tokens:,}; "
                   f"bytes/4 explain {total // 4:,}, the rest {prompt_tokens - total // 4:,} is the template, "
                   f"the first user message and what the bytes' estimate misses")
    return "\n".join(out)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("request", help="a captured chat-completions request body (JSON)")
    ap.add_argument("--usage-log", help="a run's CODE_ARENA_USAGE_LOG file, for the real prompt tokens")
    ap.add_argument("--json", action="store_true", help="print the numbers as JSON")
    args = ap.parse_args()
    body = json.loads(Path(args.request).read_text())
    b = breakdown(body)
    tokens = first_main_prompt(Path(args.usage_log)) if args.usage_log else None
    if args.json:
        print(json.dumps({k: v for k, v in b.items() if k != "tools_each"}, indent=2))
    else:
        print(render(b, tokens))
    return 0


if __name__ == "__main__":
    sys.exit(main())
