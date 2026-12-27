"""What scripts/android-emulator.sh runs; its words are there.

Two halves: Computer is a home of its own with the real program in it, and Android the phone, by adb. The walk between
them (walk) asks both for what a person would see. With --test the phone is the app's engine without its Java
(crates/ca-phone/examples/phone-bridge.rs), which tries out the computer's half and the walk, and nothing of Android.
"""

from __future__ import annotations

import base64
import json
import os
import re
import shlex
import socket
import subprocess
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# The app's id is said in android/app/build.gradle alone.
APP = re.search(r"applicationId = '([^']+)'", (ROOT / "android/app/build.gradle").read_text(encoding="utf-8"))[1] + ".debug"
SCREEN = f"{APP}/codearena.shell.Main"
PIN = "1234"
# Without a word the stand-in for a model does something by (scripts/ui/fake-model.py): it only answers.
TITLE = "Count the shelves"
# What a wait for something that must come gives up after: never what is measured.
LONG = 60
# So many signs are typed at once.
PIECE = 64
# How long Android's own movements take, by its settings.
MOVES = ("window_animation_scale", "transition_animation_scale", "animator_duration_scale")
# How long a screen is given to be drawn before its picture is taken.
DRAWN = 1
# How long a phone's lock stays open before the phone counts as open.
SETTLED = 10
# The word the try-out build is started with, so that in the emulator its screens with a secret are in a picture too
# (Main.java). The app that is given out knows no such word, and on a phone the try-out build does not hear it either.
PICTURES = "pictures"
EMULATOR = "ranchu"
# A certificate nobody keeps a key of, as one line of base64: the protocol's own example.
CERT = ROOT / "crates/ca-cli/tests/fixtures/phone/show_cert.jsonl"
PAIR = re.compile(os.environ.get("PAIR_WORDS") or r"connect a computer|pair a computer|add a computer|^read the code$", re.IGNORECASE)


class Wrong(Exception):
    """Something was not as it should be: said in one line."""


def wait(what: str, look, seconds: float = LONG, step: float = 0.3):
    end = time.monotonic() + seconds
    while True:
        found = look()
        if found:
            return found
        if time.monotonic() > end:
            raise Wrong(f"it did not come: {what}")
        time.sleep(step)


# ---- the computer ----


