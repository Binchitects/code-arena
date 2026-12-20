"""The shortest line edit (Myers), and the unified form of it."""


def lines(text):
    out = text.split("\n")
    last = out.pop()
    return [x + "\n" for x in out] + ([last] if last else [])


def steps(a, b):
    """(tag, line) with tag ' ', '-' or '+', a shortest edit from a to b."""
    n, m = len(a), len(b)
    v, trace = {1: 0}, []
    for d in range(n + m + 1):
        trace.append(dict(v))
        for k in range(-d, d + 1, 2):
            x = v[k + 1] if k == -d or (k != d and v[k - 1] < v[k + 1]) else v[k - 1] + 1
            y = x - k
            while x < n and y < m and a[x] == b[y]:
                x, y = x + 1, y + 1
            v[k] = x
            if x >= n and y >= m:
                return back(a, b, trace)


def back(a, b, trace):
    x, y, out = len(a), len(b), []
    for d in range(len(trace) - 1, -1, -1):
        v, k = trace[d], x - y
        prev = k + 1 if k == -d or (k != d and v[k - 1] < v[k + 1]) else k - 1
        px = v[prev] if d else 0
        py = px - prev if d else 0
        while x > px and y > py:
            x, y = x - 1, y - 1
            out.append((" ", a[x]))
        if d:
            out.append(("+", b[py]) if x == px else ("-", a[px]))
        x, y = px, py
    return out[::-1]


def changes(a, b):
    """[(start, end, new lines)] over a's lines."""
    out, i, open_ = [], 0, None
    for tag, line in steps(a, b):
        if tag == " ":
            open_ = None
            i += 1
            continue
        if open_ is None:
            open_ = [i, i, []]
            out.append(open_)
        if tag == "-":
            i += 1
            open_[1] = i
        else:
            open_[2].append(line)
    return [tuple(c) for c in out]


def mark(tag, line):
    return tag + line if line.endswith("\n") else tag + line + "\n\\ No newline at end of file\n"


def unified(a_text, b_text, a_name="a", b_name="b", context=3):
    if a_text == b_text:
        return ""
    a, b = lines(a_text), lines(b_text)
    groups, shift = [], 0
    for start, end, new in changes(a, b):
        if groups and start - groups[-1][-1][1] <= 2 * context:
            groups[-1].append((start, end, new, shift))
        else:
            groups.append([(start, end, new, shift)])
        shift += len(new) - (end - start)
    out = ["--- %s\n+++ %s\n" % (a_name, b_name)]
    for g in groups:
        lo, hi = max(0, g[0][0] - context), min(len(a), g[-1][1] + context)
        body, at, grown = [], lo, 0
        for start, end, new, _ in g:
            body += [mark(" ", x) for x in a[at:start]]
            body += [mark("-", x) for x in a[start:end]] + [mark("+", x) for x in new]
            at, grown = end, grown + len(new) - (end - start)
        body += [mark(" ", x) for x in a[at:hi]]
        old_n, new_n, new_lo = hi - lo, hi - lo + grown, lo + g[0][3]
        out.append("@@ -%d,%d +%d,%d @@\n" % (lo + bool(old_n), old_n, new_lo + bool(new_n), new_n))
        out += body
    return "".join(out)


class Diffs:
    def diff(self, a=None, b=None, staged=False):
        if a is not None:
            old, new = self.files_of(self.resolve(a)), self.files_of(self.resolve(b))
        elif staged:
            old, new = self.head_files(), self.index()
        else:
            old = self.index()
            new = {p: self.oid_of(p) for p in old if p in self.files()}
        out = []
        for p in sorted(set(old) | set(new)):
            if old.get(p) == new.get(p):
                continue

            def text(side, is_work):
                if p not in side:
                    return ""
                data = self.contents(p) if is_work else self.read_object(side[p])[1]
                return data.decode(errors="replace")
            work = a is None and not staged
            out.append(unified(text(old, False), text(new, work), "a/" + p if p in old else "/dev/null",
                               "b/" + p if p in new else "/dev/null"))
        return "".join(out)
