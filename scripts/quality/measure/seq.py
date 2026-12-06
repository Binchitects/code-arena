"""A table of a run's requests, each against the one before: python3 seq.py RUN_DIR [main,summary,side]."""
import json, sys, os, glob
def clen(c):
    if c is None: return 0
    return len((c if isinstance(c, str) else json.dumps(c, ensure_ascii=False)).encode())
def render(b):
    # A canonical prompt render: system, tools, then each message in order (how chat templates lay a prompt out).
    msgs = b.get("messages", [])
    parts = []
    if msgs and msgs[0].get("role") == "system":
        parts.append(json.dumps(msgs[0], ensure_ascii=False, sort_keys=True)); msgs = msgs[1:]
    parts.append(json.dumps(b.get("tools", []), ensure_ascii=False, sort_keys=True))
    parts += [json.dumps(m, ensure_ascii=False, sort_keys=True) for m in msgs]
    return "\n".join(parts).encode()
def cp(a, b):
    n = min(len(a), len(b)); i = 0
    while i < n and a[i] == b[i]: i += 1
    return i
def main():
    run = sys.argv[1]; kinds = sys.argv[2].split(",") if len(sys.argv) > 2 else ["main", "summary", "side"]
    files = sorted(f for f in glob.glob(os.path.join(run, "req", "*.json")) if any(f.endswith(f"-{k}.json") for k in kinds))
    prev = None
    print("| # | kind | bytes | ~tokens | msgs | added vs prev (B) | last msg role/bytes | raw common prefix | rendered common prefix |")
    print("|---|---|---|---|---|---|---|---|---|")
    for f in files:
        raw = open(f, "rb").read(); b = json.loads(raw); r = render(b); msgs = b.get("messages", [])
        last = msgs[-1] if msgs else {}
        if prev:
            pr, prr = prev
            a = cp(pr, raw); c = cp(prr, r)
            s1 = f"{a} ({100*a/len(pr):.1f}% of prev)"; s2 = f"{c} ({100*c/len(prr):.1f}% of prev)"
            add = len(raw) - len(pr)
        else:
            s1 = s2 = "-"; add = "-"
        print(f"| {os.path.basename(f)} | {f.split('-')[-1][:-5]} | {len(raw)} | {len(raw)//4} | {len(msgs)} | {add} | {last.get('role')}/{clen(last.get('content'))} | {s1} | {s2} |")
        prev = (raw, r)
if __name__ == '__main__':
    main()
