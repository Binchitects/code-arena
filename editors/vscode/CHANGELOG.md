# Changelog

## Unreleased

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
