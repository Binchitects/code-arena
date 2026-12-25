# The feature panels: Settings, Skills, Memory, Hooks, Plugins, Providers, MCP servers, Permissions

One view of the page, "Code Arena", with a section for each of the features that had no place in the chat. The browser
page and the VS Code extension show the same view: the extension is only the window, the page draws it, and the
`code-arena` program does the work with the messages it already had. Nothing in the program changed for it.

## Where to open it

- **Browser page and VS Code chat:** the **More** button (three dots) in the chat's bottom bar, beside Schedules, lists
  the sections. Choosing one covers the page with the view on that section. Esc or the arrow at the top goes back to the
  chat. In the browser page's Coding mode the activity bar opens Memory, Skills and Settings (the gear at its foot) too.
- **VS Code:** the same commands are in the Command Palette as **Code Arena: Open Settings**, **Open Skills**, **Open
  Memory**, **Open Hooks**, **Open Plugins**, **Open Providers**, **Open MCP Servers** and **Open Permissions**, and in
  the chat view's own "..." menu (the `view/title` menu, outside the buttons). A command brings the chat view forward
  and tells the page which section to show (`{t:"panel", section}`, host to page); asked before the page has loaded, it
  is kept and shown when the page says it is ready.

## What each section does

| Section | Shows | Changes | Driver messages |
|---|---|---|---|
| Settings | Every setting, grouped by section, searched by words, with the value in force, where it comes from, its default and why it is locked (edition or an organization) | A value for you or for this project; "Reset to default" forgets it in that file. A setting that is an object opens `settings.json` | `settings_schema`, `settings`, `set_setting{key, value, where}` (null forgets), `setting_kept`, `setting_refused`, `user_file`, `save_user` |
| Skills | The skills by whose they are | The switch for the skills that come with Code Arena; a new skill (this project, yours, Arena's). Edit: one of yours is edited in the view; a project's opens in VS Code's own editor | `skills`, `skill_new`, `skill_made`, `set_setting` (`skills.builtIn`), `user_file`, `save_user`; host `open` |
| Memory | What is remembered, whose it is, whether it is kept in Arena or here, the project's notebook | Remember (project or yours), edit (keeps the new words, then forgets the old ones), forget (asks again first) | `memory`, `memory_remember`, `memory_forget` |
| Hooks | The hooks that run, and the project's hooks that wait to be trusted | Trust: lists each command and asks again; only the hooks listed are trusted (the `digest` that was shown is sent back). Hooks are written in `settings.json`, which opens in the view | `hooks`, `hooks_trust`, `user_file`, `save_user` |
| Plugins | Each plugin, what it brings, whether it is on, whether the project asks for it | On or off, install from a folder or a git address (asks again, saying what a plugin may run), remove (asks again) | `plugins`, `plugin_set`, `plugin_install`, `plugin_remove` |
| Providers and Accounts | The Arena account (read only) and your own providers: where each key comes from, never the key | Add a provider (the key is a password field, sent as `api_key` and emptied from the page at once), remove one | `account`, `providers`, `provider_add`, `provider_added`, `provider_remove`, `provider_removed` |
| MCP Servers | Each server and where it stands (connected, connecting, not reachable, failed) with its error and protocol; one that needs a sign-in names the command that makes it ([mcp-sign-in.md](mcp-sign-in.md)) | Try one or all again. Servers are declared in `settings.json` (`mcpServers`), which opens in the view | `servers`, `servers_retry`, `user_file`, `save_user` |
| Permissions | The rules of this session, the answer style, the sandbox | Allow, refuse or take away a rule; choose the style | `permissions`, `permission_set`, `output_styles`, `output_style_set`, `sandbox` |

## Behaviour worth knowing

- A reply is taken as fresh state whatever `key` it carries, because the native Tools view asks for the same lists.
  The panels' own requests carry `panel:SECTION` as their key.
- Messages the program keeps for the end of a running turn (for example `hooks_trust`, `provider_add`, `permission_set`)
  say `deferred`; the section shows "Waiting for the answer to end" until its answer comes. Lists are answered at once.
- Settings are kept when a field changes or is left, never per keystroke. The program checks the value again and may
  refuse it; its words are shown under the setting.
- A control that the program did not take (a change kept for the end of the turn, a refusal) goes back to what is in force,
  and says why. A file with changes not saved holds the view open until it is saved or closed (asked first).
- A change to a skill, a plugin, a memory or the output style changes what the model is told. None of that was tried
  against a live gateway.

## What the program has no message for

Said plainly, so a gap is not taken for a bug of the view:

- Skills: turning one skill on or off, and deleting one (the whole Built in group has a switch, `skills.builtIn`), and editing one that is not yours or the project's (Arena's, a plugin's,
  built in). Export and import exist as messages (`skill_export`, `skill_import_preview`, `skill_import`) and are not in
  the view yet.