class Computer:
    def __init__(self, program: Path, folder: Path) -> None:
        self.program = program.resolve()
        self.home = folder
        self.model: subprocess.Popen | None = None
        self.line: socket.socket | None = None
        (folder / "config").mkdir()
        (folder / "data").mkdir()
        (folder / "shop").mkdir()
        (folder / "config/settings.json").write_text(json.dumps({"phone.listen": ["127.0.0.1"]}), "utf-8")

    def runs(self, *args: str, **more: str) -> str:
        keep = {k: v for k, v in os.environ.items() if not k.startswith(("ARENA_", "CODE_ARENA_"))}
        env = {**keep, "CODE_ARENA_HOME": str(self.home), "NO_COLOR": "1", "NO_PROXY": "127.0.0.1,localhost", **more}
        done = subprocess.run(
            [self.program, *args], cwd=self.home, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True,
            timeout=2 * LONG,
        )
        if done.returncode:
            raise Wrong(f"code-arena {' '.join(args)} ended with {done.returncode}: {done.stderr.strip()[-2000:]}")
        return done.stdout

    def begins(self) -> None:
        """A session with a title, by the stand-in for a model, and phones switched on."""
        with socket.socket() as free:
            free.bind(("127.0.0.1", 0))
            port = free.getsockname()[1]
        self.model = subprocess.Popen(
            [sys.executable, str(ROOT / "scripts/ui/fake-model.py"), str(port)],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

        def there() -> bool:
            with socket.socket() as s:
                return s.connect_ex(("127.0.0.1", port)) == 0

        wait("the stand-in for a model", there)
        # Every word here is made up: nothing leaves this computer.
        self.runs(
            "-p", TITLE, "-C", str(self.home / "shop"), ARENA_URL="https://arena.example", ARENA_API_KEY="sk-test-only",
            ARENA_PROJECT="p-test", ARENA_GATEWAY_URL=f"http://127.0.0.1:{port}", ARENA_MODEL="fake-model",
        )
        self.runs("phone", "on")
        self.speaks()

    def instance(self) -> dict | None:
        try:
            return json.loads((self.home / "data/phone.instance").read_text("utf-8"))
        except (OSError, ValueError):
            return None

    @property
    def port(self) -> int:
        """Where phones are answered: another than the port of the dialog's own line."""
        self.says({"type": "phones"})
        return self.hears("phones")["port"]

    def speaks(self) -> None:
        """As the window's dialog does: `code-arena phone add` wants a terminal."""
        there = wait("the phone process", self.instance)
        self.line = socket.create_connection(("127.0.0.1", there["port"]), LONG)
        self.reader = self.line.makefile("r", encoding="utf-8")
        # Its key is for this line alone and is never printed.
        self.says({"key": there["key"], "verb": "words"})
        if not json.loads(self.reader.readline() or "{}").get("ok"):
            raise Wrong("the phone process does not take the dialog's line")

    def says(self, m: dict) -> None:
        self.line.sendall((json.dumps(m) + "\n").encode())

    def hears(self, name: str) -> dict:
        while True:
            try:
                line = self.reader.readline()
            except OSError:
                line = ""
            if not line:
                raise Wrong(f"the computer said no {name}")
            m = json.loads(line)
            if m.get("type") == name:
                return m

    def code(self) -> str:
        self.says({"type": "phone_code"})
        return self.hears("phone_code")["text"]

    def ends(self) -> None:
        if self.line:
            self.line.close()
        there = self.instance()
        try:
            self.runs("phone", "off")
        except (Wrong, subprocess.TimeoutExpired) as e:
            print(f"phones could not be switched off: {e}", file=sys.stderr)
            if there and self.instance():
                os.kill(there["pid"], 9)
        if self.model:
            self.model.kill()
            self.model.wait()


# ---- the phone ----


class Part:
    """One part of a screen, as `uiautomator dump` writes it."""

    def __init__(self, node: ET.Element) -> None:
        self.text = node.get("text") or ""
        self.says = node.get("content-desc") or ""
        self.id = (node.get("resource-id") or "").rpartition("/")[2]
        self.enabled = node.get("enabled") == "true"
        self.secret = node.get("password") == "true" or self.id in ("pair_code", "pair_digits", "cert_text")
        x, y, right, bottom = map(int, re.findall(r"-?\d+", node.get("bounds") or "[0,0][0,0]"))
        self.room = right > x and bottom > y
        self.middle = ((x + right) // 2, (y + bottom) // 2)


def parts(dump: str) -> list[Part]:
    """A screen that is being drawn gives no picture, or half of one: that is no part at all."""
    start = dump.find("<?xml")
    end = dump.rfind("</hierarchy>")
    if start < 0 or end < 0:
        return []
    try:
        return [Part(node) for node in ET.fromstring(dump[start : end + len("</hierarchy>")]).iter("node")]
    except ET.ParseError:
        return []


class Android:
    def __init__(self, apk: Path) -> None:
        self.apk = apk
        self.reversed = 0
        self.locks = False
        self.pictures = 0
        self.night = ""

    def adb(self, *args: str, may_fail: bool = False) -> str:
        done = subprocess.run(["adb", *args], capture_output=True, text=True, errors="replace", timeout=3 * LONG)
        if done.returncode and not may_fail:
            raise Wrong(f"adb {args[0]} ended with {done.returncode}: {(done.stderr or done.stdout).strip()[-1000:]}")
        return done.stdout

    def shell(self, *args: str, may_fail: bool = False) -> str:
        return self.adb("shell", shlex.join(args), may_fail=may_fail)

    # ---- its screen ----

    def screen(self) -> list[Part]:
        return parts(self.adb("exec-out", "uiautomator", "dump", "/dev/tty", may_fail=True))

    def find(self, look) -> Part | None:
        return next((part for part in self.screen() if part.room and look(part)), None)

    def named(self, name: str) -> Part | None:
        return self.find(lambda part: part.id == name)

    def word(self, words: str) -> Part | None:
        return self.find(lambda part: words in part.text or words in part.says)

    def tap(self, part: Part) -> None:
        self.shell("input", "tap", *map(str, part.middle))

    def press(self, name: str) -> None:
        """Presses a part of the shell's by its name, scrolled to when it is under the edge."""

        def look() -> Part | None:
            found = self.named(name)
            if not found:
                high, wide = self.size()
                self.shell("input", "swipe", *map(str, (wide // 2, high * 2 // 3, wide // 2, high // 3, 300)))
            return found if found and found.enabled else None

        self.tap(wait(f"a button to press: {name}", look))

    def size(self) -> tuple[int, int]:
        wide, high = map(int, re.findall(r"(\d+)x(\d+)", self.shell("wm", "size"))[-1])
        return high, wide

    def picture(self, name: str) -> None:
        """What a person sees, kept in OUT. A screen that shows a secret is black in it, by the app's own doing, but
        in the try-out build in the emulator, which `opens` asks for it: what stands on these is made up for the walk."""
        out = os.environ.get("OUT")
        if not out:
            return
        # What was asked for is drawn a moment after its words are there.
        time.sleep(DRAWN)
        done = subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True, timeout=LONG)
        if not done.stdout.startswith(b"\x89PNG"):
            print(f"no picture of {name}: {done.stderr.decode(errors='replace').strip()[-200:]}", file=sys.stderr)
            return
        self.pictures += 1
        Path(out).mkdir(parents=True, exist_ok=True)
        Path(out, f"{self.pictures:02}-{name}.png").write_bytes(done.stdout)

    # ---- the walk's own words ----

    def begins(self, port: int) -> None:
        if not self.shell("pm", "path", "com.android.systemui", may_fail=True).strip():
            raise Wrong("this Android has no SystemUI: it can ask for no screen lock. Take an image that has it")
        # On a slow machine Android's own parts are slow to answer, and its box about that would lie over the app. The app's
        # own silence is read from the log (`fell`).
        self.shell("settings", "put", "global", "hide_error_dialogs", "1")
        for moves in MOVES:
            self.shell("settings", "put", "global", moves, "0")
        self.night = self.shell("cmd", "uimode", "night", may_fail=True).rpartition(":")[2].strip()
        self.shell("cmd", "uimode", "night", "no", may_fail=True)
        self.shell("locksettings", "set-pin", PIN)
        self.locks = True
        self.awake()
        self.adb("reverse", f"tcp:{port}", f"tcp:{port}")
        self.reversed = port
        self.adb("uninstall", APP, may_fail=True)
        self.adb("install", "-t", str(self.apk))
        # Android 12 and older know no such permission, and show notices without it.
        self.shell("pm", "grant", APP, "android.permission.POST_NOTIFICATIONS", may_fail=True)
        self.shell("logcat", "-b", "crash", "-c", may_fail=True)
        self.shell("logcat", "-b", "events", "-c", may_fail=True)
        hardware = self.shell("getprop", "ro.hardware", may_fail=True).strip()
        if hardware != EMULATOR:
            print(f"pairing, signing in and the certificate will be black in their pictures: this is {hardware or 'no emulator'}",
                  flush=True)
        self.opens()

    def awake(self) -> None:
        self.shell("svc", "power", "stayon", "true")
        self.shell("input", "keyevent", "KEYCODE_WAKEUP")
        self.shell("wm", "dismiss-keyguard")

        # A phone that says it has started may lock itself some seconds after: open is what stays open.
        since = None

        def open_() -> bool:
            nonlocal since
            if re.search(r"[Kk]eyguardShowing=true", self.shell("dumpsys", "activity", "activities")):
                since = None
                self.pin()
                return False
            since = since or time.monotonic()
            return time.monotonic() - since > SETTLED

        wait("the phone's own lock opened", open_, step=2)
        # Such a box that stood there before.
        if box := self.named("aerr_wait"):
            self.tap(box)

    def pin(self) -> None:
        self.shell("input", "text", PIN)
        self.shell("input", "keyevent", "KEYCODE_ENTER")

    def opens(self) -> None:
        self.shell("am", "start", "-W", "-n", SCREEN, "--ez", PICTURES, "true")

    def keyboard_away(self) -> None:
        """Android's keyboard lies over what is pressed next: Back puts it away, and nothing else while it is up."""
        if "mInputShown=true" in self.shell("dumpsys", "input_method", may_fail=True):
            self.shell("input", "keyevent", "KEYCODE_BACK")
            time.sleep(DRAWN)

    def pid(self) -> str:
        return self.shell("pidof", APP, may_fail=True).strip()

    def in_front(self) -> bool:
        said = self.shell("dumpsys", "activity", "activities")
        return any(APP in line for line in said.splitlines() if "topResumedActivity" in line)

    def gives_code(self, code: str) -> None:
        opens = wait("the page's button that opens pairing", lambda: self.find(
            lambda part: PAIR.search(part.text) or PAIR.search(part.says)))
        self.picture("first-start")
        self.tap(opens)
        wait("the screen that connects a computer", lambda: self.named("pair_code"))
        self.picture("pair")
        self.press("pair_code")
        self.shell("input", "text", code)
        wait("the code in its field", lambda: self.find(lambda part: part.id == "pair_code" and code in part.text))
        self.press("pair_go")
        wait("pairing's question", lambda: self.named("pair_allow"))
        self.picture("pair-question")
        self.press("pair_allow")

    def digits(self) -> str:
        found = wait("the six digits", lambda: self.named("pair_digits"))
        self.picture("pair-digits")
        return found.text.replace(" ", "")

    def paired(self) -> None:
        wait("paired", lambda: self.word("Paired"))
        self.picture("paired")
        self.press("pair_close")

    def shows(self, title: str) -> None:
        wait(f"“{title}” on the screen", lambda: self.word(title))

    def own_screens(self, title: str) -> None:
        """The app's own screens, by day and at night; signed out, Connection is the sign-in's."""
        self.picture("list")
        self.tap(wait("the page's button for the settings", lambda: self.find(
            lambda part: "Settings" in (part.text, part.says))))
        wait("the settings", lambda: self.named("bar_back") and self.named("connection"))
        self.picture("settings")
        # Signed out, it opens the sign-in with its fold open: two fields of it are there.
        self.press("connection")
        wait("the IP address under Connection", lambda: self.named("arena_address"))
        self.picture("sign-in")
        self.certificate()
        self.press("bar_back")
        self.press("open_about")
        wait("About", lambda: self.named("open_licences"))
        self.picture("about")
        self.shell("cmd", "uimode", "night", "yes")
        wait("About at night", lambda: self.named("open_licences"))
        self.picture("about-at-night")
        self.press("open_licences")
        wait("the licences", lambda: self.named("bar_back") and not self.named("open_licences"))
        self.picture("licences-at-night")
        self.press("bar_back")
        wait("About again", lambda: self.named("open_licences"))
        self.press("bar_back")
        wait("the settings again", lambda: self.named("connection"))
        self.picture("settings-at-night")
        self.press("bar_back")
        self.shows(title)
        self.picture("list-at-night")
        self.shell("cmd", "uimode", "night", "no")
        self.shows(title)

    def types(self, field: str, text: str, what: str) -> None:
        """A long text, piece by piece: of several hundred signs typed at once the phone lost all after the first two
        hundred. Each piece is there before the next one is typed."""
        for end in range(PIECE, len(text) + PIECE, PIECE):
            self.shell("input", "text", text[end - PIECE : end])
            wait(f"{what} (to its sign {min(end, len(text))} of {len(text)})", lambda: self.find(
                lambda part: part.id == field and part.text == text[:end]))

    def certificate(self) -> None:
        """A certificate pasted under Connection, looked at and said yes to; leaving the sign-in forgets it."""
        text = json.loads(CERT.read_text("utf-8").splitlines()[0])["m"]["der"]
        self.press("cert_paste")
        wait("the field a certificate is pasted into", lambda: self.named("cert_text"))
        self.picture("certificate-paste")
        self.press("cert_text")
        self.types("cert_text", text, "the certificate in its field")
        self.keyboard_away()
        self.press("cert_read")
        wait("the certificate to look at", lambda: self.named("cert_yes"))
        self.picture("certificate")
        self.press("cert_yes")
        wait("the certificate under Connection", lambda: self.named("arena_address") and self.word("arena.invalid"))
        self.picture("sign-in-with-certificate")

    def turned_and_back(self, title: str) -> None:
        before = self.pid()
        self.shell("settings", "put", "system", "accelerometer_rotation", "0")
        for turn, wide in (("1", True), ("0", False)):
            self.shell("settings", "put", "system", "user_rotation", turn)

            def lies() -> bool:
                all_ = self.screen()
                return bool(all_) and (max(p.middle[0] for p in all_) > max(p.middle[1] for p in all_)) == wide

            wait("the phone turned", lies)
            self.shows(title)
        self.shell("input", "keyevent", "KEYCODE_BACK")
        wait("Back on the list puts the app behind", lambda: not self.in_front())
        self.opens()
        self.shows(title)
        if self.pid() != before:
            raise Wrong("turned and gone back, the app is another process: it ended on the way")

    def killed_and_opened(self, title: str) -> None:
        self.shell("am", "force-stop", APP)
        wait("the app gone", lambda: not self.pid())
        self.opens()

        # It is locked, and asks by itself: the title is not there before the screen lock was given.
        def asks() -> bool:
            if self.word(title):
                raise Wrong("killed and opened, the app shows the list before it asked for the screen lock")
            focus = self.shell("dumpsys", "window")
            return any("BiometricPrompt" in line for line in focus.splitlines() if "mCurrentFocus" in line)

        wait("the app asks for the screen lock", asks)
        self.picture("locked")
        self.pin()
        self.shows(title)

    def fell(self) -> str:
        said = self.adb("logcat", "-b", "crash", "-d", may_fail=True)
        events = self.adb("logcat", "-b", "events", "-d", may_fail=True)
        silent = [line for line in events.splitlines() if "am_anr" in line and APP in line]
        return "\n".join(([said] if APP in said else []) + silent)

    def leaves(self, out: str | None) -> None:
        """What stood there, said here too: a run is read by its log."""
        seen = [f"{part.id or '-'}\t{'(secret)' if part.secret else part.text or part.says}"
                for part in self.screen() if part.text or part.says or part.id]
        print("on the screen:", *(seen or ["nothing that can be read"]), sep="\n  ", file=sys.stderr)
        if out:
            Path(out).mkdir(parents=True, exist_ok=True)
            self.picture("where-it-stopped")
            Path(out, "screen.txt").write_text("\n".join(seen) + "\n", "utf-8")
            Path(out, "windows.txt").write_text(self.shell("dumpsys", "window", "windows", may_fail=True), "utf-8")

    def ends(self) -> None:
        self.adb("uninstall", APP, may_fail=True)
        if self.night in ("yes", "no", "auto"):
            self.shell("cmd", "uimode", "night", self.night, may_fail=True)
        for setting in ("hide_error_dialogs", *MOVES):
            self.shell("settings", "delete", "global", setting, may_fail=True)
        if self.reversed:
            self.adb("reverse", "--remove", f"tcp:{self.reversed}", may_fail=True)
        if self.locks:
            self.shell("locksettings", "clear", "--old", PIN, may_fail=True)


class Engine:
    """The app's engine without its Java, for --test: what the page and the shell are told is read, not seen."""

    def __init__(self, bridge: Path, folder: Path) -> None:
        self.bridge = bridge.resolve()
        self.folder = folder
        self.runs: subprocess.Popen | None = None
        self.lines: list[tuple[str, dict]] = []

    def begins(self, port: int) -> None:
        self.port = port
        self.opens()

    def opens(self) -> None:
        self.lines = []
        self.runs = subprocess.Popen(
            [self.bridge, self.folder, "--name", "Emulator"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            encoding="utf-8",
        )
        threading.Thread(target=self.reads, args=(self.runs, self.lines), daemon=True).start()
        wait("the engine", lambda: any(call == "started" for call, _ in self.lines))
        self.says("shell", {"type": "shell_front", "front": True})
        self.says("page", {"type": "page_ready"})
        self.says("page", {"type": "phone_list"})

    @staticmethod
    def reads(runs: subprocess.Popen, lines: list) -> None:
        for line in runs.stdout:
            m = json.loads(line)
            if m["call"] == "toPage":
                lines.extend(("toPage", json.loads(each)) for each in m["lines"])
            else:
                lines.append((m["call"], m.get("line") or m))

    def says(self, call: str, line: dict) -> None:
        self.runs.stdin.write(json.dumps({"call": call, "line": line}) + "\n")
        self.runs.stdin.flush()

    def told(self, call: str, name: str, **fields: str) -> dict:
        def look() -> dict | None:
            return next((m for c, m in list(self.lines) if c == call and m.get("type") == name
                         and all(m.get(k) == v for k, v in fields.items())), None)

        return wait(f"{name} {fields}", look)

    def gives_code(self, code: str) -> None:
        # The emulator's phone is given one port of this computer's; here all are reached, so it is looked at instead.
        # What the bytes are: crates/ca-phone/src/wire/code.rs.
        inside = base64.urlsafe_b64decode(code.partition(":")[2] + "==")
        if int.from_bytes(inside[49:51], "big") != self.port:
            raise Wrong(f"the phone would be given port {self.port}, and the code says another")
        self.says("shell", {"type": "shell_code", "text": code})
        sheet = self.told("toShell", "show_sheet", kind="pair")["sheet"]
        self.runs.stdin.write(json.dumps({"call": "press", "sheet": sheet, "press": "allow"}) + "\n")
        self.runs.stdin.flush()

    def digits(self) -> str:
        return self.told("toShell", "show_pairing", state="waits")["digits"].replace(" ", "")

    def paired(self) -> None:
        self.told("toShell", "show_pairing", state="paired")

    def shows(self, title: str) -> None:
        wait(f"“{title}” in the list", lambda: any(
            call == "toPage" and m.get("type") == "phone_list" and any(title in row["title"] for row in m["rows"])
            for call, m in list(self.lines)))

    turned_and_back = None  # Nothing of the engine's turns with the phone.
    own_screens = None  # Nor has it a screen.

    def killed_and_opened(self, title: str) -> None:
        self.runs.kill()
        self.runs.wait()
        self.opens()
        self.shows(title)

    def fell(self) -> str:
        return ""

    def leaves(self, out: str | None) -> None:
        print([m.get("type", call) for call, m in self.lines][-20:], file=sys.stderr)

    def ends(self) -> None:
        if self.runs:
            self.runs.kill()
            self.runs.wait()


# ---- the walk ----


def walk(computer: Computer, phone: Android | Engine) -> None:
    def step(words: str) -> None:
        print(f"passed: {words}", flush=True)

    computer.begins()
    phone.begins(computer.port)
    step("installed and opened")
    phone.gives_code(computer.code())
    wants = computer.hears("phone_wants")
    shown = phone.digits()
    if shown != wants["digits"].replace(" ", ""):
        raise Wrong(f"the phone shows {shown} and the computer {wants['digits']}")
    step("both sides show the same six digits")
    computer.says({"type": "phone_allow", "number": wants["number"], "rights": ["look", "answer", "work"]})
    phone.paired()
    phone.shows(TITLE)
    step("paired by the pasted code, and the computer's list is there")
    if phone.own_screens:
        phone.own_screens(TITLE)
        step("the settings, Connection with a certificate, About and the licences, by day and at night")
    else:
        print("not tried here: the app's own screens", flush=True)
    if phone.turned_and_back:
        phone.turned_and_back(TITLE)
        step("turned, turned back, put behind by Back and opened again")
    else:
        print("not tried here: turning the phone and Back", flush=True)
    phone.killed_and_opened(TITLE)
    step("killed and opened again, the list is there")
    if fell := phone.fell():
        raise Wrong(f"the app had a fault on the way:\n{fell[-4000:]}")


def tried(computer: Computer, phone: Android | Engine) -> int:
    try:
        walk(computer, phone)
        return 0
    except (Wrong, subprocess.TimeoutExpired, OSError) as e:
        print(f"not passed: {e}", file=sys.stderr)
        try:
            phone.leaves(os.environ.get("OUT"))
        except (Wrong, subprocess.TimeoutExpired, OSError) as more:
            print(f"what stood there is not known: {more}", file=sys.stderr)
        return 1
    finally:
        for each in (phone, computer):
            try:
                each.ends()
            except (Wrong, subprocess.TimeoutExpired, OSError) as e:
                print(f"left behind: {e}", file=sys.stderr)


def read_right() -> None:
    dump = (
        "<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"0\">"
        '<node text="" resource-id="" content-desc="" enabled="true" bounds="[0,0][1080,2400]">'
        '<node text="124 787" resource-id="io.github.x.debug:id/pair_digits" enabled="true" bounds="[100,200][300,400]"/>'
        '<node text="Under the edge" resource-id="" enabled="true" bounds="[0,2400][1080,2400]"/>'
        "</node></hierarchy>UI hierchary dumped to: /dev/tty\n"
    )
    all_ = parts(dump)
    assert [p.id for p in all_] == ["", "pair_digits", ""], [p.id for p in all_]
    assert all_[1].middle == (200, 300) and all_[1].room and not all_[2].room
    assert [p.secret for p in all_] == [False, True, False]
    assert parts("ERROR: could not get idle state.\n") == [] and parts(dump[:200]) == []
    phone = Android(Path("none"))
    phone.adb = lambda *args, may_fail=False: dump if args[0] == "exec-out" else ""
    assert phone.digits() == "124787" and phone.word("Under the edge") is None
    said = []
    phone.adb = lambda *args, may_fail=False: said.append(args) or ""
    phone.shell("input", "text", "a b;c")
    assert said == [("shell", "input text 'a b;c'")], said
    # What the walk presses by its name is there under that name.
    names = (ROOT / "android/app/src/main/res/values/ids.xml").read_text("utf-8")
    walks = Path(__file__).read_text("utf-8")
    for name in re.findall(r'(?:press|named)\("(\w+)"\)', walks) + re.findall(r'part\.id == "(\w+)"', walks):
        assert f'name="{name}"' in names or name == "aerr_wait", name
    # The word for the pictures is the one the app hears, and the certificate is one line a keyboard can type.
    shell = ROOT / "android/app/src/main/java/codearena/shell/Main.java"
    assert f'String PICTURES = "{PICTURES}";' in shell.read_text("utf-8")
    assert f'String EMULATOR = "{EMULATOR}";' in shell.read_text("utf-8")
    said = []
    phone.opens()
    assert said == [("shell", f"am start -W -n {SCREEN} --ez pictures true")], said
    text = json.loads(CERT.read_text("utf-8").splitlines()[0])["m"]
    assert text["state"] == "look" and re.fullmatch(r"[A-Za-z0-9+/=]{100,1000}", text["der"]), text
    # The way through the certificate, on a screen that has every part of it at once: what is typed and pressed. As the
    # emulator does, it takes the first two hundred signs of what is typed at once and loses the others.
    field, said = "", []

    def drawn() -> str:
        held = "".join(
            f'<node text="{words}" resource-id="io.github.x.debug:id/{name}" enabled="true" bounds="[0,{at}][200,{at + 100}]"/>'
            for at, (name, words) in enumerate([("cert_paste", ""), ("cert_text", field), ("cert_read", ""),
                                                ("cert_yes", ""), ("arena_address", ""), ("", text["name"])]))
        whole = f'<node text="" resource-id="" enabled="true" bounds="[0,0][1080,2400]">{held}</node>'
        return f'<?xml version="1.0"?><hierarchy>{whole}</hierarchy>'

    def adb(*args, may_fail=False) -> str:
        nonlocal field
        if args[0] == "exec-out":
            return drawn()
        said.append(args[1])
        if args[1].startswith("input text "):
            field += args[1].removeprefix("input text ")[:200]
        return "mInputShown=true"

    phone.adb = adb
    phone.certificate()
    typed = [line for line in said if line.startswith("input text ")]
    assert field == text["der"] and all(len(line) <= len("input text ") + PIECE for line in typed), said
    assert [line for line in said if line not in typed] == [
        "input tap 100 50", "input tap 100 51", "dumpsys input_method", "input keyevent KEYCODE_BACK",
        "input tap 100 52", "input tap 100 53"], said

def main() -> int:
    test = sys.argv[1:2] == ["--test"]
    words = sys.argv[2:] if test else sys.argv[1:]
    if len(words) != 2:
        print("scripts/android-emulator.sh APK PROGRAM, or --test PROGRAM BRIDGE", file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        home, app = Path(folder, "computer"), Path(folder, "phone")
        home.mkdir()
        app.mkdir()
        if test:
            read_right()
            return tried(Computer(Path(words[0]), home), Engine(Path(words[1]), app))
        return tried(Computer(Path(words[1]), home), Android(Path(words[0]).resolve()))


if __name__ == "__main__":
    sys.exit(main())
