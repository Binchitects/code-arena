#!/usr/bin/env python3
"""Capture server: an OpenAI chat-completions stand-in that logs every request and answers a scripted sequence.

  python3 capture.py PORT SCRIPT.json OUTDIR [CONTEXT_TOKENS] [SUMMARY_TOKENS]

SCRIPT.json is a list of steps: {"text": "..."} or {"tool": NAME, "args": {...}}.
A "main" request (one that carries tools and is not a summary/compaction ask) takes the next step.
Any other request (summary, side query) is answered with a canned text and does not advance the script.
Every request body is written to OUTDIR/NNN-<kind>.json, plus an index line in OUTDIR/index.jsonl.
usage.prompt_tokens is reported as len(body)//4 (an estimate, the same for every harness).
The canned summary is SUMMARY_TOKENS long (default 2048, what the program asks for at a 16K window: a real summary is
that size, and the 325-byte one of the first measurements made every post-compaction size a floor); 0 gives that
325-byte floor again.
"""
import http.server, json, os, sys, threading, time

port, script_path, outdir = int(sys.argv[1]), sys.argv[2], sys.argv[3]
ctx = int(sys.argv[4]) if len(sys.argv) > 4 else 131072
summary_tokens = int(sys.argv[5]) if len(sys.argv) > 5 else 2048
script = json.load(open(script_path))
os.makedirs(outdir, exist_ok=True)
lock = threading.Lock()
state = {"n": 0, "step": 0}

SUMMARY_TEXT = ("## Goal\nRead files and run commands as asked.\n## Constraints and preferences\nNone.\n"
                "## Decisions\nNone.\n## Files\nsrc/big.py read.\n## Commands\nseq ran.\n## Errors met\nNone.\n"
                "## State\nWork in progress.\n## Next steps\nCarry on with the next step.")


if summary_tokens:
    # Padded to size with the lines a real summary has: the files read and the commands run, one a line.
    _extra, _i = [], 0
    while len(SUMMARY_TEXT.encode()) + sum(len(x) + 1 for x in _extra) < summary_tokens * 4:
        _extra.append(f"- src/module_{_i % 9}.py: read whole (76 lines), no change; `grep -n module_fn_{_i} src` found it on line {_i + 3}.")
        _i += 1
    SUMMARY_TEXT = SUMMARY_TEXT.replace("## Files\nsrc/big.py read.", "## Files\nsrc/big.py read.\n" + "\n".join(_extra))


def last_user_text(body):
    for m in reversed(body.get("messages", [])):
        if m.get("role") == "user":
            c = m.get("content")
            if isinstance(c, list):
                return " ".join(p.get("text", "") for p in c if isinstance(p, dict))
            return c or ""
    return ""


def classify(body):
    lu = last_user_text(body)
    if body.get("tool_choice") == "none" or "summarize the steps above" in lu or "Summarize the conversation so far" in lu or "<state_snapshot>" in lu or "state_snapshot" in json.dumps(body.get("messages", [])[-1:]):
        return "summary"
    msgs = body.get("messages", [])
    sysc = msgs[0].get("content") if msgs and msgs[0].get("role") == "system" else ""
    if not isinstance(sysc, str):
        sysc = json.dumps(sysc)
    if body.get("tools") and (sysc.startswith("You are Code Arena") or sysc.startswith("You are Qwen Code")):
        return "main"
    return "side"


class H(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def _send(self, code, payload, ctype="application/json"):
        data = payload if isinstance(payload, bytes) else json.dumps(payload).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        with lock:
            state["n"] += 1
            n = state["n"]
        with open(os.path.join(outdir, "index.jsonl"), "a") as f:
            f.write(json.dumps({"n": n, "method": "GET", "path": self.path, "t": time.time()}) + "\n")
        p = self.path.split("?")[0]
        if p.endswith("/models"):
            return self._send(200, {"object": "list", "data": [{"id": "test-model", "object": "model"}]})
        if p.endswith("/model/info"):
            return self._send(200, {"data": [{"model_name": "test-model", "model_info": {
                "max_input_tokens": ctx, "max_output_tokens": min(8192, ctx // 8),
                "supports_function_calling": True, "supports_reasoning": False, "mode": "chat"}}]})
        return self._send(404, {"error": {"message": "not here"}})

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
        try:
            body = json.loads(raw)
        except Exception:
            body = {}
        kind = classify(body)
        with lock:
            state["n"] += 1
            n = state["n"]
            step_i = None
            if kind == "main":
                step_i = state["step"]
                state["step"] += 1
        fname = f"{n:03d}-{kind}.json"
        with open(os.path.join(outdir, fname), "wb") as f:
            f.write(raw)
        if kind == "main":
            step = script[step_i] if step_i < len(script) else {"text": "Done."}
        elif kind == "summary":
            qwen_ask = "<state_snapshot>" in json.dumps(body.get("messages", [])[-1:])
            step = {"text": ("<state_snapshot>\n" + SUMMARY_TEXT + "\n</state_snapshot>") if qwen_ask else SUMMARY_TEXT}
        else:
            step = {"text": "ok"}
        with open(os.path.join(outdir, "index.jsonl"), "a") as f:
            f.write(json.dumps({"n": n, "method": "POST", "path": self.path, "kind": kind, "step": step_i,
                                "bytes": len(raw), "stream": bool(body.get("stream")), "file": fname,
                                "answer": step, "t": time.time()}) + "\n")
        prompt_tokens = len(raw) // 4
        usage = {"prompt_tokens": prompt_tokens, "completion_tokens": 20, "total_tokens": prompt_tokens + 20}
        cid, created, model = f"chatcmpl-{n}", int(time.time()), body.get("model", "test-model")
        if "tool" in step:
            tc = {"id": f"call_{n}", "type": "function",
                  "function": {"name": step["tool"], "arguments": json.dumps(step["args"])}}
            finish = "tool_calls"
            msg = {"role": "assistant", "content": step.get("text_before"), "tool_calls": [tc]}
        else:
            finish = "stop"
            msg = {"role": "assistant", "content": step["text"]}
        if body.get("stream"):
            chunks = []
            base = {"id": cid, "object": "chat.completion.chunk", "created": created, "model": model}
            if "tool" in step:
                if step.get("text_before"):
                    chunks.append({**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": step["text_before"]}, "finish_reason": None}]})
                chunks.append({**base, "choices": [{"index": 0, "delta": {"role": "assistant", "tool_calls": [{"index": 0, **tc}]}, "finish_reason": None}]})
            else:
                chunks.append({**base, "choices": [{"index": 0, "delta": {"role": "assistant", "content": step["text"]}, "finish_reason": None}]})
            chunks.append({**base, "choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})
            chunks.append({**base, "choices": [], "usage": usage})
            out = b"".join(f"data: {json.dumps(c)}\n\n".encode() for c in chunks) + b"data: [DONE]\n\n"
            return self._send(200, out, "text/event-stream")
        return self._send(200, {"id": cid, "object": "chat.completion", "created": created, "model": model,
                                "choices": [{"index": 0, "message": msg, "finish_reason": finish}], "usage": usage})


http.server.ThreadingHTTPServer(("127.0.0.1", port), H).serve_forever()
