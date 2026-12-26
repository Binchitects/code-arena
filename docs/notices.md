# Notices when a run waits, ends or fails

Code Arena can tell you that a run waits for you, ended or failed while you do something else: a push to your phone or
another computer through an ntfy-style server, and a notice on this computer's desktop from the terminal's chat. Both are
off until you set them.

A notice says three things: what happened, the folder's name and how long it took, as in `Done: shop (4 min 10 s)`. It
never has your prompt, the answer, a command or a path.

## A push

In your own `settings.json`:

```json
{
  "notify.push": { "url": "https://ntfy.example.com/YOUR-TOPIC" }
}
```

| Key | What it is |
|---|---|
| `url` | The server's address with the topic. It has to be `https`. It may be a variable, `"${NAME}"`. |
| `token` | Only for a server that asks for one: `"keyring"` or a variable, `"${NAME}"`. A token written out in the file is refused. |
| `privateHost` | The one host that may be on this machine or its network, for a server of your own at home. For it `http` is taken too. |

- **The address works as a password.** Who knows the topic reads your notices and can send you some. Choose one nobody
  guesses. Code Arena does not show it: not in the log, an error, a transcript or the Settings editor, which only names
  the setting. To keep it out of the file as well, name a variable.
- **The token** goes into the system's keyring with `code-arena notify token`, which asks for it without showing it (or
  reads it from a pipe) and keeps it for that server alone. `code-arena notify token --forget` takes it away. Linux needs
  `secret-tool` (libsecret) and a keyring that runs.
- **An address on this machine or its network is refused**, and so is a name that resolves to one, unless
  `privateHost` names that very host. A redirect is not followed.
- **A project cannot set any of this**: these settings are read from your own file only.

What a push is: a POST to the address, the words as its body, the headers `Title: Code Arena` and `Priority` (4 when it
waits for you, else 3), and `Authorization: Bearer` with the token. While [phones](phone.md) are switched on it has one header more,
`Click: codearena://waiting`: a press on the notice in the ntfy app opens Code Arena's Android app on what waits (not tried on a phone
yet). It is the same for every notice and names no session.

## On the desktop

`"notify.desktop": true` is for the terminal's chat. A terminal known to say notices itself (kitty, WezTerm, iTerm2,
Ghostty, foot, rxvt-unicode) is asked to; in any other, and inside tmux or screen, the system's own way is used:
`notify-send` on Linux, `osascript` on macOS, PowerShell on Windows. The IDE's window has its own notices
(`codeArena.desktopNotifications`).

## When one is sent

- After a run that took at least `notify.afterSeconds` (60). The turns of a goal are one run, told of when the goal is over.
- When you seem away. The terminal's chat asks the terminal whether it is in front, and counts you as away after two
  minutes with nothing typed; the window, the browser's page and the editor's extension say the same of themselves. Where
  nothing says it (`-p`, a schedule), the notice is sent.
- Once an event. The question of [`/pr watch`](pull-requests.md#watching-its-checks) before a push is told of in place of
  the end of the turn that made the fix. That a watch ended (all checks passed, no fix left) is said in the chat only.
  Several questions waiting together are one; one left open does not keep a later run's from being told of. A sub-agent's end is none, and neither is a run you stopped.
- While a session on an SSH host goes on without its window, whose connection dropped
  ([reliability.md](reliability.md#remote-window-ssh)): nobody is at it then, so a question that waits and the end of the
  run are told of. The push is the host's to send, by the `notify.push` of the host's settings.
- `notify.perHour` (20) at most, all of this computer's Code Arenas together. The rest are left out. The times are counted in
  `notices-sent` beside your settings.

| Where | A push | On the desktop |
|---|---|---|
| The terminal's chat | yes | yes |
| `code-arena -p` | when it ends | no |
| The window, the browser and the editor's extension | yes | the window's own |
| A schedule's run | when it ends, its tries together | the action `notify` ([schedules.md](schedules.md)) |
| Another editor over ACP | no | no |

A server that is away costs a turn nothing: the notice goes from a thread of its own, waits 5 seconds at most and is tried
once. The chat says once that a notice was not sent; the IDE's driver writes it to the log. A `-p` run has shown its
result by then and ends at most 8 seconds later, with the same exit code. Ctrl+C ends that wait.

## Trying it

`code-arena notify test` sends one now, by every way that is set, and says what came of each:

```
Push: ntfy.example.com took it (200).
```

It ends with 1 when nothing is set or one of them was not sent.
