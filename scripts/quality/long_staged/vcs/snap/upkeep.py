"""gc, counting and fsck."""
import hashlib
import os
import shutil

from . import pack, trees
from .errors import SnapError


class Upkeep:
    def roots(self):
        out = [self.head(), self.read_text("MERGE_HEAD")]
        out += list(self.refs().values()) + list(self.refs("remotes").values())
        out += [o for old, new, _ in self.reflog() for o in (old, new)]
        return [o for o in out if o]

    def reachable(self, roots, blobs=()):
        """(oids reached, oids that could not be read)."""
        seen, bad = set(), []
        todo = [(o, "commit") for o in roots] + [(o, "blob") for o in blobs]
        while todo:
            oid, kind = todo.pop()
            if oid in seen:
                continue
            seen.add(oid)
            try:
                if kind == "commit":
                    c = self.read_commit(oid)
                    todo += [(p, "commit") for p in c["parents"]] + [(c["tree"], "tree")]
                elif kind == "tree":
                    todo += [(o, k) for k, o, _ in trees.entries(self, oid)]
                else:
                    self.read_object(oid)
            except SnapError as e:
                bad.append(str(e))
        return seen, bad

    def gc(self):
        keep, bad = self.reachable(self.roots(), self.index().values())
        if bad:
            raise SnapError(sorted(bad)[0])
        objects = {o: self.read_raw(o) for o in keep}
        name = "pack-" + hashlib.sha1("".join(sorted(objects)).encode()).hexdigest()
        fresh = self.path("objects", "fresh")
        pack.write(fresh, name, objects)
        shutil.rmtree(self.path("objects", "pack"), ignore_errors=True)
        os.rename(fresh, self.path("objects", "pack"))
        for oid in self.loose():
            os.remove(self.loose_path(oid))

    def count_objects(self):
        return {"loose": len(self.loose()), "packed": len(self.packed())}

    def fsck(self):
        _, bad = self.reachable(self.roots(), self.index().values())
        for oid in self.loose():
            try:
                self.read_object(oid)
            except SnapError as e:
                bad.append(str(e))
        return sorted({b.replace("no such object", "missing object") for b in bad})
