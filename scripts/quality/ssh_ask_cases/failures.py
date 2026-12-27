"""A window that cannot come to its host says why, and what is to be done."""

import pathlib
import sys

# What ssh asks through (`cargo build -p ca-cli`). The tests' program lies somewhere under the folder it is in.
PROGRAM = next((str(p / "code-arena") for p in pathlib.Path(sys.argv[3]).parents if (p / "code-arena").is_file()), "")

SAYS_ITS_VERSION = "#!/bin/sh\n[ \"$1\" = --version ] && { echo \"code-arena VERSION\"; exit 0; }\n"


def version(window):
    """The version the window looks for, as it says itself."""
    said = next(m["error"] for m in window.messages if "has no Code Arena " in m.get("error", ""))
    return said.split("has no Code Arena ")[1].split()[0].rstrip(",.")


def lines(host):
    """The ssh of each link the window made (not those that ask this computer's ssh of itself)."""
    return [r for r in host.runs() if "echo ca_sh" in r]


def waits(window, *words):
    """The window waits for the person, and says `words`."""
    said = window.link("failed")["error"]
    for w in words:
        check(w in said, f"'{w}' is not in: {said}")


@case
def a_key_not_seen_before(host):
    window = Window(host, program=PROGRAM)
    asked = window.until(lambda m: m["type"] == "remote_ask", "the window is asked about the key")
    check(asked["kind"] == "key" and "box" in asked["title"] and "SHA256:" in asked["text"], str(asked))
    window.say({"type": "remote_answer", "n": asked["n"], "answer": "no"})
    waits(window, "cancelled")
    check(len(lines(host)) == 1, f"one ssh, and it waits: {host.runs()}")
    check(not (host.dir / "known").read_text(), "a key was taken that nobody said yes to")
    host.trusted()
    window.say({"type": "remote_reconnect"})
    waits(window, "has no Code Arena")
    window.close()


@case
def a_host_that_asks_for_a_password(host):
    host.trusted().configure(key=None)
    window = Window(host, program=PROGRAM)
    asked = window.until(lambda m: m["type"] == "remote_ask", "the window is asked for the password")
    check(asked["kind"] == "password" and not asked["again"], str(asked))
    window.say({"type": "remote_answer", "n": asked["n"], "cancel": True})
    waits(window, "cancelled")
    check(host.password not in str(window.messages), "a password was said")
    window.close()


@case
def no_build_of_this_version_for_the_host(host, window):
    waits(window, "has no Code Arena", "linux-x64-static", str(host.dir / "builds"))


@case
def a_host_whose_name_is_not_found(host):
    host.configure(name="no-such-host.invalid")
    window = Window(host)
    m = window.link("lost")
    check("is not a host this computer can find" in m["error"], m["error"])
    check(m["retry_in"] >= 1, "it is tried again after a while")
    window.close()


@case
def a_home_that_cannot_be_written(host):
    host.trusted()
    host.root("chown root:root /config && chmod 755 /config")
    window = Window(host)
    window.link("failed")
    build = host.dir / "builds" / f"code-arena-{version(window)}-linux-x64-static"
    build.write_text(SAYS_ITS_VERSION)
    window.say({"type": "remote_reconnect"})
    window.until(lambda m: m["type"] == "remote_connect" and m["status"] == "install", "the build is offered")
    window.say({"type": "remote_install", "host": "box"})
    waits(window, "could not be put on box", "denied")
    window.close()


@case
def a_program_that_ends_at_once_every_time(host):
    host.trusted()
    window = Window(host)
    window.link("failed")
    host.put("/usr/local/bin/code-arena", SAYS_ITS_VERSION.replace("VERSION", version(window))
             + "echo 'the session store: unable to open database file: '$$ >&2\nexit 1\n")
    before = len(lines(host))
    window.say({"type": "remote_reconnect"})
    waits(window, "unable to open database file", "3 times")
    # Started three times, each on one ssh, and then no more by itself.
    check(len(lines(host)) - before == 3, f"{host.runs()[before:]}")
    window.close()
