"""The object store: loose objects, and reading from packs."""
import hashlib
import os
import zlib

from . import pack
from .errors import SnapError


def frame(kind, data):
    return b"%s %d\0" % (kind.encode(), len(data)) + data


class Objects:
    def path(self, *parts):
        return os.path.join(self.dir, *parts)

    def loose_path(self, oid):
        return self.path("objects", oid[:2], oid[2:])

    def hash_object(self, data, kind="blob"):
        raw = frame(kind, data)
        oid = hashlib.sha1(raw).hexdigest()
        if not os.path.exists(self.loose_path(oid)) and oid not in self.packed():
            self.write_file(self.loose_path(oid), zlib.compress(raw))
        return oid

    def write_file(self, path, data):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        with open(path + ".tmp", "wb") as f:
            f.write(data)
        os.replace(path + ".tmp", path)

    def packed(self):
        return pack.index(self.path("objects", "pack"))

    def loose(self):
        root = self.path("objects")
        return sorted(d + f for d in os.listdir(root) if len(d) == 2 for f in os.listdir(os.path.join(root, d)))

    def read_raw(self, oid):
        try:
            with open(self.loose_path(oid), "rb") as f:
                return zlib.decompress(f.read())
        except FileNotFoundError:
            found = self.packed().get(oid)
            if found is None:
                raise SnapError("no such object %s" % oid) from None
            return pack.read(found, self.packed())
        except zlib.error:
            raise SnapError("corrupt object %s" % oid) from None

    def read_object(self, oid):
        raw = self.read_raw(oid)
        if hashlib.sha1(raw).hexdigest() != oid:
            raise SnapError("corrupt object %s" % oid)
        head, data = raw.split(b"\0", 1)
        return head.split()[0].decode(), data

    def known(self):
        return set(self.loose()) | set(self.packed())
