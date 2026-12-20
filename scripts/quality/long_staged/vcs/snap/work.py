"""The working folder and the index."""
import fnmatch
import hashlib
import json
import os

from . import trees
from .errors import SnapError
from .objects import frame


class Work:
    def state(self):
        try:
            with open(self.path("index")) as f:
                return json.load(f)
        except FileNotFoundError:
            return {"files": {}, "conflicts": []}

    def save(self, files, conflicts=()):
        self.write_file(self.path("index"), json.dumps({"files": files, "conflicts": sorted(conflicts)}).encode())

    def index(self):
        return self.state()["files"]

    def full(self, path):
        return os.path.join(self.root, *path.split("/"))

    def patterns(self):
        try:
            with open(self.full(".snapignore")) as f:
                return [p.strip() for p in f if p.strip() and not p.startswith("#")]
        except FileNotFoundError:
            return []

    def ignored(self, path):
        parts = path.split("/")
        for p in self.patterns():
            if p.endswith("/"):
                if p[:-1] in parts[:-1]:
                    return True
            elif fnmatch.fnmatchcase(path if "/" in p else parts[-1], p):
                return True
        return False

    def files(self):
        out = []
        for folder, dirs, names in os.walk(self.root):
            dirs[:] = [d for d in dirs if d != ".snap"]
            rel = os.path.relpath(folder, self.root)
            prefix = "" if rel == "." else rel.replace(os.sep, "/") + "/"
            out += [prefix + n for n in names]
        return sorted(out)

    def contents(self, path):
        with open(self.full(path), "rb") as f:
            return f.read()

    def oid_of(self, path):
        return hashlib.sha1(frame("blob", self.contents(path))).hexdigest()

    def add(self, *paths):
        state = self.state()
        files, conflicts = state["files"], set(state["conflicts"])
        present = self.files()
        for path in paths:
            path = os.path.normpath(path).replace(os.sep, "/")

            def under(p):
                return path == "." or p == path or p.startswith(path + "/")
            found = [p for p in present if under(p) and (p in files or not self.ignored(p))]
            gone = [p for p in set(files) | conflicts if under(p) and p not in present]
            if not found and not gone and path != "." and not os.path.exists(self.full(path)):
                raise SnapError("no such path: %s" % path)
            for p in found:
                files[p] = self.hash_object(self.contents(p))
                conflicts.discard(p)
            for p in gone:
                files.pop(p, None)
                conflicts.discard(p)
        self.save(files, conflicts)

    def remove(self, path):
        state = self.state()
        if path not in state["files"]:
            raise SnapError("not tracked: %s" % path)
        del state["files"][path]
        self.delete(path)
        self.save(state["files"], set(state["conflicts"]) - {path})

    def delete(self, path):
        if os.path.exists(self.full(path)):
            os.remove(self.full(path))
        folder = os.path.dirname(self.full(path))
        while folder != self.root and os.path.isdir(folder) and not os.listdir(folder):
            os.rmdir(folder)
            folder = os.path.dirname(folder)

    def put_file(self, path, data):
        os.makedirs(os.path.dirname(self.full(path)), exist_ok=True)
        with open(self.full(path), "wb") as f:
            f.write(data)

    def write_tree(self):
        return trees.write(self, self.index())

    def status(self):
        state = self.state()
        files, conflicts = state["files"], set(state["conflicts"])
        head = self.head_files()
        present = set(self.files())
        staged, unstaged = {}, {}
        for p in set(head) | set(files):
            if p not in conflicts and head.get(p) != files.get(p):
                staged[p] = "new" if p not in head else "deleted" if p not in files else "modified"
        for p, oid in files.items():
            if p in conflicts:
                continue
            if p not in present:
                unstaged[p] = "deleted"
            elif self.oid_of(p) != oid:
                unstaged[p] = "modified"
        untracked = sorted(p for p in present - set(files) - conflicts if not self.ignored(p))
        return {"staged": staged, "unstaged": unstaged, "untracked": untracked, "conflicts": sorted(conflicts)}
