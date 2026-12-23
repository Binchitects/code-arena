"""Runs Code Arena from a Python program and reads what it does as typed events.

One file, the standard library alone, Python 3.9 or later: copy it into your project. It starts the `code-arena`
program that is installed on this machine (`-p` with `--output stream-json`); the lines it reads are described in
docs/stream-json.md, and how to use it in sdk/README.md.

    import code_arena

    with code_arena.start("Say what this project is", folder="/work/shop") as run:
        for event in run:
            if isinstance(event, code_arena.Text):
                print(event.text, end="", flush=True)
        end = run.wait()
    print(end.exit_reason, end.session)
"""

from __future__ import annotations

import json
import os
import queue
import signal
import subprocess
import sys
import threading
import time
from collections import deque
from dataclasses import dataclass, field
from typing import Any, Dict, Iterator, List, Mapping, Optional, Sequence, Union

__all__ = [
    "CodeArenaError", "End", "Event", "FORMAT", "NotFound", "Notice", "PROGRAM_VARIABLE", "Run", "Session", "Start",
    "StepEnd", "Text", "Thinking", "ToolEnd", "ToolStart", "UnknownFormat", "Waiting", "find_program", "start",
]

#: The number of the format this file reads. A program that writes a higher one is not read by guesswork.
FORMAT = 1

#: The environment variable that names the program, where no path is given.
PROGRAM_VARIABLE = "CODE_ARENA_PROGRAM"

#: How much of the standard error is kept, for the words of an error.
_MOST_STDERR = 64 * 1024

#: The signals that ask a program to stop or end it, by number: HUP, INT, KILL and TERM. Another one is a crash.
_STOPS = (1, 2, 9, 15)

#: How Windows ends a program at Ctrl+C or Ctrl+Break before it listens for them.
_WINDOWS_STOPPED = 0xC000013A

#: How long the last lines are waited for once the program itself has ended.
_AFTER_END = 2.0


#: How long a run that has said its result is given to end by itself, where the block is left.
_TIDIES = 15.0


class CodeArenaError(Exception):
    """What this file raises."""


class NotFound(CodeArenaError):
    """There is no Code Arena where it was looked for."""


class UnknownFormat(CodeArenaError):
    """The program writes a later format than this file reads. The run was stopped."""


@dataclass(frozen=True)
class Start:
    """The session began. `format` is None for a program from before the format had a number."""

    session: str
    model: str
    edition: str
    format: Optional[int] = None


@dataclass(frozen=True)
class Text:
    """A piece of the model's words."""

    text: str


@dataclass(frozen=True)
class Thinking:
    """A piece of the model's thinking."""

    text: str


@dataclass(frozen=True)
class Notice:
    """Something Code Arena says of the run, for a person."""

    text: str


@dataclass(frozen=True)
class ToolStart:
    """A tool call begins."""

    id: str
    name: str
    subject: str


@dataclass(frozen=True)
class ToolEnd:
    """A tool call ended. `output` is the first 2,000 characters of what it gave."""

    id: str
    name: str
    subject: str
    is_error: bool
    output: str
    ms: int


@dataclass(frozen=True)
class StepEnd:
    """The model's answer to one request is complete."""


@dataclass(frozen=True)
class Waiting:
    """A call that was not run because a person must allow it. Give it to `allow_once` to let it run, once."""

    tool: str
    subject: str
    title: str = ""


Event = Union[Start, Text, Thinking, Notice, ToolStart, ToolEnd, StepEnd]


@dataclass(frozen=True)
class End:
    """How a run ended.

    `exit_reason` is the program's own (completed, error, needs_decision, max_turns, max_seconds, max_cost, unfinished,
    blocked, unsaved, or one of a later version), or, where it ended without saying one, `stopped` (it was stopped, by
    `Run.stop` or by a signal) or `error`. `result` is the answer, or the words of the error.
    """

    exit_reason: str
    result: str
    #: The exit code; below 0 where a signal ended it before it could say so.
    code: int
    session: Optional[str] = None
    model: Optional[str] = None
    needs_decision: List[Waiting] = field(default_factory=list)
    unfinished: Optional[str] = None
    usage: Dict[str, int] = field(default_factory=dict)
    duration_ms: Optional[int] = None
    steps: Optional[int] = None
    tool_calls: Optional[int] = None
    cost: Optional[float] = None
    currency: Optional[str] = None
    #: The result line as it came, with what this file does not know (empty: there was none).
    raw: Dict[str, Any] = field(default_factory=dict)

    @property
    def ok(self) -> bool:
        """The model answered and nothing is left."""
        return self.exit_reason == "completed"


