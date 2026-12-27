# Documents

What is written down about Code Arena, by what it is for. The [README](../README.md) in the root tells how to install
and start. Each page says what it covers and, where it matters, what it has not been tested on.

## Using Code Arena

| Page | What it is |
|---|---|
| [browser.md](browser.md) | The browser the agent opens, drives, reads and measures, and the Browser view |
| [web-fetch.md](web-fetch.md) | The `web_fetch` tool: what it reads, which addresses it refuses, how it asks |
| [code-questions.md](code-questions.md) | The `code_nav` and `code_change` tools: definitions, references and problems, renames and quick fixes from the language servers or the code index, and what is told after an edit |
| [edits.md](edits.md) | How `edit_file` finds the place to change: by the old text, or by line numbers of what was read; what is refused, and the setting; notebooks cell by cell |
| [edit-in-place.md](edit-in-place.md) | Ctrl+I in the window, and Edit in Place in VS Code: lines of a file changed where they stand, what is sent, when it ends |
| [agent-debugger.md](agent-debugger.md) | `debug_test`: a helper that answers a question with a debugger. Off by default |
| [mentions.md](mentions.md) | What an `@` in a message sends (files, pictures, symbols, pages), pictures without Arena, the pictures that tools make, and one of your screen (`/screenshot`) |
| [run-code-safe-mode.md](run-code-safe-mode.md) | What a safe `run_code` run may and may not do, per system, with its limits |
| [acp.md](acp.md) | `code-arena acp`: Code Arena in an editor that speaks the Agent Client Protocol |
| [app-sources.md](app-sources.md) | Using the sign-in of a provider's own app as a chat's source |
| [outside-agents.md](outside-agents.md) | A sub-agent's tasks done by another agent program: turning it on, what holds it and what does not, checking one |
| [checks.md](checks.md) | What counts as a check at a turn's end, which tests a change reaches, coverage of the changed lines, flaky tests, the last passing state |
| [undo.md](undo.md) | `/rewind`, `/plan undo` and **Agent changes**: what goes back, after a restart too, and what does not |
| [reliability.md](reliability.md) | What survives a power cut, a kill, a full disk or an outage, backup and restore, and what does not |
| [ssh.md](ssh.md) | Working on another computer over SSH: what to type, what you are asked, who asks the model, what goes over the line and what never does, ports, when something stops |
| [worktrees.md](worktrees.md) | Sub-agents that change files at the same time, each in a git worktree of its own: asking for it, how the changes come back, what is kept |
| [best.md](best.md) | `/best N TASK`: a task tried two to four times, each in a git worktree; you pick one or none |
| [upgrades.md](upgrades.md) | `/upgrade`: which dependencies are out of date or have an advisory, where the code uses them, and upgrading them one at a time with the check after each |
| [test-strength.md](test-strength.md) | `/test-strength`: whether the tests would notice if the change were wrong |
| [chat-commands.md](chat-commands.md) | `/compact WORDS`, `/review` and the review after a turn, `/resolve` for merge conflicts, exporting a session as Markdown or HTML, `/share`, and rules by path |
| [catalogue.md](catalogue.md) | Plugins and skills from a git repository or a folder: adding one, reading what an entry holds, installing and updating it |
| [notices.md](notices.md) | Being told when a run waits for you, ends or fails: a push to your own server, a notice from the terminal's chat |
| [phone.md](phone.md) | The Android app: the way through your computer and the way through Arena, pairing, what a phone may do and never may, Arena's sign-in, what the app asks Android for, what is kept on the phone, a lost phone |
| [sessions.md](sessions.md) | All sessions in one list: `code-arena sessions`, All Folders in the window, and how a session is known to work, wait or be interrupted; `code-arena trace`, a page of where a session's time went |
| [stats.md](stats.md) | The speed, time and token numbers, the live line, the Metrics view and the exports |
| [telemetry.md](telemetry.md) | `telemetry.otlp`: numbers about your turns sent to a collector of your own, off until you name one |
| [costs.md](costs.md) | Your models' prices, what an answer cost, and a limit in money for a run (`--max-cost`) or a goal (`--cost`) |
| [trust.md](trust.md) | What stays on this machine |
| [install.md](install.md) | Every way to install that works today (script, apt, dnf, .deb, .rpm, cargo, archive), and what is not published yet |
| [pull-requests.md](pull-requests.md) | `/pr`: opening a pull or merge request through your own `gh` or `glab`, what you are asked, which program, hosts of your own |
| [review-requests.md](review-requests.md) | `code-arena review --pr N`: a pull or merge request reviewed, printed or put up as one review, its exit codes and JSON; `code-arena review --security`: the changes here reviewed for security faults |
| [ci.md](ci.md) | A review of each request, or a prompt, in a GitHub workflow or a GitLab pipeline |
| [docs-and-changelog.md](docs-and-changelog.md) | `/docs check` and `code-arena docs --changed`: docs that mention what a change took away; the changelog entry `/commit` and `/pr` offer, and `code-arena changelog` |
| [profile.md](profile.md) | `code-arena profile`: where a command's time goes, by this project's functions, and which of two commands is faster |
| [questions.md](questions.md) | The agent's questions with options: how to answer or skip, when none is asked, the setting |
| [arena-chats.md](arena-chats.md) | Chats kept with Arena: what is said when the web's side cannot be read whole, and how the model's view is kept valid |
| [pet.md](pet.md) | The PET: its card, the tray, staying when the IDE closes, start at login, and what each system lets it do |
| [pets.md](pets.md) | The PET's characters: choosing, colouring and bringing one in, and how to draw one of your own |
| [quick-chat.md](quick-chat.md) | The PET's quick chat: what it answers with no model, making a question a task, files, what waits for you, reminders, what is sent |
| [panels.md](panels.md) | Settings, Skills, Memory, Hooks, Plugins, Providers, MCP servers and Permissions in one view, in the browser and in VS Code |
| [scenes.md](scenes.md) | The small scenes of the season in an empty editor and an empty chat: whose days, how to play, how to have none, and what the dates are from |
| [mcp-sign-in.md](mcp-sign-in.md) | Signing in to your own MCP servers: the commands, the settings, where it is kept, what is checked |
| [trackers.md](trackers.md) | Jira and Linear through their makers' own MCP servers: `code-arena mcp add` |
| [mcp-serve.md](mcp-serve.md) | `code-arena mcp serve`: another agent gives Code Arena tasks in a folder you name; what it can and cannot do |
| [import-legacy.md](import-legacy.md) | Bringing the chats of the older .NET Code Arena over: the command, the offer, what comes across |

