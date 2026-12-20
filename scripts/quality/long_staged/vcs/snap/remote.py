"""Another repository in a folder: clone, fetch, push and pull."""
from .errors import SnapError


class Remote:
    def remote(self):
        url = self.read_text("remote")
        if url is None:
            raise SnapError("no remote")
        return type(self)(url)

    def take(self, source, roots):
        keep, _ = source.reachable(roots)
        have = self.known()
        for oid in keep - have:
            kind, data = source.read_object(oid)
            self.hash_object(data, kind)

    def fetch(self):
        other = self.remote()
        heads = other.refs()
        self.take(other, list(heads.values()))
        for name, oid in heads.items():
            self.write_text(oid, "refs", "remotes", "origin", name)

    def push(self, branch=None):
        other = self.remote()
        branch = branch or self.current()
        mine = self.refs().get(branch)
        if mine is None:
            raise SnapError("unknown revision: %s" % branch)
        theirs = other.refs().get(branch)
        if theirs == mine:
            return "up-to-date"
        if theirs is not None and theirs not in self.ancestors(mine):
            raise SnapError("non-fast-forward")
        checked_out = other.current() == branch
        if checked_out:
            try:
                other.require_clean()
            except SnapError:
                raise SnapError("remote has uncommitted changes") from None
        other.take(self, [mine])
        if checked_out:
            other.switch_files(other.files_of(mine))
        other.write_text(mine, "refs", "heads", branch)
        self.write_text(mine, "refs", "remotes", "origin", branch)
        return "pushed"

    def pull(self, author="anon", time=None):
        self.fetch()
        return self.merge("origin/" + self.current(), author, time)
