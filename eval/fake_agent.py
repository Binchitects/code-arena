#!/usr/bin/env python3
"""A stand-in for `code-arena -p ... --output stream-json`, for test_run.py: it asks the gateway named by
ARENA_GATEWAY_URL once, writes the file the answer names, and prints the same lines the real command prints."""
import json
import os
import sys
import urllib.request

req = urllib.request.Request(
    os.environ["ARENA_GATEWAY_URL"] + "/v1/chat/completions",
    data=json.dumps({"model": os.environ["ARENA_MODEL"], "messages": [{"role": "user", "content": sys.argv[2]}]}).encode(),
    headers={"content-type": "application/json", "authorization": "Bearer " + os.environ.get("ARENA_API_KEY", "")},
)
with urllib.request.urlopen(req, timeout=20) as r:
    body = json.load(r)
answer = json.loads(body["choices"][0]["message"]["content"])
with open(answer["file"], "w", encoding="utf-8") as f:
    f.write(answer["content"])
print(json.dumps({"type": "start", "model": os.environ["ARENA_MODEL"], "key": os.environ.get("ARENA_API_KEY")}))
u = body["usage"]
print(json.dumps({
    "type": "result", "result": "done", "is_error": False, "exit_reason": "completed", "steps": 1, "tool_calls": 1,
    "usage": {"input_tokens": u["prompt_tokens"], "cached_tokens": 0, "output_tokens": u["completion_tokens"]},
    "duration_ms": 5,
}))
