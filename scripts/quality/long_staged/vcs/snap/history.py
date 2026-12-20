"""Cherry-pick, revert and reset."""
from .errors import SnapError


class History:
    def replay(self, base, theirs, message, author, time, what):
        bad = self.apply_trees(base, theirs, what)
        if bad:
            return {"result": "conflict", "conflicts": bad, "oid": None}
        if self.index() == self.head_files():
            raise SnapError("nothing to commit")
        oid = self.make_commit(self.write_tree(), [self.head()], message, author, time)
        self.move_head(oid, what)
        return {"result": "picked" if what == "cherry-pick" else "reverted", "conflicts": [], "oid": oid}

    def cherry_pick(self, rev, time=None):
        self.require_clean()
        c = self.read_commit(self.resolve(rev))
        parent = c["parents"][0] if c["parents"] else None
        return self.replay(self.files_of(parent), self.files_of(c["oid"]), c["message"], c["author"], time,
                           "cherry-pick")

    def revert(self, rev, author="anon", time=None):
        self.require_clean()
        c = self.read_commit(self.resolve(rev))
        parent = c["parents"][0] if c["parents"] else None
        message = 'Revert "%s"' % c["message"].split("\n")[0]
        return self.replay(self.files_of(c["oid"]), self.files_of(parent), message, author, time, "revert")

    def reset(self, rev, mode="mixed"):
        if mode not in ("soft", "mixed", "hard"):
            raise SnapError("unknown reset mode: %s" % mode)
        oid = self.resolve(rev)
        target = self.files_of(oid)
        if mode == "hard":
            self.restore(target)
        elif mode == "mixed":
            self.save(target)
        self.move_head(oid, "reset")
        self.forget_merge()
