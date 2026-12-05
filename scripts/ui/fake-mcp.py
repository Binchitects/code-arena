#!/usr/bin/env python3
"""A fake MCP server over stdio for UI tests (no network): it speaks 2025-11-25 and says it tells of its tools'
changes. Its tool `slow` reports its progress five times, a little apart, then answers; after its first call the
server adds a tool `extra` and says its tools changed. It pings the client once, on the first call. What it is sent
is written, a JSON line each, to the file named by its first argument (when given)."""

import json
import sys
import time

log = open(sys.argv[1], "a") if len(sys.argv) > 1 else None
calls = 0


def say(msg):
    sys.stdout.write(json.dumps(msg) + "\n")
    sys.stdout.flush()


def tools():
    out = [{"name": "slow", "description": "Does a slow piece of work, saying how far it is.",
            "inputSchema": {"type": "object", "properties": {"steps": {"type": "integer"}}},
            "annotations": {"readOnlyHint": True}}]
    if calls > 0:
        out.append({"name": "extra", "description": "A tool added after the first call.",
                    "inputSchema": {"type": "object"}, "annotations": {"readOnlyHint": True}})
    return out


for line in sys.stdin:
    try:
        msg = json.loads(line)
    except ValueError:
        continue
    if log:
        log.write(json.dumps(msg) + "\n")
        log.flush()
    method, mid = msg.get("method"), msg.get("id")
    if method is None or mid is None:
        continue
    if method == "initialize":
        say({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": "2025-11-25",
             "capabilities": {"tools": {"listChanged": True}}, "serverInfo": {"name": "fake"}}})
    elif method == "tools/list":
        say({"jsonrpc": "2.0", "id": mid, "result": {"tools": tools()}})
    elif method == "tools/call":
        token = msg.get("params", {}).get("_meta", {}).get("progressToken")
        steps = int(msg.get("params", {}).get("arguments", {}).get("steps", 5))
        if calls == 0:
            say({"jsonrpc": "2.0", "id": "ping-1", "method": "ping"})
        for i in range(1, steps + 1):
            time.sleep(0.6)
            say({"jsonrpc": "2.0", "method": "notifications/progress",
                 "params": {"progressToken": token, "progress": i, "total": steps, "message": f"step {i} of {steps}"}})
        calls += 1
        say({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": f"did {steps} steps"}],
             "structuredContent": {"steps": steps}}})
        if calls == 1:
            say({"jsonrpc": "2.0", "method": "notifications/tools/list_changed"})
    else:
        say({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": f"Method not found: {method}"}})
