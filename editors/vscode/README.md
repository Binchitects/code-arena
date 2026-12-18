# Code Arena for VS Code

Chat with a coding agent in the VS Code side bar. The extension starts the `code-arena` program in your folder and
shows its chat in a view. Your files, models and sessions stay with that program; the extension collects no usage data.

This is a **preview**.

## Requirements

- A trusted workspace with a folder open (the agent reads and changes files in it). Virtual workspaces are not supported.
- VS Code 1.96 or later.
- Something to chat with: a model key of your own, or Farzan's Arena (its address and your key). You set these up in
  Code Arena, the same way as in the terminal or the web page; until then the chat says what is missing.
- The `code-arena` program. Each package of the extension carries the one for its platform, in the same version.

## Install

From a `.vsix` file (one per platform, attached to each release of Code Arena):

```
code --install-extension code-arena-vscode-<version>-<platform>.vsix
```

Platforms: `linux-x64`, `linux-arm64`, `darwin-x64`, `darwin-arm64`, `win32-x64` and `win32-arm64`. On a remote window
(SSH, WSL, container) install the package for the remote's platform: the extension runs where the folder is.

Limits you should know about:

- **Windows is a preview.** Its guard that keeps the program's output clean for the editor is proven by automated tests
  on Windows, not by long use.
- **macOS:** the bundled program is not signed or notarized yet, so Gatekeeper may stop it the first time. See
  `docs/vscode-publishing.md` in the repository for the workaround.

## First run

1. Open a folder.
2. Pick the Code Arena icon in the activity bar. The chat opens and the program starts.
3. The **Get started with Code Arena** walkthrough (Command Palette: *Welcome: Open Walkthrough*) goes through
   folder, sign-in, adding a selection and reviewing a change.

Once the program is ready the side bar also has **Projects**, **Sessions** and **Tools** (see below).

If the program cannot start, the view says why and offers the fix: **Choose the program…**, **Download Code Arena**,
**Restart**, **Show Log**, or **Open Folder**.

## Projects, Sessions and Tools

Three views in the Code Arena side bar, shown when the program is ready. They are the program's own lists, drawn
with the editor's tree, icons and filter (type in a view to filter it).

- **Projects**: the workspace folder, and when you are signed in to Arena your Arena projects with the current one
  marked. Click one to put the session in it. With Arena's models a project is needed before anything is asked of
  them: until you choose one the chat's box is off with a **Choose project** button, nothing is sent, and this view
  says why. The status bar shows the project (a warning while none is chosen). A session on one of your own providers'
  models needs no project.
- **Sessions**: this folder's sessions by day, the current one marked. **New Session**, **Resume Session** (click),
  **Search Sessions…** (the words inside the sessions). A new or resumed session waits for the running answer to end.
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
| Choose Project… / New Project… | Puts the session in one of your Arena projects, or makes one. Buttons on the Projects view. |
| New Session / Search Sessions… | Start a session, or find one by the words in it. Buttons on the Sessions view. |
| Set Permission Mode… | Ask, auto-edit, plan or yolo. A button on the Tools view. |
| Restart | Stops the program and starts it again. A button on the view. |
| Show Log | Opens the **Code Arena** log: states and the program's messages on stderr. Keys and chat text are never written to it. |
| Choose Program… | Picks a `code-arena` program and saves it in `codeArena.cliPath`. |
| Download Code Arena | Opens the releases page in your browser. |
| Refresh Farzan Tools | Asks the program again for Farzan's tool servers. |

## Settings

- `codeArena.cliPath`: path to the `code-arena` program. Empty uses the bundled one. Machine scope.
- `codeArena.startOnOpen`: start when the extension loads (default). When off, it starts when the chat view is first shown.
- `codeArena.statusBar`: when the status bar item shows: `problems` (default: not when everything works), `always`, `never`.
- `codeArena.registerMcpServers`: offer Farzan's tools (Arena's and Core Intel's, as far as your Code Arena settings and sign-in enable them) to this editor's own agent and to other extensions that use MCP servers (default off; machine scope). **Read this before turning it on:** the agent then receives your Arena key and sends what those tools return to whatever model it uses, which is not the model chosen in Code Arena. The key is held in memory, passed to the editor when a server starts, and never written to settings, state or the log. It needs VS Code 1.101 or later.
- `codeArena.logDriverOutput`: write the program's own error output to the log, with keys masked (default off; for problem reports).

## When something goes wrong

- The program is started again by itself up to three times after it stops, waiting 1, 2 and 4 seconds. After that it stays
  stopped, you get one notification, and the view offers **Restart** and **Show Log**.
- A program that starts but does not answer (no hello in 15 seconds, or no sign of life for 30) is restarted once, then reported.
- If Code Arena refuses the connection (for example, a version that does not match the extension), the reason is shown and
  nothing restarts by itself. Fix it, then **Restart**.

## How it works

The extension runs `code-arena ide --stdio --client vscode` and exchanges one JSON line each way over its stdin and
stdout. It first asks the program for its version (`code-arena --version`) and sends it back in its hello, so a bundled
program always matches. The protocol is described in `docs/editor-protocol.md` of the Code Arena repository.

## Build

```
make vsix                                         # without a bundled program, for testing
editors/vscode/scripts/build-vsix.sh --binary path/to/code-arena --target linux-x64
```

The script builds the page with `vite build --mode vscode`, compiles the extension, and zips the `.vsix` with `zip`.
