"""A session on a host has what the person's own terminal there has, says which ports its programs listen on, and says why
it has no model. Against the real program (HOST_PROGRAM); no model is asked: what runs is what the person types."""

import json

WORK = "/config/work"
# What a new account has: a login shell reads `.bashrc` through `.profile`, and it does nothing where nobody sits before it.
PROFILE = 'if [ -n "$BASH_VERSION" ] && [ -f "$HOME/.bashrc" ]; then . "$HOME/.bashrc"; fi\n'
BASHRC = "case $- in *i*) ;; *) return;; esac\n"
TOOLS = 'export PATH="$HOME/tools:$PATH"\n'


def ready(host, files):
    """The program on the host, a folder with a task, and tools that only the person's own files put on the PATH."""
    host.program_there()
    settings = {"mcp.arenaTools": False, "mcp.coreIntelTools": False, "tools.sandbox": "off", "update.check": False,
                "languageServers": {"theirs": {"command": ["a-language-server"], "languages": ["plaintext"]}}}
    task = {"label": "build", "type": "process", "command": "cargo", "args": ["the-task", "found"]}
    all = {
        ".config/code-arena/settings.json": json.dumps(settings),
        ".local/share/code-arena/trust.json": json.dumps({"folders": {WORK: True}}),
        "work/.vscode/tasks.json": json.dumps({"version": "2.0.0", "tasks": [task]}),
        "tools/cargo": '#!/bin/sh\necho "cargo for $1" >> "$2"\n',
        "tools/a-language-server": "#!/bin/sh\nexec cat\n",
        "tools/a-dev-server": '#!/bin/sh\necho $$ > "$HOME/server"\nexec nc -lk 127.0.0.1 "$1"\n',
    }
    for path, text in (all | files).items():
        host.put(f"/config/{path}", text)
    host.root("chown -R sara /config")


def window(host, **more):
    w = Window(host.trusted(), folder=WORK, **more)
    w.link("up", 90)
    return w


def typed(w, line, key):
    w.say({"type": "send", "text": f"!{line}", "key": key})


def lines(host, name="found"):
    return host.root(f"cat {WORK}/{name} 2>/dev/null; true").splitlines()


def has_the_persons_programs(host):
    w = window(host)
    typed(w, 'cargo the-person found; echo "$LANG" > lang', "t-1")
    waited(lambda: "cargo for the-person" in lines(host), "a command finds it")
    w.say({"type": "task_run", "label": "build"})
    waited(lambda: "cargo for the-task" in lines(host), "a task finds it")
    w.say({"type": "lsp_start", "server": "theirs", "client": "w"})
    state = w.until(lambda m: m["type"] == "lsp_state", "the language server is told of")
    check(state["state"] == "running", f"the language server was not found: {state}")
    check(not any("short PATH" in str(m.get("text")) for m in w.messages), "nothing is to be told")
    w.close()


@case
def programs_that_only_bashrc_finds(host):
    ready(host, {".profile": PROFILE, ".bashrc": BASHRC + "echo Welcome; echo oh >&2\n" + TOOLS + "export LANG=C.UTF-8\n"})
    has_the_persons_programs(host)
    check(lines(host, "lang") == ["C.UTF-8"], f"the person's language: {lines(host, 'lang')}")


@case
def programs_that_only_profile_finds(host):
    """A login shell that is no bash: Alpine's own, or Debian's."""
    ready(host, {".profile": "echo Welcome\n" + TOOLS})
    host.root("s=$(command -v ash || command -v dash) && usermod -s \"$s\" sara")
    has_the_persons_programs(host)


@case
def a_login_shell_that_hangs(host):
    ready(host, {".profile": PROFILE, ".bashrc": BASHRC + TOOLS + "sleep 300\n"})
    w = window(host)
    w.say({"type": "state"})
    w.until(lambda m: m["type"] == "notice" and "/bin/bash took longer than 5 seconds" in m["text"], "it is said")
    typed(w, "cargo x found || echo none > found", "t-1")
    waited(lambda: lines(host) == ["none"], "it has the short PATH")
    check(not host.root("ps -eo args | grep '[s]leep 300'; true").strip(), "what the shell waited for is ended")
    w.close()


@case
def a_port_that_listens_is_offered_until_it_is_refused(host):
    ready(host, {".profile": PROFILE, ".bashrc": BASHRC + TOOLS})
    # One of the person's that this window did not start.
    host.root("su sara -c 'setsid nc -lk 127.0.0.1 9101 >/dev/null 2>&1 &'")
    w = window(host)
    w.say({"type": "state"})
    typed(w, "setsid a-dev-server 5173 >/dev/null 2>&1 & sleep 1", "t-1")

    def about(is_so, what):
        def done(m):
            if m["type"] != "ports":
                return False
            items = {i["port"]: i for i in m["items"]}
            check(9101 not in items, "a program that is not this window's is said")
            return is_so(items.get(5173))
        w.until(done, what)

    about(lambda i: i and i["program"] == "nc" and i["offer"] is True, "it is offered")
    w.say({"type": "ports_never", "port": 5173})
    about(lambda i: i and i["offer"] is False, "it is refused")
    host.root('kill "$(cat /config/server)"')
    about(lambda i: i is None, "it is gone")
    # The same folder tomorrow: refused still.
    w.close()
    w = window(host)
    w.say({"type": "state"})
    typed(w, "setsid a-dev-server 5173 >/dev/null 2>&1 & sleep 12", "t-2")
    seen = len(w.messages)
    about(lambda i: i, "it is listed")
    check(not any(i["offer"] for m in w.messages[seen:] if m["type"] == "ports" for i in m["items"]), "it was offered")
    w.close()
    host.root('kill "$(cat /config/server)" 2>/dev/null; true')


@case
def a_host_with_no_model_says_whose_it_is_and_gives_the_words_back(host):
    ready(host, {})
    w = window(host)
    w.say({"type": "state"})
    state = w.until(lambda m: m["type"] == "state" and "no_model" in m, "the state")
    why = state["no_model_text"] or ""
    check(state["no_model"] is True and "on your computer or on this host" in why, f"{why}")
    check("code-arena login" not in why, "a command to type is no help in a window")
    w.say({"type": "send", "text": "look at this", "key": "m-1"})
    back = w.until(lambda m: m["type"] in ("refused", "took", "user"), "the message is answered")
    check((back["type"], back.get("key")) == ("refused", "m-1"), f"the words are not given back: {back}")
    w.close()
