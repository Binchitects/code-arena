# Editor protocol: `code-arena ide --stdio`

An editor extension (the VS Code one, `editors/vscode/`) drives Code Arena through `code-arena ide --stdio`: one JSON
object a line each way, the same messages the in-process window speaks. The program is the agent; the editor is a
client of it. The same driver serves a window on another computer over SSH (`ide --ssh`); `--client` says which.

## Starting

    code-arena ide --stdio [--client vscode] [-C FOLDER] [--resume ID | --continue] [--folders]

- `--client NAME`: what is at the other end when it is not a window on another computer. The only name known is
  `vscode`. Any other value is refused: after its hello the driver writes `remote_refused{error}` (the error names the
  value, shown without control characters, and the one name it knows) and exits with 2. The driver reads the client's
  hello first when there is one, so the client's write does not meet a closed pipe; a client that ends without a hello
  is refused all the same. The flag is hidden from `--help`; this file is its description.
- Without `--client` nothing changes: the driver is the host of a window on another computer.

## Lines

Standard output is the protocol's alone: before anything runs, fd 1 is moved to a descriptor no started program
inherits and fd 1 is pointed at standard error (Unix). A line a tool or library prints goes to stderr. Standard input
is the other end's lines; its end is `quit`. Nothing is said after `bye`.

1. The driver says its hello first: `{"type":"remote_hello","protocol":2,"version":V,"home":H}`, plus `"client":"vscode"`
   when started with `--client vscode`.
2. The client says its hello: `{"type":"remote_hello","protocol":2,"version":V,"client":"vscode","can":[]}`.
   Lines before a hello are passed over (at most 200). It may carry `arena{url,key,gateway}`: the Arena key, used for
   this run only, in memory, never written down and kept out of the log.
3. A mismatch is refused: `remote_refused{error}` and exit 2. `protocol` and `version` must equal the driver's (the
   error names both sides); `client` must equal the driver's `--client` (absent on both sides for a window; an editor's
   client that omits it, or names another, is refused); `can` must be a list of strings when present.
4. Then the session's messages as the in-process window has them (`hello`, `state`, `send`, `turn_end`, ...). The
   driver sends no `state` until the client sends `{"type":"hello"}` (over the WebSocket the server does it). A line
   the driver addresses to a face carries `to_face` before `type` (`{"to_face":N,"type":...}`): `type` is not the first
   key, so a client reads the object, not the line's start. The driver
   says `{"type":"alive"}` every 5 s, whatever else it says; 15 s of silence is a dropped link.
   Whatever the other end supplies that a refusal or stderr repeats (a client name, a version) is shown with control
   characters removed and cut to 80 characters.
5. `{"type":"quit"}` ends the session: the driver says `bye` and exits.

`--folders` (with `--stdio`): no session; only `folders{path,files,key}` and `recent_folders{key}` are answered.

## `can`

A list of strings naming what the client performs itself. Empty in this first slice: the driver does everything. A
name unknown to the driver is not an error (it is passed over), so a client may say more than a driver knows.

## What `--client vscode` changes

- Provider apps (the coding apps the person has installed) stay usable: the session is the person's own on their own
  computer. For a window on another computer they are never run ("this session is driven by a window on another
  computer").
- A session another driver took up (`--resume`, `--continue`, a session opened in another window) still stops this
  one (USR1, as for a window), but the words differ: "Another window took this session up on this computer: Restart
  Code Arena takes it back here." (`remote_refused`, then `bye`). A client should show them and not restart by itself.
- After any `remote_refused` (a mismatch, an unknown client, a session taken up) the driver exits and the client must
  not start it again by itself: only the person's own action (a command, a button) does. A driver says its own hello
  before it refuses, so the client reads that first.
- A driver asked to stop (TERM) quits at once; updates are the editor's business (the driver asks no one).

## Safety

- Standard output carries the protocol and nothing else; the key in the hello is held in memory and kept out of the log
  and of every line the driver writes.
- Only the hello's `arena` key is taken from the client; the driver never writes it to disk.
- The extension has no telemetry; the driver sends nothing the session does not.

## Versioning

`protocol` stays 2: a message only ever gains fields, and a reader passes over a field it does not know. `client` and
`can` are optional hello fields added to protocol 2; a hello without them is a window on another computer. A change a
reader of an older build could not work with is a new protocol number.

## Windows

The stdio path builds on Windows (`cfg(not(unix))` forks) but is not run there. What is missing: the stdout guard
(no fd move, so a child that inherits the process's stdout can write into the protocol); the take-over by USR1 (no
signal; `take_over` only waits for the lock, which the other driver never hears of, so it refuses after 30 s), and so
`TAKEN_UP`, `TAKEN_UP_EDITOR` and `--resume` of a session another driver runs; a TERM-like stop (the extension kills
by handle: no `bye`, the lock is let go by the process's end). The lock itself (a file opened with no sharing) is
written but untested. Run the ide_stdio tests on Windows (they are Linux-only today: they use the fake ssh script).
