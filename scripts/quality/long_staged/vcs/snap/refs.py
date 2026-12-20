"""HEAD, branches, the reflog and the names of revisions."""
import json
import os
import re

from .errors import SnapError


class Refs:
    def read_text(self, *parts):
        try:
            with open(self.path(*parts)) as f:
                return f.read().strip()
        except (FileNotFoundError, IsADirectoryError):
            return None

    def write_text(self, value, *parts):
        self.write_file(self.path(*parts), (value + "\n").encode())

    def current(self):
        head = self.read_text("HEAD")
        return head[len("ref: refs/heads/"):] if head.startswith("ref: ") else None

    def head(self):
        branch = self.current()
        return self.read_text("refs", "heads", branch) if branch else self.read_text("HEAD")

    def move_head(self, oid, what):
        old = self.head()
        branch = self.current()
        if branch:
            self.write_text(oid, "refs", "heads", branch)
        else:
            self.write_text(oid, "HEAD")
        self.note(old, oid, what)

    def note(self, old, new, what):
        if old != new:
            with open(self.path("reflog"), "a") as f:
                f.write(json.dumps([old, new, what]) + "\n")

    def reflog(self):
        try:
            with open(self.path("reflog")) as f:
                return [tuple(json.loads(line)) for line in f]
        except FileNotFoundError:
            return []

    def refs(self, kind="heads"):
        root = self.path("refs", kind)
        out = {}
        for folder, _, names in os.walk(root):
            for n in names:
                name = os.path.relpath(os.path.join(folder, n), root).replace(os.sep, "/")
                out[name] = self.read_text("refs", kind, name)
        return out

    def branches(self):
        return sorted(self.refs()), self.current()

    def branch(self, name, rev="HEAD"):
        if self.head() is None:
            raise SnapError("no commits yet")
        if name in self.refs():
            raise SnapError("branch exists: %s" % name)
        self.write_text(self.resolve(rev), "refs", "heads", name)

    def resolve(self, rev):
        m = re.match(r"^(.*?)((?:~\d*|\^)*)$", rev)
        name, steps = m.group(1), m.group(2)
        oid = self.named(name, rev)
        for step in re.findall(r"~\d*|\^", steps):
            for _ in range(int(step[1:] or 1) if step[0] == "~" else 1):
                parents = self.read_commit(oid)["parents"]
                if not parents:
                    raise SnapError("unknown revision: %s" % rev)
                oid = parents[0]
        return oid

    def named(self, name, rev):
        if name == "HEAD" and self.head():
            return self.head()
        for table in (self.refs(), self.refs("remotes")):
            if name in table:
                return table[name]
        if re.match(r"^[0-9a-f]{4,40}$", name):
            found = [o for o in self.known() if o.startswith(name)]
            if len(found) > 1:
                found = [o for o in found if self.read_object(o)[0] == "commit"]
                if len(found) != 1:
                    raise SnapError("ambiguous revision: %s" % rev)
            if found:
                return found[0]
        raise SnapError("unknown revision: %s" % rev)
