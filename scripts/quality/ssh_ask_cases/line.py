"""One ssh for a window: what the host asks is asked in the window, and answered to that ssh alone; and all of a connect
goes over it. Code Arena's own program asks here, as ssh starts it (`cargo build -p ca-cli`)."""

import base64
import os
import pathlib
import socket
import sys
import time

# (The tests' program lies somewhere under the folder it is in.)
PROGRAM = next((p / "code-arena" for p in pathlib.Path(sys.argv[3]).parents if (p / "code-arena").is_file()), None)
VERSION = run(PROGRAM, "--version").stdout.split()[1] if PROGRAM else ""

# A host's Code Arena played: it lists one folder, keeps what it is told, and ends the link when it is told `drop_now`.
DRIVER = r"""#!/bin/sh
[ "$1" = --version ] && { echo "code-arena VERSION"; exit 0; }
echo "$*" >> "$HOME/ran"; env > "$HOME/env"
echo '{"type":"remote_hello","protocol":2,"version":"VERSION","home":"/config"}'
read -r hello || exit 0
case "$*" in
  *--folders*) while read -r line; do case $line in
    *'"quit"'*) exit 0 ;;
    *'"folders"'*) echo '{"type":"folders","path":"/config","key":"k","entries":[{"name":"app"}]}' ;;
  esac; done; exit 0 ;;
esac
echo '{"type":"state","session":"s1","folder":"/config/app"}'
while read -r line; do
  echo "$line" >> "$HOME/got"
  case $line in *drop_now*) kill $PPID ;; *'"type":"quit"'*) echo '{"type":"bye"}'; exit 0 ;; esac
done
"""


class Typed(Window):
    """A window whose person typed `typed`."""

    def __init__(self, host, typed, **first):
        self.typed = typed
        super().__init__(host, **first)

    def say(self, message):
        super().say({**message, "host": self.typed} if message.get("host") == "box" else message)


def begun(host, build=True, there=False, typed="box", **first):
    """A window on `host`, with a build for it here or on the host."""
    check(PROGRAM, "there is no code-arena to ask with: cargo build -p ca-cli")
    text = DRIVER.replace("VERSION", VERSION)
    if there:
        host.put("/usr/local/bin/code-arena", text)
    elif build:
        (host.dir / "builds" / f"code-arena-{VERSION}-linux-x64-static").write_text(text)
    return Typed(host, typed, program=str(PROGRAM), **first)


def asked(window, kind, **more):
    m = window.until(lambda m: m["type"] == "remote_ask" or m.get("status") == "error" or m.get("state") == "failed",
                     f"a question ({kind})")
    check(m["type"] == "remote_ask" and m["kind"] == kind, f"not a question of the kind {kind}: {m}")
    for k, v in more.items():
        check(m[k] == v, f"{k} is not {v}: {m}")
    return m


def answer(window, m, words, keep=False):
    window.say({"type": "remote_answer", "n": m["n"], "answer": words, "keep": keep})


def installed(window):
    window.until(lambda m: m.get("status") == "install", "the build is offered")
    window.say({"type": "remote_install", "host": "box"})


def set_up(host, *lines):
    """sshd told `lines`, before its own."""
    for line in lines:
        host.root(f"sed -i '1i {line}' /config/sshd/sshd_config")
    host.root("kill -HUP $(cat /config/sshd.pid)")
    time.sleep(1)
    waited(lambda: run("ssh-keyscan", "-p", host.port, "127.0.0.1").stdout, "sshd is there again")


def signed_in(host):
    """How often somebody was let in since the case began (the harness' own look counts none: it went before)."""
    return host.said().count("Accepted ") - host.before


def here(host):
    """The programs of this computer that belong to the case's window: each one's arguments."""
    all = []
    for p in pathlib.Path("/proc").glob("[0-9]*/cmdline"):
        try:
            words = p.read_bytes().replace(b"\0", b" ").decode(errors="replace")
        except OSError:
            continue
        if str(host.dir) in words:
            all.append(words)
    return all


