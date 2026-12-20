"""Trees: one level of a folder each."""


def write(repo, files):
    """files: path -> blob oid. Gives the oid of the top tree."""
    here, below = {}, {}
    for path, oid in files.items():
        name, slash, rest = path.partition("/")
        if slash:
            below.setdefault(name, {})[rest] = oid
        else:
            here[name] = ("100644", "blob", oid)
    for name, inner in below.items():
        here[name] = ("040000", "tree", write(repo, inner))
    text = "".join("%s %s %s\t%s\n" % (here[n] + (n,)) for n in sorted(here))
    return repo.hash_object(text.encode(), "tree")


def entries(repo, oid):
    data = repo.read_object(oid)[1].decode()
    for line in data.splitlines():
        head, name = line.split("\t", 1)
        yield head.split()[1], head.split()[2], name


def read(repo, oid, prefix=""):
    """The files of a tree: path -> blob oid."""
    out = {}
    for kind, child, name in entries(repo, oid):
        if kind == "tree":
            out.update(read(repo, child, prefix + name + "/"))
        else:
            out[prefix + name] = child
    return out
