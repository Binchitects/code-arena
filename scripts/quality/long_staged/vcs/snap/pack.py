"""One file of compressed objects, each whole or as the lines that differ from another."""
import difflib
import json
import os
import zlib


def index(folder):
    """oid -> (pack path, offset, length, base oid or None)."""
    out = {}
    if os.path.isdir(folder):
        for name in os.listdir(folder):
            if name.endswith(".idx"):
                with open(os.path.join(folder, name)) as f:
                    for oid, (offset, length, base) in json.load(f).items():
                        out[oid] = (os.path.join(folder, name[:-4] + ".pack"), offset, length, base)
    return out


def read(entry, entries):
    path, offset, length, base = entry
    with open(path, "rb") as f:
        f.seek(offset)
        data = zlib.decompress(f.read(length))
    if base is None:
        return data
    return apply(read(entries[base], entries), data)


def delta(old, new):
    a, b = old.splitlines(True), new.splitlines(True)
    ops, literal = [], []
    for tag, i1, i2, j1, j2 in difflib.SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if tag == "equal":
            ops.append([i1, i2])
        elif j2 > j1:
            ops.append(j2 - j1)
            literal += b[j1:j2]
    head = json.dumps([ops, [len(x) for x in literal]]).encode()
    return head + b"\n" + b"".join(literal)


def apply(old, data):
    head, body = data.split(b"\n", 1)
    ops, sizes = json.loads(head)
    a = old.splitlines(True)
    out, at, k = [], 0, 0
    for op in ops:
        if isinstance(op, list):
            out += a[op[0]:op[1]]
        else:
            for size in sizes[k:k + op]:
                out.append(body[at:at + size])
                at += size
            k += op
    return b"".join(out)


def write(folder, name, objects):
    """`objects` is oid -> framed bytes."""
    os.makedirs(folder, exist_ok=True)
    table, blob, recent, depth = {}, bytearray(), [], {}
    for oid in sorted(objects, key=lambda o: (-len(objects[o]), o)):
        raw = objects[oid]
        best, base = zlib.compress(raw, 9), None
        for other in recent:
            if depth[other] < 40 and len(objects[other]) < 2 * len(raw) + 200:
                small = zlib.compress(delta(objects[other], raw), 9)
                if len(small) < len(best):
                    best, base = small, other
                    if len(small) * 10 < len(raw):
                        break
        depth[oid] = 0 if base is None else depth[base] + 1
        table[oid] = (len(blob), len(best), base)
        blob += best
        recent = [oid] + recent[:5]
    with open(os.path.join(folder, name + ".pack"), "wb") as f:
        f.write(blob)
    with open(os.path.join(folder, name + ".idx"), "w") as f:
        json.dump(table, f, separators=(",", ":"))
