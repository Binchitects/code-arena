# Changelog

## 2.16.1 (2027-01-01)

- No change of the extension itself. It works with Code Arena 2.16.1.

## 2.16.0 (2027-01-01)

- No change of the extension itself. It works with Code Arena 2.16.0.

## 2.15.0 (2027-01-01)

- No change of the extension itself. It works with Code Arena 2.15.0.

## 2.14.0 (2026-12-28)

- No change of the extension itself. It works with Code Arena 2.14.0, which shows pictures to models that see them.

## 2.13.0 (2026-12-27)

- Code Arena is inside the extension: there is nothing to install beside it. VS Code picks the one for your system and
  updates both together. `codeArena.cliPath` still names another one.
- The extension has another identifier, `binchitects.binchitects-code-arena`. If the old one is still installed, this one
  says so and removes it at a press of a button. Your sessions and settings stay.
- Messages that wait: while the agent works, a message goes into the run or into a queue that you can change, order, hold
  and clear.
- Choosing another model changes its context size, tools, pictures and thinking levels at once, in what is shown and in what is
  sent.
- A setting is titled in words, as in Code Arena's window, with its key below it.

## 2.12.1 (2026-12-26)

- No change of the extension itself. It works with Code Arena 2.12.1.

## 2.12.0 (2026-12-26)

- No change of the extension itself. It works with Code Arena 2.12.0.

## 2.11.0 (2026-12-25)

- Edit in Place: select lines, say what to change, and accept, reject or say it another way. A change over several files
  shows its lines file by file, before you allow it and after, and each file can be compared.

## 2.10.0 (2026-12-25)

- Explain and Fix with Code Arena in the editor and on a problem, Review Changes in the Source Control view, a sign when
  an answer waits for you, the last answer's edits in one editor, Fork Session, and the backlog as a board. An edit
  that waits for your answer shows its lines, removed and added.
- With a folder inside a repository open, a change's file, its diff and Revert are of the right file, and a file with
  unsaved text is not reverted under you; see the program's changelog.

## 2.9.0 (2026-12-24)

- `/resolve` in the chat has the agent resolve the conflicts of a merge, a turn's work counts as checked only by a check
  that passed after the last change, and the agent can rename a symbol in every file at once; see the program's changelog.

## 2.8.0 (2026-12-23)

- The extension is at Code Arena 2.8.0: text left unsent in the view is kept and given back.

## 2.7.0 (2026-12-23)

- Rewinding works after a restart, answers can say what they cost, and secrets in what tools give are hidden; see the
  program's changelog.

## 2.6.0 (2026-12-23)

- `/pr watch` follows the checks of a pull request and has the agent fix what fails, with a question before every push;
  see the program's changelog.

## 2.5.0 (2026-12-23)

- Pull requests from the chat, "Needs sign-in" for your own MCP servers, a second model for parts of the work and a review
  after each turn; see the program's changelog.

## 2.4.1 (2026-12-23)

- Stricter rules for commands: a deny rule sees the program behind what starts it, and "Always for this session" covers
  less; see the program's changelog.

## 2.4.0 (2026-12-23)

- Answers are laid out as Markdown, the agent's questions are a card with options, and pictures can be pasted, dropped
  or chosen, also without an Arena server; see the program's changelog.

## 2.3.0 (2026-12-22)

- The page follows VS Code 1.151's look (rounded chat box with a round send button, toolbar-like footer, widget menus), and the skill, memory, backlog and plan-file work of the program; see the program's changelog.

## 2.2.0 (2026-12-21)

- A chat turn goes on until the work is done, and a thinking level the server refuses is dropped at once; see the program's changelog.

## 2.1.0 (2026-12-21)

- **Settings, Skills, Memory, Hooks, Plugins, Providers, MCP Servers and Permissions.** One view in the chat, opened from
  the chat view's "..." menu or the Command Palette (**Code Arena: Open Settings**, **Open Skills**, **Open Memory**,
  **Open Hooks**, **Open Plugins**, **Open Providers**, **Open MCP Servers**, **Open Permissions**). A provider's key is
  typed in a password field, sent to the program and not kept or logged by the extension.

## 2.0.0 (2026-12-18)

- **The extension carries no program.** It is only a view over the `code-arena` installed on the machine where your
  folder is (this computer, or the SSH host, WSL or container of a remote window), run headless. Install Code Arena on
  the machine where your folder is, then open this view. There is one package for every platform
  (`code-arena-vscode-VERSION.vsix`), with no `bin/` in it.
- The program is found by the `codeArena.cliPath` setting, then on `PATH`, then in the folders the install scripts use
  (`~/.code-arena/bin`, `%LOCALAPPDATA%\Programs\code-arena`, `~/.local/bin`, `~/.cargo/bin`, `/usr/local/bin`,
  `/opt/homebrew/bin`), so a VS Code started from a desktop launcher finds it too.
- The extension works with Code Arena 1.8.0 or newer. An older program, or one that speaks another protocol, is refused
  in words: the version found, the version needed, and how to update (the install command again; `code-arena update` from 1.8.0 on).
- A missing program says so plainly, names the machine (this computer, the SSH host, WSL, the container), shows the
  install command for its system, and has buttons: **Copy install command**, **Open terminal** (typed, not run),
  **Open install page**, **Choose program…**, **Check again**.
- Removed: the **Download Code Arena** command. The extension downloads nothing.
- New views in the Code Arena side bar: **Projects**, **Sessions** and **Tools**, native trees with the editor's own
  icons, filter and welcome content. They show once the program is ready.
- **Projects**: the workspace folder and, signed in to Arena, your Arena projects with the current one marked.
  **Choose Project…** and the status bar item put the session in one. With Arena's models a project is needed: until one
  is chosen the chat's box is off with a **Choose project** button, no request is sent, and the view says why.
- **Sessions**: grouped by day, the current one marked; **New Session**, **Resume Session**, **Search Sessions…**, and
  the tree's own filter. (The program has no rename or delete of a session, so there is none here.)
- **Tools**: the permission mode (**Set Permission Mode…**), built-in tools, MCP servers with their tools and state
  (**Retry Server**), other tool groups and plugins (turn on and off), and hooks (read only).
- A program that does not send a list is said so in the view, with a button to refresh.
- **Chats of the older .NET Code Arena.** When the program finds them on the machine where your folder is, a notification
  says how many and offers **Bring over** or **Not now** (said once); **Bring Over Older Chats…** (the Command Palette,
  the Sessions menu) does it later. The sessions brought over say "older Code Arena" in the Sessions view.

## 1.8.1

- The program's state is shown in words: not found, starting, ready, not answering, stopped, refused, no folder. Each
  problem has its own view with buttons (Choose the program, Download Code Arena, Restart, Show Log, Open Folder).
- A program that stops is restarted up to three times, then left alone with one notification. A program that is
  silent is restarted once, then reported. A refusal is never retried.
- Starting never throws: if something goes wrong it is written to the **Code Arena** log and shown once.
- New status bar item with the state, and the setting `codeArena.statusBar` (always, problems, never).
- New commands **Choose Program…** and **Download Code Arena**; commands are grouped under "Code Arena", with icons.
- New activity bar and view icons, a "Get started" walkthrough, and the key `Ctrl+Alt+/` (`Cmd+Alt+/` on macOS) for **Focus Chat**.
- The chat page uses the editor's own colours, fonts and controls, including high contrast themes.

## 1.8.0

- First release of the extension: the chat in the side bar, running the `code-arena` program for your folder.
- Add a selection or a file to the chat, review the agent's changes as diffs, revert them.
- Farzan's tools offered to the editor's own agent (off by default).
