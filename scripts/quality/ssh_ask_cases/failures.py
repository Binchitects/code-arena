"""A window that cannot come to its host says why, and what is to be done."""

SAYS_ITS_VERSION = "#!/bin/sh\n[ \"$1\" = --version ] && { echo \"code-arena VERSION\"; exit 0; }\n"


def version(window):
    """The version the window looks for, as the way it looked on the host has it."""
    looked = "\n".join(window)
    at = looked.index("/code-arena-") + len("/code-arena-")
    return looked[at:].split('"')[0].split()[0].rstrip("\\';")


def waits(window, *words):
    """The window waits for the person, and says `words`."""
    said = window.link("failed")["error"]
    for w in words:
        check(w in said, f"'{w}' is not in: {said}")


@case
def a_key_not_seen_before(host):
    window = Window(host)
    waits(window, "host key", "ssh box", "Reconnect")
    check(len(host.runs()) == 1, f"one ssh, and it waits: {host.runs()}")
    host.trusted()
    window.say({"type": "remote_reconnect"})
    waits(window, "has no Code Arena")
    window.close()


@case
def a_host_that_asks_for_a_password(host):
    host.trusted().configure(key=None)
    window = Window(host)
    waits(window, "did not take a key", "ssh-copy-id")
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
    build = host.dir / "builds" / f"code-arena-{version(host.runs())}-linux-x64-static"
    build.write_text(SAYS_ITS_VERSION)
    window.say({"type": "remote_reconnect"})
    window.until(lambda m: m["type"] == "remote_connect" and m["status"] == "install", "the build is offered")
    window.link("failed")
    window.say({"type": "remote_install", "host": "box"})
    m = window.until(lambda m: m["type"] == "remote_connect" and m["status"] == "error", "why it was not put there")
    check("denied" in m["error"], m["error"])
    window.close()


@case
def a_program_that_ends_at_once_every_time(host):
    host.trusted()
    window = Window(host)
    window.link("failed")
    host.put("/usr/local/bin/code-arena", SAYS_ITS_VERSION.replace("VERSION", version(host.runs()))
             + "echo 'the session store: unable to open database file: '$$ >&2\nexit 1\n")
    before = len(host.runs())
    window.say({"type": "remote_reconnect"})
    waits(window, "unable to open database file", "3 times")
    # Looked for once, started three times, and then no more by itself.
    check(len(host.runs()) - before == 4, f"{host.runs()[before:]}")
    window.close()