def find_program(
    program: Union[str, "os.PathLike[str]", None] = None, env: Optional[Mapping[str, str]] = None
) -> str:
    """The program's path: the one given, else the one CODE_ARENA_PROGRAM names, else `code-arena` on PATH.

    It is a path to a file and never a command line. A folder of PATH that is not absolute is passed over, so that a
    file in the folder you happen to be in is not started.
    """
    env = os.environ if env is None else env
    named = os.fspath(program) if program is not None else env.get(PROGRAM_VARIABLE) or None
    if named is not None:
        if sys.platform == "win32" and named.lower().rstrip(" .").endswith((".bat", ".cmd")):
            raise NotFound(f"{named} is a batch file, which a shell would run: name code-arena.exe itself")
        if not os.path.isfile(named):
            raise NotFound(f"there is no program at {named}")
        return os.path.abspath(named)
    name = "code-arena.exe" if sys.platform == "win32" else "code-arena"
    for folder in env.get("PATH", "").split(os.pathsep):
        path = os.path.join(folder, name)
        if os.path.isabs(folder) and os.path.isfile(path) and os.access(path, os.X_OK):
            return path
    raise NotFound(f"code-arena is not on PATH: install it, or name it in {PROGRAM_VARIABLE} or with program=")


def _arguments(
    *,
    folder: Union[str, "os.PathLike[str]", None] = None,
    add_dirs: Sequence[Union[str, "os.PathLike[str]"]] = (),
    mode: Optional[str] = None,
    model: Optional[str] = None,
    thinking: Optional[str] = None,
    resume: Optional[str] = None,
    fork: bool = False,
    goal: Optional[str] = None,
    allow_once: Union[Waiting, str, None] = None,
    only_tools: Optional[Sequence[str]] = None,
    max_turns: Optional[int] = None,
    max_seconds: Optional[int] = None,
    max_cost: Union[float, str, None] = None,
) -> List[str]:
    """The program's arguments. A value stands in one argument with its name, so that none is read as another option."""
    args = ["-p", "-", "--output=stream-json"]

    def add(name: str, value: object) -> None:
        if value is not None:
            args.append(f"--{name}={value}")

    add("cd", None if folder is None else os.fspath(folder))
    # One folder given alone is that folder, and not one for each of its letters (of which the first is the root).
    for d in [add_dirs] if isinstance(add_dirs, (str, os.PathLike)) else add_dirs:
        add("add-dir", os.fspath(d))
    add("mode", mode)
    add("model", model)
    add("thinking", thinking)
    add("resume", resume)
    if fork:
        args.append("--fork-session")
    add("goal", goal)
    if isinstance(allow_once, Waiting):
        allow_once = f"{allow_once.tool} {allow_once.subject}"
    add("allow-once", allow_once)
    add("only-tools", None if only_tools is None else ",".join(only_tools))
    add("max-turns", max_turns)
    add("max-seconds", max_seconds)
    add("max-cost", max_cost)
    return args


def _object(line: bytes) -> Optional[Dict[str, Any]]:
    """A line as its object, or None for what is not one."""
    try:
        v = json.loads(line)
    except (ValueError, RecursionError):
        return None
    return v if isinstance(v, dict) else None


def _event(line: Mapping[str, Any]) -> Optional[Event]:
    """A line as its event, or None for one this file does not know or cannot read."""
    words = lambda name: str(line.get(name) or "")  # noqa: E731
    kind = line.get("type")
    if kind == "start":
        number = line.get("format")
        return Start(words("session"), words("model"), words("edition"), number if isinstance(number, int) else None)
    if kind == "text":
        return Text(words("text"))
    if kind == "thinking":
        return Thinking(words("text"))
    if kind == "notice":
        return Notice(words("text"))
    if kind == "tool_start":
        return ToolStart(words("id"), words("name"), words("subject"))
    if kind == "tool_end":
        ms = line.get("ms")
        return ToolEnd(
            words("id"), words("name"), words("subject"), line.get("is_error") is True, words("output"),
            ms if isinstance(ms, int) else 0,
        )
    if kind == "step_end":
        return StepEnd()
    return None


