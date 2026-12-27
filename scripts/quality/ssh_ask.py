"""What ssh_ask.sh runs (its first lines say what it checks): a host in a container, a window without its window, and the
cases, which are the functions marked `@case` in the files of `ssh_ask_cases`. A file there has `case`, `check`, `waited`,
`Host` and `Window` as this one does."""

import inspect
import json
import os
import pathlib
import queue
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time

ENGINE, IMAGE, TESTS, FOLDER = sys.argv[1:5]
# The program for the host: one that runs there.
REAL = os.environ.get("HOST_PROGRAM", "")
HERE = "this-computer"
MOST = 60
PLAYED = "remote_window::rig::a_window_spoken_to_over_its_input_and_output"


class Failed(Exception):
    pass


class NotHere(Exception):
    """The case cannot be run with what there is."""


def check(so, what):
    if not so:
        raise Failed(what)


def waited(done, what, most=MOST):
    end = time.monotonic() + most
    while not (got := done()):
        check(time.monotonic() < end, f"never: {what}")
        time.sleep(0.05)
    return got


def run(*words, **more):
    return subprocess.run([str(w) for w in words], capture_output=True, text=True, **more)


class Host:
    """sshd in a container of its own, for one case. `box` is its name in the case's ssh configuration, `dir` the case's
    folder on this computer, `home` the person's home on the host. The person's password there is `password`."""

    user, home, password = "sara", "/config", "made-up-words-1"

    def __init__(self, dir):
        self.dir, self.id = dir, None
        for name in ("key", "other"):
            run("ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "", "-f", dir / name, check=True)
        (dir / "known").touch()
        (dir / "builds").mkdir()
        (dir / "arena").mkdir()

    def start(self):
        started = run(ENGINE, "run", "--rm", "-d", "-p", "127.0.0.1::2222", "-e", f"USER_NAME={self.user}",
                      "-e", "PASSWORD_ACCESS=true", "-e", f"USER_PASSWORD={self.password}",
                      "-e", "PUBLIC_KEY=" + (self.dir / "key.pub").read_text().strip(), IMAGE)
        check(started.returncode == 0, "the container did not start: " + started.stderr[-500:])
        self.id = started.stdout.strip()
        self.port = int(run(ENGINE, "port", self.id, "2222/tcp", check=True).stdout.split()[0].rsplit(":", 1)[1])
        return self.ready()

    def ready(self):
        """It answers with a key of its own, and lets the person in with theirs."""
        self.configure()
        # The first answers come before the person's name and key are set up there.
        plain = ["ssh", "-F", self.dir / "config", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=no",
                 "-o", "UserKnownHostsFile=/dev/null", "-o", f"IdentityFile={self.dir}/key", "box", "true"]
        waited(lambda: run(*plain).returncode == 0, "the host takes the key")
        keys = run("ssh-keyscan", "-p", self.port, "127.0.0.1").stdout
        check("ssh-ed25519" in keys, "the host says no key of its own")
        self.keys = keys
        return self

    def configure(self, *lines, key="key", name="127.0.0.1"):
        """The case's ssh configuration, `lines` first in it. `key`: the file signed in with (None: none)."""
        own = [f"HostName {name}", f"Port {self.port}", f"User {self.user}", "IdentitiesOnly yes",
               f"IdentityFile {self.dir / key}" if key else "PubkeyAuthentication no",
               "IdentityAgent none", f"UserKnownHostsFile {self.dir}/known", "GlobalKnownHostsFile /dev/null",
               "StrictHostKeyChecking ask"]
        (self.dir / "config").write_text("Host box\n" + "".join(f"  {x}\n" for x in [*lines, *own]))

    def trusted(self):
        """The host's key is one the person has seen."""
        (self.dir / "known").write_text(self.keys)
        return self

    def inside(self, script):
        """The words that run `script` on the host as root."""
        return [ENGINE, "exec", "-i", self.id, "sh", "-c", script]

    def root(self, script):
        done = run(*self.inside(script), stdin=subprocess.DEVNULL)
        check(done.returncode == 0, f"on the host: {script}: {done.stderr[-300:]}")
        return done.stdout

    def put(self, path, text):
        """A program put on the host at `path`."""
        done = run(*self.inside(f'mkdir -p "$(dirname {path})" && cat > {path} && chmod 755 {path}'), input=text)
        check(done.returncode == 0, f"{path} could not be put on the host: {done.stderr[-300:]}")

    def program_there(self):
        """The real program on the host's PATH."""
        if not REAL:
            raise NotHere("HOST_PROGRAM names no program that runs on the host")
        with open(REAL, "rb") as f:
            done = subprocess.run(self.inside("cat > /usr/local/bin/code-arena && chmod 755 /usr/local/bin/code-arena"),
                                  stdin=f, capture_output=True, text=True)
        check(done.returncode == 0, f"the program could not be put on the host: {done.stderr[-300:]}")
        self.root("/usr/local/bin/code-arena --version")

    def said(self):
        """What sshd wrote down."""
        return self.root("cat /config/logs/openssh/current; true")

    def runs(self):
        """How each ssh of the window's was started, one a line."""
        at = self.dir / "runs"
        return at.read_text().splitlines() if at.exists() else []

    def stop(self):
        if self.id:
            run(ENGINE, "rm", "-f", self.id)


class Here(Host):
    """This computer as the host, with a person made for it: for a machine that is thrown away after."""

    PROGRAM = "/usr/local/bin/code-arena"

    def inside(self, script):
        return [*([] if os.geteuid() == 0 else ["sudo", "-n"]), "sh", "-c", script]

    def start(self):
        there = run("id", self.user).returncode == 0 or any(map(os.path.exists, (self.home, self.PROGRAM)))
        check(not there, f"{self.user}, {self.home} or {self.PROGRAM} is on this computer already")
        self.id = "here"
        with socket.create_server(("127.0.0.1", 0)) as s:
            self.port = s.getsockname()[1]
        keys, logs = f"{self.home}/keys", f"{self.home}/logs/openssh"
        config = (f"ListenAddress 127.0.0.1:{self.port}\nHostKey {keys}/host\nPidFile {keys}/pid\nUsePAM yes\n"
                  "PasswordAuthentication yes\nAllowTcpForwarding no\nLogLevel VERBOSE\nMaxStartups 100\n")
        self.root(f"useradd -M -d {self.home} -s /bin/bash {self.user}\nmkdir -p {self.home}/.ssh {keys} {logs} /run/sshd\n"
                  f"echo '{(self.dir / 'key.pub').read_text().strip()}' > {self.home}/.ssh/authorized_keys\n"
                  f"chown -R {self.user} {self.home}; chown -R root {keys}; chmod 700 {self.home}/.ssh {keys}\n"
                  f"ssh-keygen -q -t ed25519 -N '' -C '' -f {keys}/host")
        done = run(*self.inside("chpasswd"), input=f"{self.user}:{self.password}\n")
        check(done.returncode == 0, f"no password could be set: {done.stderr[-300:]}")
        self.put(f"{keys}/config", config)
        self.root(f"{shutil.which('sshd', path='/usr/sbin:/sbin:' + os.environ['PATH'])} -f {keys}/config "
                  f"-E {logs}/current")
        return self.ready()

    def stop(self):
        if self.id:
            run(*self.inside(f"kill \"$(cat {self.home}/keys/pid)\"; ps -u {self.user} -o pid= | xargs -r kill -9; sleep 1; "
                             f"userdel {self.user}; rm -rf {self.home} {self.PROGRAM}"))


class Window:
    """A window on `host`, played: `messages` has all that was said to it."""

    def __init__(self, host, /, **first):
        dir = host.dir
        ssh = dir / "ssh"
        # (A command of several lines in one, its own backslashes left as they are.)
        ssh.write_text(f"#!/bin/sh\nprintf '%s\\n' \"$(printf %s \"$*\" | tr '\\n' ' ')\" >> '{dir}/runs'\n"
                       f"exec {shutil.which('ssh')} -F '{dir}/config' \"$@\"\n")
        ssh.chmod(0o755)
        env = {k: v for k, v in os.environ.items() if k in ("PATH", "LANG", "TMPDIR")}
        env |= {"HOME": str(dir), "CODE_ARENA_HOME": str(dir / "arena"), "CODE_ARENA_SSH": str(ssh),
                "CODE_ARENA_REMOTE_BUILDS": str(dir / "builds")}
        self.process = subprocess.Popen([TESTS, "--exact", PLAYED, "--ignored", "--nocapture"], env=env, cwd=dir, text=True,
                                        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=open(dir / "window.log", "a"))
        self.messages, self.new = [], queue.Queue()
        threading.Thread(target=self.read, daemon=True).start()
        self.say({"host": "box", **first})

    def read(self):
        for line in self.process.stdout:
            if line.startswith("{"):
                m = json.loads(line)
                self.messages.append(m)
                self.new.put(m)
        self.new.put(None)

    def say(self, message):
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def until(self, done, what, most=MOST):
        """The next message that `done` is true of; those before it are passed over."""
        end = time.monotonic() + most
        while True:
            try:
                m = self.new.get(timeout=max(0.0, end - time.monotonic()))
            except queue.Empty:
                m = None
            check(m is not None, f"never: {what}; last said: {self.messages[-3:]}")
            if done(m):
                return m

    def link(self, state, most=MOST):
        return self.until(lambda m: m["type"] == "remote_link" and m["state"] == state, f"the link is {state}", most)

    def close(self):
        """The window is closed: its process goes by itself."""
        self.process.stdin.close()
        try:
            self.process.wait(30)
        except subprocess.TimeoutExpired:
            self.process.kill()
            raise Failed("the window's process did not end")


ALL = []


def case(f):
    """`f(host)` is a case; `f(host, window)` one that begins with the window on a host whose key is known."""
    ALL.append(f)
    return f


def tried(f, dir):
    host, window = (Here if IMAGE == HERE else Host)(dir), None
    try:
        host.start()
        if len(inspect.signature(f).parameters) > 1:
            window = Window(host.trusted())
            f(host, window)
            window.close()
        else:
            f(host)
        return None
    except NotHere as e:
        return e
    except Failed as e:
        return str(e)
    except Exception as e:  # A mistake in one case is that case's.
        return f"{type(e).__name__}: {e}"
    finally:
        if window and window.process.poll() is None:
            window.process.kill()
        host.stop()


def main():
    for file in sorted(pathlib.Path(FOLDER).glob("*.py")):
        exec(compile(file.read_text(), str(file), "exec"),
             {"case": case, "check": check, "waited": waited, "run": run, "Host": Host, "Window": Window})
    named = os.environ.get("CASES", "").split()
    unknown = set(named) - {f.__name__ for f in ALL}
    check(not unknown, f"no such case: {' '.join(sorted(unknown))}")
    top = pathlib.Path(tempfile.mkdtemp(prefix="ssh-ask-"))
    failed = 0
    for f in ALL:
        if named and f.__name__ not in named:
            continue
        dir = top / f.__name__
        dir.mkdir()
        why = tried(f, dir)
        failed += isinstance(why, str)
        word = "ok" if why is None else "FAILED" if isinstance(why, str) else "not run"
        print(f"{word:8}{f.__name__}" + (f": {why}" if why else ""), flush=True)
    if os.environ.get("KEEP"):
        print(f"kept: {top}")
    else:
        shutil.rmtree(top)
    return 1 if failed else 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Failed as e:
        sys.exit(f"ssh_ask: {e}")
