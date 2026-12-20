"""Commits, the history and checkout."""
import heapq
import time as clock

from . import trees
from .errors import SnapError


class Commits:
    def make_commit(self, tree, parents, message, author, time):
        head = "tree %s\n" % tree + "".join("parent %s\n" % p for p in parents)
        head += "author %s\ntime %d\n\n%s\n" % (author, clock.time() if time is None else time, message)
        return self.hash_object(head.encode(), "commit")

    def read_commit(self, oid):
        kind, data = self.read_object(oid)
        if kind != "commit":
            raise SnapError("not a commit: %s" % oid)
        head, message = data.decode().split("\n\n", 1)
        out = {"oid": oid, "parents": [], "message": message[:-1]}
        for line in head.splitlines():
            key, value = line.split(" ", 1)
            if key == "parent":
                out["parents"].append(value)
            else:
                out[key] = int(value) if key == "time" else value
        return out

    def files_of(self, oid):
        return trees.read(self, self.read_commit(oid)["tree"]) if oid else {}

    def head_files(self):
        return self.files_of(self.head())

    def commit(self, message, author="anon", time=None):
        state = self.state()
        if state["conflicts"]:
            raise SnapError("unresolved conflicts")
        head, merging = self.head(), self.read_text("MERGE_HEAD")
        if not merging and state["files"] == self.head_files():
            raise SnapError("nothing to commit")
        parents = [p for p in (head, merging) if p]
        oid = self.make_commit(self.write_tree(), parents, message, author, time)
        self.move_head(oid, "commit")
        self.forget_merge()
        return oid

    def ancestors(self, oid):
        seen, todo = {}, [oid] if oid else []
        while todo:
            o = todo.pop()
            if o not in seen:
                seen[o] = self.read_commit(o)
                todo += seen[o]["parents"]
        return seen

    def log(self, rev="HEAD"):
        if rev == "HEAD" and self.head() is None:
            return []
        start = self.resolve(rev)
        all_ = self.ancestors(start)
        children = {o: 0 for o in all_}
        for c in all_.values():
            for p in c["parents"]:
                children[p] += 1
        ready = [(-all_[start]["time"], start)]
        out = []
        while ready:
            _, o = heapq.heappop(ready)
            out.append(all_[o])
            for p in all_[o]["parents"]:
                children[p] -= 1
                if not children[p]:
                    heapq.heappush(ready, (-all_[p]["time"], p))
        return out

    def require_clean(self):
        s = self.status()
        if s["staged"] or s["unstaged"] or s["conflicts"] or self.read_text("MERGE_HEAD"):
            raise SnapError("uncommitted changes")

    def switch_files(self, target):
        """Makes the working folder and the index those of the files `target`."""
        old = self.index()
        for p, oid in target.items():
            if p not in old and p in self.files() and self.oid_of(p) != oid:
                raise SnapError("would overwrite untracked file: %s" % p)
        for p in old:
            if p not in target:
                self.delete(p)
        for p, oid in target.items():
            self.put_file(p, self.read_object(oid)[1])
        self.save(target)

    def checkout(self, rev):
        self.require_clean()
        oid = self.resolve(rev)
        old = self.head()
        self.switch_files(self.files_of(oid))
        self.write_text("ref: refs/heads/" + rev if rev in self.refs() else oid, "HEAD")
        self.note(old, oid, "checkout")