class Run:
    """A run that was started: iterate over it for its events, then `wait` for its end.

    The events are given once. Leaving the loop early does not stop the run: `wait` reads what is left, and `stop`
    ends it. As a context manager it is stopped when the block is left before the run ended.
    """

    def __init__(self, process: "subprocess.Popen[bytes]", prompt: bytes) -> None:
        self._process = process
        # Without a bound: a program that waited for its lines to be read could not hear that it is to stop.
        self._lines: "queue.SimpleQueue[Optional[bytes]]" = queue.SimpleQueue()
        self._stderr: "deque[bytes]" = deque()
        self._stderr_lock = threading.Lock()
        self._asked = threading.Event()
        self._result: Optional[Dict[str, Any]] = None
        self._end: Optional[End] = None
        self._over = False
        self._session: Optional[str] = None
        self._model: Optional[str] = None
        self._threads = [
            threading.Thread(target=target, args=args, daemon=True)
            for target, args in ((self._write, (prompt,)), (self._read, ()), (self._read_errors, ()))
        ]
        for t in self._threads:
            t.start()

    @property
    def pid(self) -> int:
        return self._process.pid

    @property
    def session(self) -> Optional[str]:
        """The session's id, once the run said it."""
        return self._session

    @property
    def stderr(self) -> str:
        """The end of what the program wrote to its standard error, for a person."""
        with self._stderr_lock:
            return b"".join(self._stderr).decode("utf-8", "replace")

    def _write(self, prompt: bytes) -> None:
        try:
            with self._process.stdin as to:  # type: ignore[union-attr]
                to.write(prompt)
        except (OSError, ValueError):
            pass  # It ended before it read its prompt: its exit code and its words say why.

    def _read(self) -> None:
        try:
            for line in self._process.stdout:  # type: ignore[union-attr]
                # Known as soon as it is said, also where nobody reads the events: the next run goes on in it.
                if self._session is None and (v := _object(line)) and v.get("type") == "start":
                    self._session, self._model = str(v.get("session") or "") or None, str(v.get("model") or "") or None
                self._lines.put(line)
        except (OSError, ValueError):
            pass
        self._lines.put(None)

    def _read_errors(self) -> None:
        kept = 0
        try:
            while part := self._process.stderr.read1(8192):  # type: ignore[union-attr]
                with self._stderr_lock:
                    self._stderr.append(part)
                    kept += len(part)
                    while kept > _MOST_STDERR:
                        kept -= len(self._stderr.popleft())
        except (OSError, ValueError):
            pass

    def _next_line(self) -> Optional[bytes]:
        """The next line, or None when there is none to come. A program of the run's that outlives it may hold its
        output open: a while after the run itself has ended nothing more is waited for."""
        ended: Optional[float] = None
        while True:
            try:
                return self._lines.get(timeout=0.2)
            except queue.Empty:
                if self._process.poll() is None:
                    continue
                now = time.monotonic()
                ended = now if ended is None else ended
                if now - ended > _AFTER_END:
                    return None

    def _next(self) -> Optional[Event]:
        while not self._over:
            line = self._next_line()
            if line is None:
                self._over = True
                break
            v = _object(line)
            if v is None:
                continue
            if v.get("type") == "result":
                # The last line, always.
                self._result, self._over = v, True
                break
            event = _event(v)
            if event is None:
                continue
            if isinstance(event, Start) and event.format is not None and event.format > FORMAT:
                self.stop()
                self._close()
                raise UnknownFormat(
                    f"this Code Arena writes format {event.format} and this file reads {FORMAT}: take the "
                    "code_arena.py of its version. The run was stopped"
                )
            return event
        return None

    def __iter__(self) -> Iterator[Event]:
        while (event := self._next()) is not None:
            yield event

    def wait(self) -> End:
        """Reads what is left of the run and gives how it ended. It may be called again."""
        if self._end is None:
            while self._next() is not None:
                pass
            code = self._process.wait()
            self._close()
            self._end = self._ended(code)
        return self._end

    def stop(self, grace: float = 10.0) -> None:
        """Asks the run to stop, waits until it has, and ends it if it has not after `grace` seconds.

        Asked, it ends the command it runs too. On Windows that needs a console: without one it is ended at once, and
        a command it was running may go on.
        """
        if self._process.poll() is None:
            self._asked.set()
            try:
                if sys.platform == "win32":
                    self._process.send_signal(signal.CTRL_BREAK_EVENT)
                else:
                    self._process.terminate()
            except (OSError, ValueError):
                grace = 0
            try:
                self._process.wait(timeout=grace)
            except subprocess.TimeoutExpired:
                self._process.kill()
                self._process.wait()

    def _close(self) -> None:
        for t in self._threads:
            t.join(timeout=_AFTER_END)
        # One that is still read (by a program left behind) is not waited for.
        for pipe, reader in ((self._process.stdout, self._threads[1]), (self._process.stderr, self._threads[2])):
            if pipe is not None and not reader.is_alive():
                pipe.close()

    def _ended(self, code: int) -> End:
        r = self._result
        if r is None:
            by = -code if code < 0 else code - 128
            stopped = self._asked.is_set() or by in _STOPS or code == _WINDOWS_STOPPED
            words = "The run was stopped." if stopped else self.stderr.strip() or f"code-arena ended with {code}"
            return End("stopped" if stopped else "error", words, code, self._session, self._model)

        def number(name: str) -> Any:
            v = r.get(name)
            return v if isinstance(v, (int, float)) and not isinstance(v, bool) else None

        def words(name: str) -> Optional[str]:
            v = r.get(name)
            return v if isinstance(v, str) else None

        waiting, usage = r.get("needs_decision"), r.get("usage")
        return End(
            exit_reason=words("exit_reason") or ("error" if r.get("is_error") else "completed"),
            result=words("result") or "",
            code=code,
            # A run that a time limit ended says neither in its last line.
            session=words("session") or self._session,
            model=words("model") or self._model,
            needs_decision=[
                Waiting(str(w.get("tool") or ""), str(w.get("subject") or ""), str(w.get("title") or ""))
                for w in (waiting if isinstance(waiting, list) else [])
                if isinstance(w, dict)
            ],
            unfinished=words("unfinished"),
            usage={k: v for k, v in usage.items() if isinstance(v, int)} if isinstance(usage, dict) else {},
            duration_ms=number("duration_ms"),
            steps=number("steps"),
            tool_calls=number("tool_calls"),
            cost=number("cost"),
            currency=words("currency"),
            raw=r,
        )

    def __enter__(self) -> "Run":
        return self

    def __exit__(self, *_: object) -> None:
        if self._end is None:
            if self._result is not None:
                # It has said how it ended and only tidies up: asked to stop now, it would exit as one that was stopped.
                try:
                    self._process.wait(timeout=_TIDIES)
                except subprocess.TimeoutExpired:
                    pass
            self.stop()
            self._close()


