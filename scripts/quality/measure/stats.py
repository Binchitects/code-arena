"""Per run totals of a captured run folder (see capture.py): python3 stats.py RUN_DIR... prints a JSON line each."""
import json, sys, os, glob
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from seq import render, cp
for run in sys.argv[1:]:
    files = sorted(glob.glob(os.path.join(run, "req", "*.json")))
    rows = []
    for f in files:
        raw = open(f, "rb").read(); b = json.loads(raw)
        rows.append((os.path.basename(f), f.split("-")[-1][:-5], len(raw), render(b)))
    tot = sum(r[2] for r in rows); main = [r for r in rows if r[1] == "main"]; summ = [r for r in rows if r[1] == "summary"]; side = [r for r in rows if r[1] == "side"]
    miss = 0; prev = None
    for r in rows:
        miss += len(r[3]) - (cp(prev, r[3]) if prev is not None else 0); prev = r[3]
    rend = sum(len(r[3]) for r in rows)
    first_c = next((i for i, r in enumerate(rows) if r[1] == "summary"), None)
    mains_before = sum(1 for r in rows[:first_c] if r[1] == "main") if first_c is not None else None
    print(json.dumps({"run": os.path.basename(run), "requests": len(rows), "main": len(main), "summary": len(summ), "side": len(side),
        "bytes_total": tot, "tok_est_total": tot // 4, "bytes_main": sum(r[2] for r in main), "bytes_summary": sum(r[2] for r in summ), "bytes_side": sum(r[2] for r in side),
        "max_request": max(r[2] for r in rows), "first_main": main[0][2], "last_main": main[-1][2],
        "first_compaction_after_main_steps": mains_before, "summary_sizes": [r[2] for r in summ][:3],
        "rendered_total": rend, "rendered_new_vs_prev_request": miss, "new_share": round(miss / rend, 3)}))
