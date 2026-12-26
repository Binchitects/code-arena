# Code Arena for VS Code

Chat with a coding agent in the VS Code side bar. The extension brings the `code-arena` program with it, runs it on the
**machine where your folder is** (headless, `code-arena ide --stdio --client vscode`) and shows its chat. Your files, models
and sessions stay with that program; the extension downloads nothing and collects no usage data.

This is a **preview**.

**Before you install:** you need a model to chat with (a key of your own, or Farzan's Arena), and nothing else: the
program inside is for this extension alone. It is not put on your `PATH` and makes no menu entry. What you ask, and the
parts of your files the agent reads for it, go to the model you chose. Signed in to an Arena, your chats are kept there
too, unless you turn that off (`arena.syncChats`). The extension itself sends nothing anywhere.

![A change waits for your answer: the chat's card, a badge on the icon and a word in the status bar](https://raw.githubusercontent.com/Binchitects/code-arena/main/docs/pictures/vscode-question.png)

![A review's finding in the Problems list and under its line](https://raw.githubusercontent.com/Binchitects/code-arena/main/docs/pictures/vscode-review.png)

## Requirements

- One of these systems, for the package with the program inside: Linux (x64, arm64), Alpine (x64, arm64), macOS (Intel,
  Apple silicon), Windows (x64, arm64). VS Code picks the right one. On any other you get the package with no program;
  see "Without the program inside".
- A trusted workspace with a folder open (the agent reads and changes files in it). Virtual workspaces are not supported.
- VS Code 1.96 or later.
- Something to chat with: a model key of your own, or Farzan's Arena (its address and your key). You set these up in
  Code Arena, the same way as in the terminal or the web page; until then the chat says what is missing.

## Install

From a `.vsix` file, attached to each release of Code Arena. Take the one for the machine where your folder is:
`code-arena-vscode-<version>-<system>.vsix`, where the system is `linux-x64`, `linux-arm64`, `alpine-x64`, `alpine-arm64`,
`darwin-x64`, `darwin-arm64`, `win32-x64` or `win32-arm64`:

```
code --install-extension code-arena-vscode-<version>-linux-x64.vsix
```

On a remote window (SSH, WSL, container) install the extension in the remote, as VS Code offers: it runs there, with the
package for that machine's system.

**From the older extension.** Up to 2.12 the extension's identifier was `binchitects.code-arena`; now it is
`binchitects.binchitects-code-arena`, which to VS Code is another extension. If the old one is still installed the new one
says so, waits, and has a button that removes the old one. Your sessions and settings stay as they are.

Which program is used: the `codeArena.cliPath` setting, else the one inside the extension, else the one installed on the
machine (next section).

**Updates.** VS Code updates the program inside together with the extension. `code-arena update` is not for it and says so.

**Beside a Code Arena you installed yourself** (for the terminal or its own window): both keep the same sessions,
settings and sign-ins, in the same place. Different versions work side by side, with these limits:

- A setting that one of them does not know is left in the file, and only the other uses it.
- Signing in, or changing a provider, with the older one writes the sign-in file again without what only the newer one
  keeps there.
- If a version changes how sessions are stored, the first program of that version upgrades the store, and keeps a copy of
  the old one. An older program then refuses the store, says so and changes nothing: update that one too. The last such
  change was before 1.8.

What must outlive the editor needs a Code Arena you install yourself, as VS Code deletes the program inside at an
update: the PET on your desktop, a start at login, the system's timer for schedules, menu entries. The program inside
says so when it is asked for one of them.

### Without the program inside

`code-arena-vscode-<version>.vsix` is the same extension without a program, for systems not listed above. It uses the Code
Arena installed there (1.8.0 or newer; **Edit in Place** needs 2.10.0).
**Install Code Arena on the machine where your folder is, then open this view.** On Linux or macOS:

```
curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh
```

On Windows (PowerShell):

```
irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex
```

See the Install section of the [README](https://github.com/Binchitects/code-arena#install). If the program is not
found, the view says so, shows this command for your system, and has buttons to copy it, to type it in a terminal
(it is not run until you press Enter), to open the install page, to choose a program, and to check again.

It looks for `code-arena` (`code-arena.exe` on Windows) on `PATH`, else in the folders the install scripts and package
managers use (`~/.code-arena/bin`, `%LOCALAPPDATA%\Programs\code-arena`, `CODE_ARENA_INSTALL_DIR`, `~/.local/bin`,
`~/.cargo/bin`, `/usr/local/bin`, `/opt/homebrew/bin`), because VS Code started from a desktop launcher often has no shell
`PATH`. An older program is refused with its version, the version needed and how to update it. A newer one keeps working.

Limits you should know about:

- **Windows is a preview.** Its guard that keeps the program's output clean for the editor is proven by automated tests
  on Windows, not by long use.

## First run

1. Open a folder.
2. Pick the Code Arena icon in the activity bar. The chat opens and the program starts.
3. The **Get started with Code Arena** walkthrough (Command Palette: *Welcome: Open Walkthrough*) goes through
   folder, sign-in, adding a selection and reviewing a change.

In the chat an answer is laid out as it is written in Markdown (headings, lists, tables, code, links), a file it names
opens in the editor, and a question the agent asks is a card: pick with the mouse or `1` to `4`, or write your own words,
then `Enter`. Pictures can be pasted in the box, dropped on it or chosen with the paperclip where the program takes them.

Once the program is ready the side bar also has **Projects**, **Sessions** and **Tools** (see below).

When an answer waits for you (a permission, a question), the Code Arena icon has a badge and the status bar says
**needs you**. With the chat out of sight there is one message too, with a **Show** button. With several folders open the
session works in the first; the chat's title says which.

While an answer is written, Enter sends your message into it (it is read at the next step) and Ctrl+Enter (Cmd+Enter on
macOS) queues it for when the work is over; both have a button, and the queue is a list over the box. The Code Arena setting
`chat.whileWorking` (`steer` or `queue`, in **Open Settings**) says which of the two Enter does. A question asked from the
editor goes the way Enter does. The queue needs code-arena 2.13; an older program reads each message at the next step.

If the program cannot start, the view says why and offers the fix: **Copy install command**, **Open terminal**,
**Open install page**, **Choose program…**, **Check again**, **Restart**, **Show Log**, or **Open Folder**.

## Projects, Sessions and Tools

Three views in the Code Arena side bar, shown when the program is ready. They are the program's own lists, drawn
with the editor's tree, icons and filter (type in a view to filter it).

- **Projects**: the workspace folder, and when you are signed in to Arena your Arena projects with the current one
  marked. Click one to put the session in it. With Arena's models a project is needed before anything is asked of
  them: until you choose one the chat's box is off with a **Choose project** button, nothing is sent, and this view
  says why. The status bar shows the project (a warning while none is chosen). A session on one of your own providers'
  models needs no project.
- **Sessions**: this folder's sessions by day, the current one marked. **New Session**, **Resume Session** (click),
  **Search Sessions…** (the words inside the sessions), **Fork Session** (the branch button: a copy to go on from). A new or resumed session waits for the running answer to end.
  A session cannot be renamed or deleted here: the program has no such request.
- **Tools**: the permission mode (click to change it; yolo asks first), the built-in tools, MCP servers with their
  state and tools (**Retry Server** for a failed one), other tool groups and plugins (the eye button turns one on or
  off; a change made while an answer is written takes effect when it ends). Each tool shows whether its own settings
  turned it off and how it asks; hooks are read only.

A program too old to send a list is said so in the view, with **Refresh**.

## Commands

All are in the Command Palette under "Code Arena".

| Command | What it does |
|---|---|
| Focus Chat (`Ctrl+Alt+/`, `Cmd+Alt+/` on macOS) | Shows the chat view. |
| Add Selection to Chat | Puts the selected code, with its file and lines, in the message box. Also in the editor's context menu. |
| Add File to Chat | Adds the current file. Also in the editor's and the explorer's context menu. |
| Explain with Code Arena | Asks what the selected lines do, or the problem at the cursor, or the function around it. In the editor's context menu, and in the lightbulb of a problem. It asks for no change. |
| Fix with Code Arena | The same places; asks for the problems there to be fixed. The change is asked about as your permission mode says. A file with unsaved text is saved first, if you agree. |
| Edit in Place… | Changes the selected lines, or the cursor's, as you say in a box: the file opens beside what it would be, and you accept it, reject it or say it another way. It is no message of the chat, runs no tool and works while the agent works. In the editor's context menu. Needs Code Arena 2.10.0. |
| Accept Proposed Edit / Reject Proposed Edit / Change the Words… | The buttons of that editor. Accept is one edit, which one Undo takes back; the file is not saved. |
| Review Changes… | Reviews the uncommitted changes, this branch over its base, or the uncommitted changes for security faults alone. The findings come in the Problems list, and each has **Fix with Code Arena** and **Dismiss this finding** in its lightbulb. Also a button in the Source Control view. |
| Show Last Answer's Edits | Opens the files the last answer edited in one editor, before and after. A button on the chat view. Files a command changed are not among them. |
| Choose Project… / New Project… | Puts the session in one of your Arena projects, or makes one. Buttons on the Projects view. |
| New Session / Search Sessions… | Start a session, or find one by the words in it. Buttons on the Sessions view. |
| Set Permission Mode… | Ask, auto-edit, plan or yolo. A button on the Tools view. |
| Open Settings / Skills / Memory / Hooks / Plugins / Providers / MCP Servers / Permissions | Opens that section of the Code Arena settings view in the chat: every setting with a search, skills, what is remembered, hooks and their trust, plugins, your own providers (the key is typed in a password field and never shown again), MCP servers and permission rules. Also in the chat view's "..." menu and the chat's More button. |
| Restart | Stops the program and starts it again. A button on the view. |
| Show Log | Opens the **Code Arena** log: states and the program's messages on stderr. Keys and chat text are never written to it. |
| Choose Program… | Picks a `code-arena` program to use instead of the one inside and saves it in `codeArena.cliPath`. |
| Copy Install Command | Copies the install command for this system (shown when the program is not found, or too old). |
| Open Install Terminal | Opens a terminal on the machine where your folder is with the install command typed, not run. |
| Open Install Page | Opens the Install section of the Code Arena README in your browser. |
| Check Again | Looks for the program again and starts it. |
| Refresh Farzan Tools | Asks the program again for Farzan's tool servers. |

## Settings

- `codeArena.cliPath`: path to a `code-arena` program to use instead of the one inside the extension. Empty uses that one (or, in the package without one, the installed one: see Install). Machine scope.
- `codeArena.startOnOpen`: start when the extension loads (default). When off, it starts when the chat view is first shown.
- `codeArena.statusBar`: when the status bar item shows: `problems` (default: when something is wrong or an answer waits for you), `always`, `never`.
- `codeArena.registerMcpServers`: offer Farzan's tools (Arena's and Core Intel's, as far as your Code Arena settings and sign-in enable them) to this editor's own agent and to other extensions that use MCP servers (default off; machine scope). **Read this before turning it on:** the agent then receives your Arena key and sends what those tools return to whatever model it uses, which is not the model chosen in Code Arena. The key is held in memory, passed to the editor when a server starts, and never written to settings, state or the log. The editor connects to those servers by itself, so this computer has to know the name in Core Intel's address (from DNS or its hosts file); Code Arena's own sessions can do without that. It needs VS Code 1.101 or later.
- `codeArena.logDriverOutput`: write the program's own error output to the log, with keys masked (default off; for problem reports).

## When something goes wrong

- The program is started again by itself up to three times after it stops, waiting 1, 2 and 4 seconds. After that it stays
  stopped, you get one notification, and the view offers **Restart** and **Show Log**.
- A program that starts but does not answer (no hello in 15 seconds, or no sign of life for 30) is restarted once, then reported.
- If Code Arena refuses the connection (for example, the program is older than 1.8.0 or speaks another protocol), the
  reason is shown with the versions and how to update, and nothing restarts by itself. Update Code Arena on that
  machine, then **Check Again**.
- "The program that came with this extension is no longer there": a virus scanner may have taken it. Reinstall the
  extension, and tell the scanner's owner if it happens again.
- "This package of the Code Arena extension is made for another system": VS Code installs a `.vsix` file whatever
  system it is for. Take the file named for the system where your folder is, or let the Extensions view pick it. A Code
  Arena installed on that machine is used meanwhile, if there is one.
- "permission denied": the program may not be started from the extension's folder, for example in a home mounted `noexec`.
  Install Code Arena elsewhere and name it in `codeArena.cliPath`.

## How it works

The extension runs `code-arena ide --stdio --client vscode` on the machine where the folder is and exchanges one JSON line
each way over its stdin and stdout. It first asks the program for its version (`code-arena --version`) and sends it back
in its hello. The protocol is described in `docs/editor-protocol.md` of the Code Arena repository.

## Build

```
editors/vscode/scripts/build-vsix.sh                                              # the package without a program
editors/vscode/scripts/build-vsix.sh --binary code-arena --target linux-x64       # with the program inside, for one system
```

The script builds the page with `vite build --mode vscode`, compiles the extension, and zips the `.vsix` with `zip`.
`scripts/vsix-all.sh` makes all nine from a release's archives.