def start(
    prompt: str,
    *,
    program: Union[str, "os.PathLike[str]", None] = None,
    env: Optional[Mapping[str, str]] = None,
    **options: Any,
) -> Run:
    """Starts a run and gives it at once.

    `folder` is where it works, `mode` is plan, ask, auto-edit or yolo (ask when it is not said: what would ask is then
    not run, and `End.needs_decision` lists it). `resume` takes a session up again, `fork` in a copy of it.
    `max_seconds`, `max_turns` and `max_cost` end it; there is no limit when none is given. The others are the
    program's options of the same names: `model`, `thinking`, `add_dirs`, `goal`, `allow_once`, `only_tools`. `env` is
    added to this process's environment.

    The prompt goes through the standard input and every option as an argument of its own: no shell reads either.
    """
    around = {**os.environ, **(env or {})}
    path = find_program(program, around)
    try:
        process = subprocess.Popen(
            [path, *_arguments(**options)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=around,
            shell=False,
            # In a group of its own, which is how it can be asked to stop there without this process being asked too.
            creationflags=subprocess.CREATE_NEW_PROCESS_GROUP if sys.platform == "win32" else 0,
        )
    except OSError as e:
        raise CodeArenaError(f"{path} did not start: {e}") from e
    # Half of a character that is two in UTF-16 has no UTF-8: what is around it is sent all the same.
    return Run(process, prompt.encode("utf-8", "replace"))


class Session:
    """Runs that follow each other in one session: each goes on where the one before ended.

    It is given what `start` is given. One run at a time: `wait` for one before the next.
    """

    def __init__(self, session: Optional[str] = None, **options: Any) -> None:
        self._id = session
        self._options = options
        self._last: Optional[Run] = None

    @property
    def id(self) -> Optional[str]:
        """The session's id, once its first run said it. Keep it to go on another day: `Session(id)`."""
        if self._last is not None and self._last.session:
            self._id = self._last.session
        return self._id

    def start(self, prompt: str, **options: Any) -> Run:
        """The next run. Options given here hold for it alone."""
        if self._last is not None and self._last._process.poll() is None:
            raise CodeArenaError("the session's last run has not ended: wait for it, or stop it")
        if self._last is not None and self._last.session is None:
            # It ended just now, or nobody read it: what it said of its session may still be on its way.
            self._last._threads[1].join(timeout=_AFTER_END)
        self._last = start(prompt, **{**self._options, "resume": self.id, **options})
        return self._last
