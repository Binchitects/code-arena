"""Three-way merge of lines, of files and of branches."""
from .diff import changes, lines
from .errors import SnapError


def side(base, lo, hi, edits):
    out, at = [], lo
    for start, end, new in edits:
        out += base[at:start] + new
        at = end
    return out + base[at:hi]


def whole(part):
    return [x if x.endswith("\n") else x + "\n" for x in part]


def merge3(base, ours, theirs, ours_label="ours", theirs_label="theirs"):
    """(text, whether it has conflicts)."""
    b = lines(base)
    edits = sorted([(c[0], c[1], 0, c) for c in changes(b, lines(ours))]
                   + [(c[0], c[1], 1, c) for c in changes(b, lines(theirs))], key=lambda e: e[:3])
    groups = []
    for start, end, who, c in edits:
        if groups and start <= groups[-1][1]:
            groups[-1][1] = max(groups[-1][1], end)
        else:
            groups.append([start, end, [], []])
        groups[-1][2 + who].append(c)
    out, at, conflicted = [], 0, False
    for lo, hi, mine, their in groups:
        out += b[at:lo]
        at = hi
        x, y = side(b, lo, hi, mine), side(b, lo, hi, their)
        if not their or x == y:
            out += x
        elif not mine:
            out += y
        else:
            conflicted = True
            out += ["<<<<<<< %s\n" % ours_label] + whole(x) + ["=======\n"] + whole(y)
            out += [">>>>>>> %s\n" % theirs_label]
    return "".join(out + b[at:]), conflicted


class Merges:
    def merge_base(self, a, b):
        left, right = self.ancestors(self.resolve(a)), self.ancestors(self.resolve(b))
        common = set(left) & set(right)
        for o in list(common):
            for p in left[o]["parents"]:
                common -= set(self.ancestors(p))
        return max(common, key=lambda o: (left[o]["time"], o)) if common else None

    def forget_merge(self):
        import os
        if self.read_text("MERGE_HEAD"):
            os.remove(self.path("MERGE_HEAD"))

    def apply_trees(self, base, theirs, label):
        """Merges the change base -> theirs into HEAD's files; gives the paths in conflict."""
        ours = self.head_files()
        result, bad, write = dict(ours), [], {}
        for p in sorted(set(base) | set(theirs)):
            o, x, t = base.get(p), ours.get(p), theirs.get(p)
            if x == t or t == o:
                continue
            if x == o:
                write[p] = None if t is None else self.read_object(t)[1]
                if t is None:
                    result.pop(p)
                else:
                    result[p] = t
                continue
            if x is None or t is None:
                bad.append(p)
                write[p] = self.read_object(x or t)[1]
                continue
            texts = [self.read_object(i)[1].decode(errors="replace") if i else "" for i in (o, x, t)]
            text, conflicted = merge3(*texts, ours_label="HEAD", theirs_label=label)
            write[p] = text.encode()
            if conflicted:
                bad.append(p)
            else:
                result[p] = self.hash_object(write[p])
        for p in write:
            if p not in ours and p in self.files() and self.contents(p) != write[p]:
                raise SnapError("would overwrite untracked file: %s" % p)
        for p, data in write.items():
            if data is None:
                self.delete(p)
            else:
                self.put_file(p, data)
        self.save(result, bad)
        return bad

    def merge(self, rev, author="anon", time=None):
        self.require_clean()
        head, theirs = self.head(), self.resolve(rev)
        base = self.merge_base(head, theirs)
        if base == theirs:
            return {"result": "up-to-date", "conflicts": [], "oid": head}
        if base == head:
            self.switch_files(self.files_of(theirs))
            self.move_head(theirs, "merge")
            return {"result": "fast-forward", "conflicts": [], "oid": theirs}
        bad = self.apply_trees(self.files_of(base), self.files_of(theirs), rev)
        if bad:
            self.write_text(theirs, "MERGE_HEAD")
            return {"result": "conflict", "conflicts": bad, "oid": None}
        oid = self.make_commit(self.write_tree(), [head, theirs], "Merge " + rev, author, time)
        self.move_head(oid, "merge")
        return {"result": "merged", "conflicts": [], "oid": oid}

    def merge_abort(self):
        if not self.read_text("MERGE_HEAD"):
            raise SnapError("no merge in progress")
        self.restore(self.head_files())
        self.forget_merge()

    def restore(self, target):
        for p in set(self.index()) | set(self.state()["conflicts"]):
            if p not in target:
                self.delete(p)
        for p, oid in target.items():
            self.put_file(p, self.read_object(oid)[1])
        self.save(target)