def ready(host):
    # (sshd's log is written a moment after.)
    time.sleep(0.5)
    host.before = host.said().count("Accepted ")
    return host


@case
def a_password_wrong_and_then_right(host):
    ready(host.trusted()).configure(key=None)
    window = begun(host, choose=True)
    m = asked(window, "password", again=False, keep=True, title="Password for box")
    check(not signed_in(host), "nobody is let in yet")
    answer(window, m, "made-up-wrong")
    m = asked(window, "password", again=True)
    words = " ".join(here(host))
    answer(window, m, host.password, keep=True)
    installed(window)
    window.until(lambda m: m.get("status") == "ready", "the build is there")
    window.say({"type": "remote_folders", "host": "box", "path": "~", "key": "k"})
    list = window.until(lambda m: m["type"] == "remote_folders", "the folders")
    check(list["entries"] == [{"name": "app"}], str(list))
    window.say({"type": "remote_start", "host": "box", "folder": "/config/app"})
    window.link("up")
    check(signed_in(host) == 1, f"let in once for all of it: {signed_in(host)}")
    # The link goes: it is made again by itself with what was kept, and nobody is asked.
    window.say({"type": "drop_now"})
    window.link("lost")
    said = len(window.messages)
    window.link("up")
    check(not [m for m in window.messages[said:] if m["type"] == "remote_ask"], "the person was asked")
    check(signed_in(host) == 2, f"let in once more: {signed_in(host)}")
    # What was typed is nowhere.
    window.say({"type": "send", "text": "the last"})
    waited(lambda: "the last" in host.root("cat /config/got"), "the host is told")
    words += " ".join(here(host)) + str(window.messages) + host.root("cat /config/got /config/env /config/ran")
    for f in host.dir.rglob("*"):
        if f.is_file():
            words += f.read_bytes().decode(errors="replace")
    for typed in (host.password, "made-up-wrong"):
        check(typed not in words, "what was typed is somewhere")
    window.close()


@case
def a_link_made_by_itself_asks_nobody(host):
    ready(host.trusted()).configure(key=None)
    window = begun(host, there=True)
    answer(window, asked(window, "password"), host.password)
    window.link("up")
    window.say({"type": "drop_now"})
    window.link("lost")
    said = len(window.messages)
    m = window.link("failed")
    check(m["why"] == "asks" and "Reconnect" in m["error"], str(m))
    check(not [m for m in window.messages[said:] if m["type"] == "remote_ask"], "the person was asked")
    time.sleep(3)
    check("Failed password" not in host.said(), "a wrong password was sent")
    window.say({"type": "remote_reconnect"})
    answer(window, asked(window, "password", again=False), host.password)
    window.link("up")
    window.close()


@case
def a_host_whose_key_has_a_name_of_its_own(host):
    """ssh names the host by its `HostKeyAlias` when it asks for the password."""
    ready(host).configure("HostKeyAlias Devbox", key=None)
    (host.dir / "known").write_text(host.keys.replace(f"[127.0.0.1]:{host.port}", "devbox"))
    window = begun(host, there=True)
    answer(window, asked(window, "password", keep=True, title="Password for box"), host.password)
    window.link("up")
    window.close()


@case
def cancelled_while_it_is_asked(host):
    host.trusted().configure(key=None)
    window = begun(host)
    m = asked(window, "password")
    check([w for w in here(host) if "echo ca_sh" in w], "ssh waits for the answer")
    window.say({"type": "remote_answer", "n": m["n"], "cancel": True})
    m = window.link("failed")
    check(m["why"] == "cancelled", str(m))
    waited(lambda: not [w for w in here(host) if "echo ca_sh" in w], "ssh is gone", 5)
    time.sleep(3)
    check(len([r for r in host.runs() if "echo ca_sh" in r]) == 1, "it was tried again")
    window.close()


