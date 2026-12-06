"""The parts of captured request bodies: python3 size.py RUN_DIR/req/NNN-main.json... (system, tools, each message)."""
import json, sys, os
def clen(c):
    if c is None: return 0
    if isinstance(c, str): return len(c.encode())
    return len(json.dumps(c, ensure_ascii=False).encode())
for f in sys.argv[1:]:
    raw = open(f,'rb').read(); b = json.loads(raw)
    msgs = b.get("messages", []); tools = b.get("tools", [])
    sysb = sum(clen(m.get("content")) for m in msgs if m.get("role") == "system")
    tb = len(json.dumps(tools, ensure_ascii=False).encode()) if tools else 0
    print(f"== {os.path.basename(f)} total={len(raw)} sys={sysb} tools={len(tools)} toolsB={tb} msgs={len(msgs)} keys={[k for k in b if k not in ('messages','tools')]}")
    for i, m in enumerate(msgs):
        extra = ""
        if m.get("tool_calls"): extra = " calls=" + ",".join(t["function"]["name"] for t in m["tool_calls"])
        c = m.get("content"); s = c if isinstance(c, str) else json.dumps(c, ensure_ascii=False)
        print(f"  [{i}] {m.get('role')} {clen(c)}B{extra} :: {(s or '')[:110]!r}")
