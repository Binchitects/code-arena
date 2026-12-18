# Changelog

## Unreleased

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
