# The PET

A character on your desktop whose badge says how the work stands: something waits for your answer, something runs, it is
done, or it failed. It is off until you turn it on. Its characters, and how to draw one, are in [pets.md](pets.md).

```sh
code-arena pet on             turns it on and shows it (pet.enabled in the settings)
code-arena pet                shows it, or hides it; a key of your desktop's may run this
code-arena pet status         whether it runs, what is shown, whether it comes at login (--json for a program)
code-arena pet stop           ends it, and waits until it has ended
code-arena pet off            turns it off, and ends it; it does not come at login until `pet on`
code-arena pet login on       it comes when you log in; login off, login status
```

## What you see

- At rest: the character and its badge, no more. Drag it where you want it; it comes back there. Press it, and the rest
  opens: what waits, the jobs at work, the [quick chat](quick-chat.md), the IDEs that are open. The arrow at its foot closes that again, and it closes by
  itself when nobody touched it for two minutes. From then on the character moves only when the state of the work changes.
- A line for each IDE that is open, with how its work stands, and a button that brings its window to the front.
- The tray's icon, where the desktop has a tray: what waits, show or hide, open Code Arena, start at login, quit.
  GNOME has none without an extension (Ubuntu brings one).
- With no tray, hiding the PET ends it, and it says so first: `code-arena pet` brings it back. A reminder whose time comes
  meanwhile is told at the next start of the PET or the IDE.

## It stays when the IDE closes

With `pet.background` on, as it is at first, the PET is a small process of its own. The first IDE that opens starts it, and
it goes on when the last one closes, until its Quit. There is one of it, however often it is started.

- Closing the IDE's window is File > Exit then. While an answer is written or a job runs, Exit offers a third way: **Keep
  Working in the Background**. The window goes, the work goes on, the badge says how it stands, and the PET brings the
  window back.
- With `pet.background` off the PET is a window of the IDE's and goes with it. While it is shown, closing the main window
  hides that window and the IDE goes on, until the PET's Quit.
- What it costs: at rest it waits, and once an hour it reads from a small file whether the day's look for a newer Code Arena is due (`update.auto`; only that look goes over the network: once a day, and up to three times more within the hours when nobody was reached); while a reminder waits it looks at the clock once a minute. Measured on Linux: 25 MB for the process that stays and 53 MB for the
  character's window, and neither did anything for a minute (`scripts/pet-budget.sh` measures it on your machine). The
  window's process ends two minutes after it was hidden.

## Its own tasks

A quick question and a task started from the PET work in a session of the PET's own: in the folder `pet.folder` names, else in the
trusted folder an IDE had last, else in an empty folder of its own (`code-arena-pet`, beside Code Arena's data folder). A
folder you have not trusted is refused: open it in the IDE first. That session is there while there is work, and ends half
a minute after. It has the tool servers of your settings only for a task. A task that asks shows its question; Open shows
it whole in a window of its own, with Allow once and Deny. How a task ended stands at the foot of the card.

The PET can never say "always", change the mode, trust a folder or change a setting.

## What each system lets it do

| | |
|---|---|
| Windows, macOS | Stays on top, in no task bar and no Dock. New there: nobody has looked at it for long on real machines yet |
| Linux with X11 | Stays on top on every workspace, in no task bar |
| Linux with Wayland | The same through XWayland, which nearly every desktop has. On a scaled screen it may look a little soft. Without XWayland it is an ordinary window: others may cover it, and the desktop puts it where it likes |

- **On X11, and so through XWayland too, any program of yours can press keys in another's window** and read what is typed
  there. So the window of the PET that stays has no Allow and no Deny, on any system: it has Open, and the question has a
  window of its own. That one takes the pointer only where the desktop is X11 alone; a program that presses the pointer there
  can still say Allow once, for the one call shown. Return starts no task: Start does, and only
  the pointer presses it.
- **A minimized window on Wayland.** The desktop lets no program bring it back. The PET says so when you ask for one:
  press Code Arena's picture in the dock, or choose the window in the overview.
- Full-screen programs: the character lies over them where it stays on top. Hide it for a film.
- Every window of the PET's is drawn by the processor, never by the graphics card, whose driver would hold hundreds of MB and never
  rest. When it cannot be drawn, it ends with a word in the log and `code-arena pet status` says why; the tray's icon stays.

## Start at login

`code-arena pet login on`, or the tray's row, writes one entry for you alone: a file in `~/.config/autostart` on Linux, an
agent in `~/Library/LaunchAgents` on macOS, a value under your `Run` key on Windows. At login only the tray's icon comes; if
no tray has answered after 15 seconds, the character does. `code-arena uninstall` takes the entry away. With a
`CODE_ARENA_HOME` there is no start at login: the desktop does not know the variable. `code-arena pet off` takes the entry
away and `pet on` puts it back. With the PET turned off in the settings file instead, the entry starts it once more at the
next login, for nothing, and goes then; it is back when the PET stays again.

Logging out ends the PET on most desktops. Where it lives on (another login of yours is open, or you log in again within
seconds), it belongs to a desktop that is no more. The first Code Arena you start on the new desktop, or the start at login,
tells it so. It looks whether its own desktop still answers, and if not it ends once nothing is at work in it, and a new
one comes in its place. A task of its own that waited for an answer there ends with it, as nobody could be shown the
question.

## Updates

The PET that stays looks once a day for a newer Code Arena, as the window and the terminal chat do, so that you get one
though you never open them, and says on the desktop what came of it (`update.auto`, in the [README](../README.md)).
Where the desktop cannot say it, the next Code Arena that is opened does.

The PET runs the program's file for as long as it stays. On Linux and macOS a new version takes its place when the PET is
next used, once nothing is at work in it. On Windows Scoop and winget cannot replace a program that runs: the PET's menu then offers to quit and update. See
[install.md](install.md#updates-when-a-package-manager-installed-it).