## Building on Code Arena

| Page | What it is |
|---|---|
| [stream-json.md](stream-json.md) | `-p --output stream-json`: every line a run writes for another program to read, and what may change in it |
| [sdk/](../sdk/README.md) | Two small clients that read those lines, for TypeScript and Python, to copy into your project |
| [editor-protocol.md](editor-protocol.md) | `code-arena ide --stdio`: the JSON protocol an editor extension speaks |
| [phone-protocol.md](phone-protocol.md) | How the Android app and a computer speak |
| [vscode-publishing.md](vscode-publishing.md) | The VS Code extension: what is built, what a publisher does, what to test first |

## Releasing and maintaining

| Page | What it is |
|---|---|
| [releasing.md](releasing.md) | The versions to bump, what a release holds and how it is signed and published, the key of the Android app |
| [packaging-owner-steps.md](packaging-owner-steps.md) | What only the owner can do for each package manager: accounts, the tap, keys, hosting, with the commands |
| [downloads.md](downloads.md) | Downloads a milestone needs, with sizes, listed so that each can be asked for first |

## Measurements

[measurements/](measurements/) holds the size and speed figures of each release from 0.1 to 0.5: the machine, the
command and the numbers. Later releases have no page there yet.

## Project history

These are working notes of the project, kept for those who read the history. They are not a reference and may be out
of date.

| Page | What it is |
|---|---|
| [plan.md](plan.md) | The plan the Rust version was started from, with its parity checklist |
| [PROGRESS.md](PROGRESS.md) | A log of what was done in each slice and what was not run |

## Elsewhere in the repository

[SECURITY.md](../SECURITY.md) (reporting a vulnerability), [CONTRIBUTING.md](../CONTRIBUTING.md),
[CODE_OF_CONDUCT.md](../CODE_OF_CONDUCT.md) and the [CHANGELOG](../CHANGELOG.md).