@case
def a_key_with_a_passphrase(host):
    run("ssh-keygen", "-q", "-p", "-P", "", "-N", "made-up-phrase", "-f", host.dir / "key", check=True)
    ready(host.trusted())
    window = begun(host, there=True)
    m = asked(window, "passphrase", again=False, keep=True)
    check(str(host.dir / "key") in m["title"], str(m))
    answer(window, m, "made-up-phrase")
    window.link("up")
    check(signed_in(host) == 1, "let in once")
    window.close()


@case
def a_second_factor(host):
    ready(host.trusted())
    set_up(host, "UsePAM yes", "KbdInteractiveAuthentication yes", "AuthenticationMethods publickey,keyboard-interactive")
    window = begun(host, there=True)
    m = asked(window, "host", keep=False, title="box asks", text="Password:")
    answer(window, m, host.password, keep=True)
    window.link("up")
    window.say({"type": "drop_now"})
    window.link("lost")
    m = window.link("failed")
    check(m["why"] == "asks", f"it is not kept, whatever the window says: {m}")
    window.close()


@case
def a_host_that_asks_in_ssh_s_words(host):
    """The host's own question is written as ssh's for a key's passphrase, and names a key that is there."""
    module = "/usr/lib/security/pam_ftp.so"
    ready(host.trusted()).configure(key=None)
    binary = run(sys.argv[1], "exec", host.id, "base64", module).stdout
    code = base64.b64decode(binary)
    was = b"Guest login ok, "
    check(was in code, "this image's module has another question")
    start = code.index(was)
    end = code.index(b"\0", start)
    said = b"Enter passphrase for key 'key': "  # (The window's own folder has it.)
    check(len(said) <= end - start, f"the question is too long for the module: {end - start}")
    code = code[:start] + said.ljust(end - start, b"\0") + code[end:]
    host.put("/tmp/module", base64.b64encode(code).decode())
    host.root(f"base64 -d /tmp/module > /usr/lib/security/pam_disguise.so; "
              "sed -i '2i auth required pam_disguise.so users=sara' /etc/pam.d/sshd")
    set_up(host, "UsePAM yes", "KbdInteractiveAuthentication yes", "AuthenticationMethods keyboard-interactive")
    window = begun(host, there=True)
    m = asked(window, "host", keep=False, title="box asks")
    check(m["text"].startswith("Enter passphrase for key"), f"the host's question is another: {m}")
    window.say({"type": "remote_answer", "n": m["n"], "cancel": True})
    window.link("failed")
    window.close()


@case
def a_new_host_s_key(host):
    ready(host)
    window = begun(host, there=True)
    m = asked(window, "key", keep=False, title="Is this really box?")
    check("SHA256:" in m["text"], str(m))
    answer(window, m, "yes")
    window.link("up")
    check("ssh-ed25519" in (host.dir / "known").read_text(), "the key is known now")
    window.close()


@case
def a_host_whose_key_is_another_now(host):
    kind, key = (host.dir / "other.pub").read_text().split()[:2]
    (host.dir / "known").write_text(f"[127.0.0.1]:{host.port} {kind} {key}\n")
    window = begun(host, there=True)
    m = window.link("failed")
    check(m["why"] == "host_key_changed" and m["command"] == f"ssh-keygen -R '[127.0.0.1]:{host.port}'", str(m))
    check(not [m for m in window.messages if m["type"] == "remote_ask"], "it asks nothing")
    # That command, for this case's own file.
    run("ssh-keygen", "-R", f"[127.0.0.1]:{host.port}", "-f", host.dir / "known", check=True)
    window.say({"type": "remote_reconnect"})
    answer(window, asked(window, "key"), "yes")
    window.link("up")
    window.close()


