# The VS Code extension's Projects, Sessions and Tools views

What the native IDE, the web page and the extension offered for each, what the driver already says, and what the
extension's three views read and send. Everything here is on the existing editor protocol (`docs/editor-protocol.md`);
the one addition is an optional `project` field.

## Audit (before the views)

Native IDE column read from `crates/ca-native/src`: `sessions.rs`, `sessions_arena.rs` (no rename or delete there),
`agent/tools_picker.rs` (`tools_set`), `tools_dialog.rs`, `mcp.rs`, `harness.rs`, `projects_view.rs`, `assistants.rs`.

| | Native IDE (`crates/ca-native`) | Web page (`web/src`) | Extension before | Driver messages |
|---|---|---|---|---|
| Sessions | list, new, resume, fork, search, Arena chats | none in the vscode layout | none | `sessions`, `session_new`, `session_resume`, `session_fork`, `session_search`/`session_found`, `arena_chats` |
| Rename, delete | no | no | no | none (the store has no such call), so the views have none |
| Tools | tools picker by group, tool settings, MCP servers, permission mode, hooks, plugins | permission mode select only | none | `tools`, `tools_set`, `servers`, `servers_retry`, `tool_settings`, `tool_mode`, `mode`, `plugins`, `plugin_set`, `hooks`, `permissions` |
| Projects | Project submenu ("In no project" and the projects the session may be put in), project page | none (no picker) | none | `projects`, `project_set`, `project_new`, `project_view`, `project_put_session`; refusal `refused{of:"send"}` + `project_needed` |

The rule (`crates/ca-cli/src/projects.rs`): signed in to Arena (managed edition) on an Arena that has projects, a
session on Arena's models needs a project before anything is asked of the model or sent to Arena (`refusal`). It is
checked when a turn starts (`ide.rs`, `turn`), so every message that starts one is refused: `send`, `again`, goals,
plan review and resume, loops. The words are `NEEDED`. A session on the person's own provider's model, signed out, or
on an Arena without projects needs none. The page ignored `project_needed`; the extension did not know of the rule.

## Driver side (additive)

`state` and `status` say `project{needed, held, current}` when the session is at rest (`ide_arena.rs`):
`held` is `projects::refusal(p).is_some()`, i.e. the next message would be refused for this model. The `projects`
said after `project_set` / `project_new` carries `held`. Nothing else changed. A driver without the field is taken to
ask for no project.

## What the views read and send

| View | Asked (once ready, and again when stale) | Read | Sent on a command |
|---|---|---|---|
| Projects | `projects` | `projects{items,current,suggested,problem,can_create}`, `state/status.project`, `project_needed`, `notice{of:project_*}` | `project_set{id}`, `project_new{name}` |
| Sessions | `sessions` (after `state`, `turn_end`) | `sessions{items}`, `session_found` | `session_new`, `session_resume{id}`, `session_fork{id}`, `session_search{words}` |
| Tools | `tools`, `servers`, `plugins`, `hooks`, `tool_settings` | the same names, `state/status.mode`, `turn_start`/`turn_end` | `tools_set{group,on}`, `servers_retry{name}`, `plugin_set{name,on}`, `mode{mode}` |

When the program is ready without the chat page open, the extension itself says `hello` (the driver answers the lists
before it, which `ide_stdio_local` tests). A list not answered in 8 s is said to be unsent by the program (the view's
welcome content: an older program ignores a message it does not know).

## The project gate

- `codeArena.projectHeld` is true while the driver says `held` (or has refused for want of a project). The Projects
  tree is then empty, so its welcome content shows with **Choose Project**; the status bar item warns.
- The page gets `{t:"gate", held, text}`: its box and Send button are off and a line with a **Choose project** button
  shows. The button asks the host for the command by name (`chooseProject`), as the other buttons do.
- The host does not write a turn-starting line (`send`, `again`, `goal_set`, `goal_resume`, `goal_next`, `plan_review`, `loop_add`, `review_start`, `inline_edit`:
  a goal's and a plan review's words are said as the next turn, `ide_goal.rs`, `ide_plan.rs`) while held: it logs it,
  tells the page and shows a warning with a **Choose Project** button. Lines such as `stop` and `answer` pass. Explain, Fix, Review Changes and
  Edit in Place go through the same gate.
- A driver that refuses without having said `project` (the field is absent): its `project_needed` holds the gate until
  the next `state` or `status` (a model or session switch), which lets it go; the driver then decides again. The
  driver's own sentence, which names `/project N`, still shows in the thread; the editor's sentence is the one in the
  warning and the page.
- The model decides: `held` is false for one of the person's own providers' models, and the `status` after a model
  change says so (tested against the real program in `farzan_project.rs`).
- Choosing: a Quick Pick of the non-archived Arena projects (the one suggested for the folder marked) then
  `project_set`. Signed out of Arena: the view lists the folder and says the driver's reason; nothing is held.

## Tools: what is read only

Each tool leaf shows what the tool's own settings say (`tool_settings`: off, and how it asks). It is not toggled here:
`tool_settings_set` writes the person's settings file at a level and its effect on the other settings of that level was
not checked. A tool group (an MCP server's, the Arena project's) and a plugin can be turned on and off, as the native IDE
does (`tools_set`, `plugin_set`). Hooks and their trust are read only.

## Cost

Every `state` line is parsed once on the extension host for all that read it there (the page parses it too), up to 16 MiB; other lines are not
parsed unless a view reads their kind (found by the first 64 characters, as `protocol.ts` does).

## Verified, and not

The real VS Code on Linux, with a stand-in model: `make vscode-real` (what it proves is in `vscode-publishing.md`). Not
in it: the trees' own buttons, among them Fork Session (checked with the fake editor), macOS, Windows and remotes.

## What the chat page itself does

Inside the chat the page handles what the driver asks of it, so no command typed in the box ends in nothing:

| Typed or said | What opens |
|---|---|
| `/tasks` | the Tasks panel: plan, checklist, goal (pause, resume, cancel, the goals waiting) and jobs |
| `/goal TEXT` | the goal form, with the text filled in (a check, and a limit of steps or minutes) |
| `/loop` | the Loops panel: each loop with Stop, and a form for a new one |
| `/context` | the Context panel |
| `/resume`, `/projects` | in the editor, the Sessions and Projects views of the side bar; in the browser, the page's own lists |
| `/` | the menu of the chat's commands, your commands and the skills: type to narrow it, Up and Down, Enter or Tab to choose, Escape to close |

Also in the page: **Show earlier messages** at the top of a long thread (and loading more on scrolling up); an
**Account** item in the status line (sign in to Arena with user name, password and, if asked, the authenticator's code;
sign out; the providers of your own, added with a masked key); and the trust questions: the project's hooks with the scripts they run (listed with their hashes) and plugins not as they
were trusted (the folder's hash) come as dialogs whose first and default answer is "Not now", and are asked again only when
what they list changes; the folder's own trust is a Restricted Mode note with a Manage button (the page does not open it
unasked). The page never trusts anything by itself, and VS Code's own Workspace Trust is not mapped to Code Arena's. Not in the page:
signing in with a device code (Arena has none), attachments, and the views for skills, memory, hooks and plugins as lists.
