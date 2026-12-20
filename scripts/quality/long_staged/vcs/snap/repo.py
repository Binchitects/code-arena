"""A repository: a folder with .snap/ in it."""
import os

from .commits import Commits
from .diff import Diffs
from .errors import SnapError
from .history import History
from .merge import Merges
from .objects import Objects
from .refs import Refs
from .remote import Remote
from .upkeep import Upkeep
from .work import Work


class Repo(Objects, Work, Refs, Commits, Diffs, Merges, History, Upkeep, Remote):
    def __init__(self, path):
        self.root = os.path.abspath(path)
        self.dir = os.path.join(self.root, ".snap")
        if not os.path.isfile(os.path.join(self.dir, "HEAD")):
            raise SnapError("not a repository")

    @classmethod
    def init(cls, path):
        folder = os.path.join(path, ".snap")
        if os.path.exists(folder):
            raise SnapError("already a repository")
        for sub in ("objects", "refs/heads", "refs/remotes"):
            os.makedirs(os.path.join(folder, sub))
        with open(os.path.join(folder, "HEAD"), "w") as f:
            f.write("ref: refs/heads/main\n")
        return cls(path)

    @classmethod
    def clone(cls, source, target):
        other = cls(source)
        if os.path.isdir(target) and os.listdir(target):
            raise SnapError("target is not empty")
        repo = cls.init(target)
        repo.write_text(other.root, "remote")
        repo.fetch()
        branch = other.current() or "main"
        repo.write_text("ref: refs/heads/" + branch, "HEAD")
        oid = other.refs().get(branch)
        if oid:
            repo.write_text(oid, "refs", "heads", branch)
            repo.restore(repo.files_of(oid))
        return repo
