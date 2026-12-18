# Changelog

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
