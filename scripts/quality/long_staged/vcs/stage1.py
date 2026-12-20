PACKAGE = "snap"
TITLE = "the object store"
SPEC = r'''
Build `snap/`, a small version control system: a Python 3 package, standard library only (never run git). This
project has 8 stages; each adds to the ones before, and every earlier stage keeps being checked. No module of the
package may have more than 200 lines, so split the work into files.

`from snap import Repo, SnapError`. Every failure below raises SnapError with exactly the str() given.
- `Repo.init(path)` makes `path/.snap/` and returns a Repo; a folder that has one: `already a repository`.
- `Repo(path)` opens one; no `.snap` there: `not a repository`.
- `repo.hash_object(data, kind="blob")` stores bytes and returns the id: the sha1 hex of
  `b"<kind> <len>\0" + data`. The loose object is the zlib compression of exactly those bytes, in
  `.snap/objects/<first 2 hex>/<other 38>`. Storing the same again changes nothing.
- `repo.read_object(id)` returns `(kind, data)`. Unknown id: `no such object <id>`; a file that does not decompress
  or does not hash to its id: `corrupt object <id>`.
'''

import hashlib
import os
import zlib


def make():
    from snap import Repo
    return Repo.init(".")


@check
def init_and_open():
    from snap import Repo, SnapError
    raises(SnapError, "not a repository", Repo, ".")
    make()
    assert os.path.isdir(".snap/objects")
    Repo(".")
    raises(SnapError, "already a repository", Repo.init, ".")


@check
def known_ids():
    r = make()
    eq(r.hash_object(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a")
    eq(r.hash_object(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391")


@check
def layout():
    r = make()
    data = bytes(range(256)) * 9
    oid = r.hash_object(data)
    with open(".snap/objects/%s/%s" % (oid[:2], oid[2:]), "rb") as f:
        eq(zlib.decompress(f.read()), b"blob 2304\0" + data)
    eq(r.hash_object(data), oid)


@check
def read_back():
    from snap import Repo
    r = make()
    oid = r.hash_object(b"some tree", "tree")
    eq(Repo(".").read_object(oid), ("tree", b"some tree"))


@check
def bad_objects():
    from snap import SnapError
    r = make()
    missing = "0" * 40
    raises(SnapError, "no such object " + missing, r.read_object, missing)
    oid = r.hash_object(b"abc")
    path = ".snap/objects/%s/%s" % (oid[:2], oid[2:])
    for junk in (b"junk", zlib.compress(b"blob 3\0abd")):
        os.chmod(path, 0o644)
        with open(path, "wb") as f:
            f.write(junk)
        raises(SnapError, "corrupt object " + oid, r.read_object, oid)