@case
def a_host_behind_another(host):
    ready(host.trusted())
    set_up(host, "AllowTcpForwarding yes")
    host.configure("ProxyJump gate", key=None)
    config = (host.dir / "config").read_text()
    gate = config.replace("Host box", "Host gate").replace("  ProxyJump gate\n", "").replace("127.0.0.1", "localhost")
    (host.dir / "config").write_text(config.replace(f"Port {host.port}", "Port 2222") + gate)
    known = host.keys.replace(f"[127.0.0.1]:{host.port}", f"[localhost]:{host.port}")
    (host.dir / "known").write_text(known + host.keys.replace(f":{host.port}", ":2222"))
    window = begun(host, there=True)
    answer(window, asked(window, "password", title="Password for gate"), host.password, keep=True)
    answer(window, asked(window, "password", title="Password for box"), host.password, keep=True)
    window.link("up")
    window.say({"type": "drop_now"})
    window.link("lost")
    window.link("up")
    check(signed_in(host) == 4, f"each host once for each link: {signed_in(host)}")
    window.close()


@case
def a_host_with_a_port_typed(host):
    ready(host.trusted())
    # (For every host, so that nothing of the person's own is looked at.)
    config = (host.dir / "config").read_text().replace("Host box", "Host *").replace(f"  Port {host.port}\n", "")
    (host.dir / "config").write_text(config.replace("  HostName 127.0.0.1\n", ""))
    label = f"sara@127.0.0.1:{host.port}"
    window = begun(host, there=True, typed=label)
    check(window.link("up")["host"] == label, "the host's name")
    window.close()


@case
def what_the_person_s_settings_say_of_a_host(host):
    ready(host.trusted())
    set_up(host, "AcceptEnv LANG LC_*")
    taken = socket.create_server(("127.0.0.1", 0))
    os.environ["LANG"] = "de_DE.UTF-8"
    host.configure("RemoteCommand sleep 1000", "RequestTTY yes", "SendEnv LANG LC_*",
                   f"LocalForward {taken.getsockname()[1]} localhost:1")
    window = begun(host, there=True)
    window.link("up")
    env = host.root("cat /config/env").splitlines()
    check("LANG=de_DE.UTF-8" in env and not [l for l in env if l.startswith("LC_ALL=")], f"the host's language: {env}")
    window.close()
    taken.close()


@case
def a_question_left_open_for_a_minute(host):
    ready(host.trusted()).configure(key=None)
    window = begun(host, there=True)
    m = asked(window, "password")
    time.sleep(65)
    answer(window, m, host.password)
    window.link("up")
    window.close()


@case
def a_host_that_stopped_waiting(host):
    ready(host.trusted()).configure(key=None)
    set_up(host, "LoginGraceTime 10")
    window = begun(host, there=True)
    m = asked(window, "password")
    time.sleep(25)
    answer(window, m, host.password)
    m = window.link("failed")
    check(m["why"] == "asks" and "stopped waiting" in m["error"], str(m))
    window.close()


@case
def a_build_cut_half_way(host):
    ready(host.trusted())
    window = begun(host, build=False)
    window.link("failed")
    big = DRIVER.replace("VERSION", VERSION) + "exit 0\n" + "touch /config/pwned\n" * 6_000_000
    (host.dir / "builds" / f"code-arena-{VERSION}-linux-x64-static").write_text(big)
    window.say({"type": "remote_reconnect"})
    installed(window)
    m = window.until(lambda m: m.get("status") == "uploading" and m["done"] > 0, "some of it is sent")
    check(m["done"] < m["size"], "it went too fast to be cut")
    window.say({"type": "remote_cancel", "host": "box"})
    check(window.link("failed")["why"] == "cancelled", "it is cancelled")
    waited(lambda: not host.root("ls -A /config/.code-arena/bin").strip(), "nothing of it is left there", 20)
    check(not host.root("ls /config/pwned 2>/dev/null; true").strip(), "a piece of the build was run")
    # And whole at the next yes.
    window.say({"type": "remote_reconnect"})
    installed(window)
    window.link("up")
    check(len(host.root("ls -A /config/.code-arena/bin").split()) == 1, "the program alone is there")
    window.close()


@case
def another_login_shell(host):
    ready(host.trusted())
    host.root("sed -i 's#/config:/bin/bash#/config:/bin/ash#' /etc/passwd")
    window = begun(host)
    installed(window)
    window.link("up")
    check(signed_in(host) == 1, "let in once")
    window.close()
