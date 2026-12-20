TITLE = "packing, counting and checking"
SPEC = r'''
- `repo.gc()` puts every reachable object into one pack under `.snap/objects/pack/` (its format is yours) and
  removes all loose objects and older packs; unreachable objects are gone. Reachable: from HEAD, every branch and
  remote branch, a merge in progress, every id in the reflog, and every blob of the index. A reachable object that
  cannot be read: gc raises its error and removes nothing.
- The pack is small: similar objects are stored as differences from one another. Forty versions of a 1500-line file
  that differ in a few lines each take little more room than one: all of `.snap` stays under 220000 bytes for them
  (60 kB a version, its lines unlike one another).
- Everything else (read_object, resolve, checkout, log, merge ...) works the same from a pack, and new objects are
  loose again until the next gc. Storing an object that is packed makes no loose copy.
- `repo.count_objects()` -> `{"loose": n, "packed": m}`.
- `repo.fsck()` -> a sorted list of problems, `[]` when sound: `missing object <id>` and `corrupt object <id>`, for
  everything reachable and every loose object.
'''

import hashlib
import os


def put(path, text):
    with open(path, "w") as f:
        f.write(text)


def versions(r, n=40):
    body = ["%s\n" % hashlib.sha256(b"%d" % i).hexdigest()[:40] for i in range(1500)]
    out = []
    for v in range(n):
        for k in range(5):
            body[(v * 131 + k * 37) % 1500] = "version %d change %d\n" % (v, k)
        put("big", "".join(body))
        r.add("big")
        out.append((r.commit("v%d" % v, time=v + 1), "".join(body)))
    return out


def room():
    return sum(os.path.getsize(os.path.join(f, n)) for f, _, names in os.walk(".snap") for n in names)


@check
def small_and_complete():
    from snap import Repo
    r = Repo.init(".")
    made = versions(r)
    before = r.count_objects()
    eq(before, {"loose": 120, "packed": 0})
    r.gc()
    eq(r.count_objects(), {"loose": 0, "packed": 120})
    assert room() < 220000, ".snap is %d bytes after gc, to be under 220000" % room()
    for oid, body in (made[0], made[17], made[39]):
        r.checkout(oid)
        with open("big") as f:
            eq(f.read() == body, True, "the file of an old version")
    eq(len(r.log("main")), 40)
    eq(r.fsck(), [])


@check
def unreachable_goes():
    from snap import Repo, SnapError
    r = Repo.init(".")
    versions(r, 2)
    lost = r.hash_object(b"nobody points here")
    staged = r.hash_object(b"in the index")
    put("s", "in the index")
    r.add("s")
    r.gc()
    raises(SnapError, "no such object " + lost, r.read_object, lost)
    eq(r.read_object(staged), ("blob", b"in the index"))


@check
def reflog_keeps():
    from snap import Repo
    r = Repo.init(".")
    made = versions(r, 3)
    r.reset(made[0][0], "hard")
    r.gc()
    eq(r.read_commit(made[2][0])["message"], "v2")


@check
def after_gc():
    from snap import Repo
    r = Repo.init(".")
    versions(r, 3)
    r.gc()
    r.hash_object(r.read_object(r.head())[1], "commit")
    eq(r.count_objects()["loose"], 0)
    put("n", "new\n")
    r.add("n")
    r.commit("more", time=50)
    eq(r.count_objects()["loose"], 3)
    r.gc()
    r.gc()
    eq((r.count_objects()["loose"], [c["message"] for c in r.log()][:2], r.fsck()), (0, ["more", "v2"], []))
    eq(r.resolve(r.head()[:8]), r.head())


@check
def fsck_finds_damage():
    from snap import Repo, SnapError
    r = Repo.init(".")
    put("a", "1\n")
    put("b", "2\n")
    r.add(".")
    r.commit("one", time=1)
    a, b = r.index()["a"], r.index()["b"]
    os.remove(".snap/objects/%s/%s" % (a[:2], a[2:]))
    path = ".snap/objects/%s/%s" % (b[:2], b[2:])
    os.chmod(path, 0o644)
    with open(path, "wb") as f:
        f.write(b"junk")
    eq(r.fsck(), sorted(["missing object " + a, "corrupt object " + b]))
    before = r.count_objects()
    try:
        r.gc()
    except SnapError:
        pass
    else:
        raise AssertionError("gc packed a damaged repository")
    eq(r.count_objects(), before)