- Memory: changing one in place. An edit is a remember followed by a forget, so for a moment both exist.
- Hooks: turning one on or off, editing one. They are written in `settings.json`.
- Plugins: editing one.
- Providers: asking a provider whether its key still works (adding one checks the key once, by listing its models), and
  signing in to Arena (the account is shown; signing in is the chat's).
- MCP servers: adding or removing one through a message. They are declared in `settings.json`.
- Usage: no panel; the Metrics button in the status line has the numbers.

## What the browser page takes from the window

- **The theme.** The page shows the theme the window shows, from the same settings, and goes with the system's dark and light
  when the window does. Its picker (the Theme button at the top, the palette icon at the foot of the activity bar, or
  Ctrl+K Ctrl+T where the browser lets the page have those keys: most keep Ctrl+T for a new tab) offers every theme by
  name, shows the one marked, and keeps a choice where the window's picker keeps it. On a system that asks for more
  contrast the page shows a high contrast theme while the theme goes with the system; a theme chosen by name stays. A
  theme that an editor extension brings is known to the window only: the page then shows Code Arena Dark, or Code Arena
  Light when the name says light.
- **Colours, sizes, fonts and the icons it draws** are written for the page from the window's own
  (`web/src/generated/`), and a test fails when they are old: `scripts/in-builder.sh env WRITE_PAGE_LISTS=1 cargo test -p ca-native page_lists` writes them again.
- **The activity bar** has the page's views, the ones it opens over the chat, and at its foot the terminal, the colour theme,
  the accounts and the settings.
- **What the page does not have** is listed in `web/src/not-yet.ts`, each with why and the release it is meant for: twelve of
  the window's 26 views, and the messages only the window sends. A test keeps the list true.

`scripts/ui/pair.sh` takes pictures of both side by side, in eight states, to look at.

## The Tests view of the native window

The native window has views of its own; this one is not in the page. **Tests** (the beaker in the side bar, or "Show
Tests") lists the project's tests by file.

- The list is made by `code-arena tests --list` when the view is first shown. **Opening a folder runs nothing.** Where
  this Code Arena has no such command, the view says so in words. Refresh in its title makes the list again.
- Run a test or a file with the button on its row, Ctrl+Enter, or its menu (a right-click, the Menu key, Shift+F10). A
  file's tests run one after the other. **Test: Run Test at Cursor**, **Run Tests in Current File**, **Rerun Failed
  Tests** and **Cancel Test Run** are in the command palette. Files that are not saved are saved first.
- How a test ended is on its row, in an icon and in words, and in the editor's margin on the test's line. A breakpoint on
  that line is shown in its place. What a failed test said is under the list when its row is lit.
- **Fix with Agent** puts the failure in the chat's box. Nothing is sent until you send it.
- **Debug Test** starts the launch configuration that has the word "test" in its name, with the test's file and line as
  `${file}` and `${lineNumber}`; where there is none, it says so. It makes none for you.
- Tests are listed and run only in a folder that is trusted, since both run the project's own code.

The marks in the margin stay on their lines while you edit, until the test runs again. The window gives a screen reader
no names of its own yet, in this view as in the others.

## Not verified

The view was drawn and tested as data and as source (the web tests and the extension tests, with a fake driver). It was
not run in a real VS Code, on Windows or macOS, or against a live Arena server.
