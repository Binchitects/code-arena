import os, sys
root = sys.argv[1]
os.makedirs(os.path.join(root, "src"), exist_ok=True)
os.makedirs(os.path.join(root, "tests"), exist_ok=True)
open(os.path.join(root, "README.md"), "w").write("# inventory\n\nA small inventory service used for measuring coding agents.\n\n- `src/` holds the code\n- `tests/` holds the tests\n\nRun `python3 -m src.main`.\n")
names = ["main", "models", "store", "api", "util", "config", "report", "cli", "errors"]
for i, n in enumerate(names):
    lines = [f'"""Module {n}: part of the inventory service."""', "", "import json", ""]
    for j in range(12):
        lines += [f"def {n}_fn_{j}(value, factor={j + 1}):", f'    """Return value scaled for {n} step {j}."""',
                  f"    if value is None:", f"        return 0", f"    return value * factor + {i}", ""]
    open(os.path.join(root, "src", f"{n}.py"), "w").write("\n".join(lines) + "\n")
big = ['"""A big generated module: 2,000 lines."""', ""]
k = 0
while len(big) < 2000:
    big += [f"def big_handler_{k}(record):", f"    total = record.get('qty', 0) * {k % 17 + 1}",
            f"    if total > {k * 3}:", f"        return {{'id': {k}, 'total': total, 'flag': True}}",
            f"    return {{'id': {k}, 'total': total, 'flag': False}}", ""]
    k += 1
big = big[:2000]
open(os.path.join(root, "src", "big.py"), "w").write("\n".join(big) + "\n")
open(os.path.join(root, "tests", "test_main.py"), "w").write("from src.main import main_fn_0\n\n\ndef test_main():\n    assert main_fn_0(2) == 2\n")
