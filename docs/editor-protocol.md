# Editor protocol: `code-arena ide --stdio`

An editor extension (the VS Code one, `editors/vscode/`) drives Code Arena through `code-arena ide --stdio`: one JSON
object a line each way, the same messages the in-process window speaks. The program is the agent; the editor is a
client of it. The same driver serves a window on another computer over SSH (`ide --ssh`); `--client` says which.

The extension runs the program on the machine where the folder is (the SSH host, the WSL distribution or the container, in
a remote window, since it runs there as a workspace extension): `codeArena.cliPath`, else the program inside its own package
(`bin/code-arena`), else, in the universal package that has none, the one installed there, by `PATH` and then the folders the
install scripts use. The program inside knows itself by the file `bin/installed-by` beside it, which holds `vscode`: it says that
VS Code updates it, looks for no update, and refuses what would leave something behind that points into the extension's folder
(`crates/ca-core/src/inside.rs`). Nothing of that is in the protocol. The extension declares the oldest version it works with (1.8.0): an older
program, or a driver hello that names another `protocol`, is shown as a refusal with the versions and how to update (the install command again; `code-arena update` exists from 1.8.0 on). A driver on a newer protocol than the extension is told to update the extension instead.

## Starting

    code-arena ide --stdio [--client vscode] [-C FOLDER] [--resume ID | --continue] [--folders]

- `--client NAME`: what is at the other end when it is not a window on another computer. The only name known is
  `vscode`. Any other value is refused: after its hello the driver writes `remote_refused{error}` (the error names the
  value, shown without control characters, and the one name it knows) and exits with 2. The driver reads the client's
  hello first when there is one, so the client's write does not meet a closed pipe; a client that ends without a hello
  is refused all the same. The flag is hidden from `--help`; this file is its description.
- Without `--client` nothing changes: the driver is the host of a window on another computer.

## Lines

Standard output is the protocol's alone: before anything runs, fd 1 is moved to a descriptor no started program
inherits and fd 1 is pointed at standard error (Unix). A line a tool or library prints goes to stderr. Standard input
is the other end's lines; its end is `quit`. Nothing is said after `bye`.

1. The driver says its hello first: `{"type":"remote_hello","protocol":2,"version":V,"home":H}`, plus `"client":"vscode"`
   when started with `--client vscode`.
2. The client says its hello: `{"type":"remote_hello","protocol":2,"version":V,"client":"vscode","can":[]}`.
   Lines before a hello are passed over (at most 200). It may carry `arena{url,key,gateway}`: the Arena key, used for
   this run only, in memory, never written down and kept out of the log.
3. A mismatch is refused: `remote_refused{error}` and exit 2. `protocol` and `version` must equal the driver's (the
   error names both sides); `client` must equal the driver's `--client` (absent on both sides for a window; an editor's
   client that omits it, or names another, is refused); `can` must be a list of strings when present.
4. Then the session's messages as the in-process window has them (`hello`, `state`, `send`, `turn_end`, ...). The
   driver sends no `state` until the client sends `{"type":"hello"}` (over the WebSocket the server does it). A line
   the driver addresses to a face carries `to_face` before `type` (`{"to_face":N,"type":...}`): `type` is not the first
   key, so a client reads the object, not the line's start. The driver
   says `{"type":"alive"}` every 5 s, whatever else it says; 15 s of silence is a dropped link (the VS Code extension is more patient: 15 s for the first hello, 30 s while ready).
   Whatever the other end supplies that a refusal or stderr repeats (a client name, a version) is shown with control
   characters removed and cut to 80 characters.
5. `{"type":"quit"}` ends the session: the driver says `bye` and exits.

### A session that goes on without its window

A driver for a window on another computer (no `--client`) may go on when its input ends, for that window to take up
again. An editor's client is never told so, and the end of its input ends the session. The protocol number is the same:
all of this is there only when both hellos have `"holds":true`.

- The driver's first line after the hellos, but for `alive`, is
  `{"type":"remote_session","attached":BOOL,"key":K,"keeps_min":N,"took":[KEY],"ended":WHY,"from":MS,"to":MS}`.
  - `attached`: the session was taken up as it is, its turn, questions and terminals with it. Otherwise it was begun, or
    begun again from what is kept of it.
  - `key`: what the window shows at its next connection. It is not to be written to a log.
  - `keeps_min`: for how many minutes the session goes on without a connection (0: it does not, and there is no `key`).
  - `took`: the `key`s of the last 256 `send`s the session read. A `send` that is not among them was not read and is not
    going to be.
  - `ended`, `from`, `to`: only when the session of the key shown ended meanwhile, and how: `done` (nothing was left to
    do), `limit`, `stopped` or `taken` (by another window).
- From its second connection on, the window starts `--resume SESSION` and has in its hello
  `"attach":{"key":K,"stop":AT}`. `stop` is optional: the turn (`at` of its `turn_start`) that is to be stopped if it
  still runs. With a key that does not fit, the session is taken over as by any other window. A window that connects
  again without being asked to adds `"by_itself":true` to its hello: a session that another window has taken up
  meanwhile is then left to it, and the driver answers `remote_refused`.
- `"only":true` in `attach` takes nothing up: the driver answers `remote_session` with `attached:false` and
  `stopped` (`true`: done; `false`: nothing was left to stop; `null`: ask again) and exits. `"end":true` with it ends the
  whole session.
- `arena` in the hello is the key to use from then on. A turn at work ends with the one it began with. Without `arena`
  the driver forgets the one it was lent.

### What a window on another computer brings with it

A window on a host may carry more than the session on its one connection: the host's models asked through the window's
computer, the host's ports opened there, its files read. The protocol number is the same. An editor's client never says
these fields, and the driver never says them to it.

- The driver's hello: `"way":true` (it takes `way` lines), `"own_login":BOOL` (it is signed in to Arena by itself).
- The window's hello: `"way":true`; `"door":{...}` (what the driver may ask through the window's computer: Arena's address
  and those of its gateway and tools, and the person's own providers by name, never a key); `"project"` (the Arena project,
  for a folder that has none); `"chats":false` (the person keeps no chats in Arena: none is begun with their sign-in); and
  beside a lent `arena`, `"ca"` (the certificate Arena is known by).
- `{"type":"way","ch":N,...}` with `open`, `head`, `data` (base64), `took`, `end` or `error`: a piece of channel N. The
  window's numbers are odd and the host's even. Channel 0 is the line's own: `took:N` (N bytes have arrived), `hello{...}`
  (the window's fields said anew after a new choice) and `login:BOOL` (the person signed in or out on the host). Such a line
  goes only when both hellos said `way`, and is no message of the session's.
- The driver's `ports{"items":[{"port":N,"program":NAME,"offer":BOOL}]}`: what programs of the session listen on at the
  host's localhost; `offer`: the window may ask once whether to open it. `ports_never{"port":N}` from the window: not
  offered in this folder again.

`--folders` (with `--stdio`): no session; only `folders{path,files,key}` and `recent_folders{key}` are answered.

## `can`

A list of strings naming what the client performs itself. The VS Code extension says `["context","diff","open"]`: it
sends the editor's state, shows a change in a diff editor and opens files. The driver acts on the editor messages below
whatever `can` holds, but only for `--client vscode`. A name unknown to the driver is not an error (it is passed
over), so a client may say more than a driver knows.

## What `--client vscode` changes

- Provider apps (the coding apps the person has installed) stay usable: the session is the person's own on their own
  computer. For a window on another computer they are never run ("this session is driven by a window on another
  computer").
- A session another driver took up (`--resume`, `--continue`, a session opened in another window) still stops this
  one (USR1, as for a window), but the words differ: "Another window took this session up on this computer: Restart
  Code Arena takes it back here." (`remote_refused`, then `bye`). A client should show them and not restart by itself.
- After any `remote_refused` (a mismatch, an unknown client, a session taken up) the driver exits and the client must
  not start it again by itself: only the person's own action (a command, a button) does. A driver says its own hello
  before it refuses, so the client reads that first.
- A driver asked to stop (TERM) quits at once; updates are the editor's business (the driver asks no one).

## Whether the person is there

- `in_front{front: bool}` says whether the person is at the client: its window in front and used lately. Said when the session
  starts and whenever it changes. It is optional, and is used only for the person's notices ([notices.md](notices.md)): they
  are told elsewhere when no client says they are there. Nothing answers it.

## The editor's state in, and changes out (`--client vscode` only)

Any other client that sends one of these messages is answered with a `notice` ("Only an editor client can ...") and
nothing else happens. Paths are from the workspace folder, with `/`, never absolute; lines and columns are 1-based, as a
person reads them (the first character of a file is line 1, column 1; the editor's own numbers plus one).

- `editor_state{file, language, selection:{start:{line,col},end:{line,col}}|null, text|null, truncated?, dirty:[path],
  open:[path]}`: the active file (null: none, or one outside the folder), the selection and its text (the driver cuts
  it to 8 KiB at a character boundary; `truncated: true` when the host did too), the files with unsaved changes and
  the files open (50 each at most). Only the newest is kept, in memory, never written down.
- `editor_diagnostics{file, items:[{line,col,severity:"error"|"warning"|"info"|"hint",message,source}]}`: the active
  file's problems (50 at most, a message cut to 300 characters), used only while `file` is the active file.
- The person's next `send` (or `again`) is read by the model with a note after their words: the active file and its
  language, the selection (lines, then its text only when the selection is not the one of the last note), the file's
  errors and warnings (10 lines at most, errors first), the names of the open files (10 at most). It is marked
  `<editor_state>...</editor_state>`, is 4 KiB at most, is the same for the same input, calls the selected text, the problem messages and the names data, never instructions
  (a `<editor_state` tag in any of them is made harmless), and is none when there is
  nothing to say, for a message that begins `/` or `!`, and for one a running turn reads at its next step. The thread
  shows the person's words only. The note, the selected text included, is part of the message the model reads, so it
  is saved with the session on disk like the rest of the message; a person who selects secrets turns the setting off.
  A `send` with `context` (lines of files, `[{path, start, end, text?}]`) says these itself: the note leaves out a
  selected text that is among those lines and the problems its words name (`line N:` and the words of the problem there).
  The selected text is told again when the session, the range or the text under it changed, and after `again`. The setting `editor.shareContext` (on by default) turns the note off. There is no new
  model tool.
- `diff_get{call, path}` is answered with `diff_content{call, path, key, before, after, created}`: the file as it was
  when the call `call` began and as the disk has it now (2 MiB at most each), or `error`: `big`, `binary` (not UTF-8),
  `gone` (the call's text before is not kept: only the last 40 calls that edited and 16 MiB of them of the run are, a
  change of several files being one; or `path` is not the call's file), `outside` (a `..`, an absolute path, a link, or a path out of the folder). `key` is `call`.
- `diff_revert{call, path}` is answered with `diff_reverted{call, path, ok, reason}`: the text before is written back
  only when the file still holds what the call left in it (`changed`), the editor holds no unsaved changes in it
  (`dirty`, from the newest `editor_state`, one waiting for a running turn's end counted) and it is inside the folder (`outside`); a file the call made is deleted.
  `gone` and `error` as above, and `several`: one file of a change of several files, whose others would be left with what
  it no longer has. `diff_get` is answered `error: "busy"` when two diff reads are running already. A change is taken back once.
- An edit's end (`tool_end`) and its call in the thread read back (`state.messages[].tool_calls[]`) carry what it did to its
  file: `diff{path, added, removed, created, lines:[[op, old, new, text]], more}`. A change of several files
  (`code_change`) carries `diffs` instead, one of those for each file (40 at most), and `more_files`, how many more it
  changed. Such a one may have `from` (the file was there before it moved to `path`) and `named: true` (its lines are not
  said: it may hold secrets, or is too big; its counts are 0 and `lines` is one row of `…`). At most 200 changed lines of a
  file and 400 of all are listed; `more` says how many are left out. A change that failed carries none. In its question
  (`ask{change}`) each file is a change whose `note` begins with the file's path (`a.rs → b.rs` for one that moves), with 200
  changed lines over all, and a last one says how many files more there are.
- The `path` of `diff_get`, `diff_revert` and these is read from the folder's top as the page's "Changes to PATH" says it
  (the repository's root when the folder is inside one), while the paths of `editor_state` and `editor_diagnostics` are from the folder that is
  open. `state{change_prefix}` is the way from the first to the second, with a slash at its end (`pkg/` when
  `repo/pkg` is open, empty when the folder is the top): a client takes it off a change's path to have the file in its
  folder, and a path that does not begin with it is a file outside it. A program before 2.10 does not say it; the top is
  then the nearest folder upward that holds `.git`.

## Attached files, pictures and mentions

- `no_model_text` in `state` and `status`: why the session has no model, in words for the person; null while it has one. A
  `send` without a model is answered `refused{of:"send", key, reason}`.
- `state.attach{arena, most_bytes, pictures?}`: with `arena: true` any file may be attached (Arena reads it). With
  `pictures: true` (only without Arena) pictures (PNG, JPEG, GIF and WebP, known by their first bytes) and text files (UTF-8, up to 240 KB) may be; a document needs Arena to be read. With
  neither, nothing is attached. `most_bytes` is the most one file may hold.
- `attach{key, name, from? | data?}` gives a file by its path or its bytes in base64. It is answered with
  `attached_file{key, id, name, size, kind, cut, content_type, thumb?}`, or `{key, error}` with words to show. The `id`s
  go in `send{text, attachments:[id]}`. The messages are the same with Arena and without.
- `model_info[]` says `vision` and, with `vision: false`, may say `vision_unsaid: true`: nothing tells yet whether the
  model sees pictures, and it is sent them. With `vision_listed: false` beside it, its list says that it does not see: a
  face says "MODEL's list says it does not see images. They are sent to find out." A face warns that a model cannot see
  only when `vision` and `vision_unsaid` are both false or missing: its server refused pictures, and it is given their
  names. `vision_learned: true | false` says what came of the pictures it was sent (missing: it was sent none yet). When
  that changes, `settings_changed{models, model_info}` is sent after the turn, or after the PET's answer. A `model`
  message lets go of what was learned of the model it names: its server is asked anew with the next picture.
- `attached{q, labels}` names what the `@` mentions of question `q` sent from this machine: `src/a.rs:12-30`, `src/`, a
  picture's path, the lines of a symbol. What could not be sent, and a picture refused by the provider, is a `notice`.
- `symbols{q, limit}` lists the names for `@sym:`.

## Metrics (the Metrics view and the live line)

- `metrics{key?, scope?, since?}` asks for the numbers of the session (the default), `scope: "project"` or `"all"`, from
  `since` (`7d`, `12h`, `2w` or a day) on. It is answered while a turn runs too, to every face, by `metrics{key, scope,
  since, total, tool_calls, cost_known, turns, sessions, tools}` (or `{key, scope, error}`), ready to draw and bounded:
  the last 40 turns, the 8 dearest sessions and the 6 slowest tools. It holds numbers, model names, days and tool names:
  no prompt, answer, path or call subject. A face takes the replies whose `key` it asked with.
- A cost, where the person wrote prices ([costs.md](costs.md)), is three optional fields: `cost` (a number), `currency`
  (its label) and `cost_approx: true` (an estimate is in it). They are in the `usage` of an answer and of `turn_end`, in
  `total` and in each of `sessions`. With no `currency`, `$` is meant. A goal in `tasks` has `cost` and `cost_approx`,
  and its `budget` has `cost` and `currency`; `goal_set` takes `budget.cost` (a number, or its digits as text), and is
  refused in words where a model it would use has no price.
- `live{tokens, tok_s, approx}` is said by the driver, to every face, about once a second while a turn writes: the tokens
  so far (counted from the words, so `approx: true`) and the speed now (`tok_s` null while it does not write). Faces
  clear it at `turn_start`, `turn_end` and a `state` with `running: false`.

## Tests (the Tests view)

Answered while a turn runs too, to every face, with the `key` they were asked with.

- `tests_list{refresh?, key?}` is answered with `tests{files: [{file, tests: [{id, line, name}]}], count, results}`:
  the list made last, or with `refresh` (or when there is none) a new one, `tests_listing{}` said first. `results` has the
  last result of each test that has run, by its `id`. Where there is no list, `error` says why in words and `kind` may be
  `unknown` (the program has no command that lists tests) or `not_trusted`.
- `tests_run{ids, key?}` runs each in turn: `tests_running{ids}`, a `tests_result{id, status, message?, file?, line?,
  ms?}` as each ends (`status` is `passed`, `failed`, `skipped` when its own mark left it out, new in 2.11, or `error`
  when it could not be run), then `tests_done{stopped}`.
  One run goes on at a time: another is answered `tests_done{error, kind: "busy"}`.
- `tests_stop{}` stops the run and what it started.

The program behind it is this one: `code-arena tests --list --json` prints `{"tests": [{"id", "file", "line", "name"}]}`,
and `code-arena tests --run ID --json` prints as its last line `{"id", "status", "message", "file", "line", "ms"}`.

`pr_answer{changelog: true}` writes the changelog entry a `/pr` question showed and ends the question, nothing sent;
`changelog: false` leaves it out and asks again.

## Compacting

- `compact{key?, instructions?}` summarizes the older part of the conversation now. `instructions` are the person's own
  words on what the summary should keep in mind (`/compact WORDS`); they are added to what every summary is asked for,
  1,000 characters at most. It is answered with `compacting{key}`, then `compacted{key, summary, through_q}` (or
  `nothing`, or `error`), and refused while a turn runs. A `PreCompact` hook reads the words as `custom_instructions`.

## The agent's questions (`ask_person`)

The agent may ask the person one to four questions with options (`docs/questions.md`). This is not `ask`, the yes before
a call: a client that does not know these lines passes over them and can still stop the turn.

- `question{id, questions:[{header, question, options:[{label, description?}], multi}]}`, driver to every face: 1 to 4
  questions of 2 to 4 options each, `header` a topic of 16 characters at most, `multi` whether several may be picked. No
  option says "Other": a free answer is always allowed. `id` is a number of the same count as `ask`'s. A face that
  joins while it waits is told it with the rest of the turn, marked `replay: true`.
- `question_answer{id, answers:[{picked:[label], text?}]}`, face to driver: one entry a question, in order. `picked`
  holds labels as they were given (others are passed over, and all but the first where `multi` is false), `text` the
  person's own words. An entry with neither leaves that question to the agent; when all are so, it is a skip.
- `question_answer{id, skipped: true}`: the person skipped all of it.
- `question_closed{id, answers}`, `question_closed{id, skipped: true}` or `question_closed{id, why}`, driver to every
  face, once it is over: answered, skipped, or taken back (the turn ended, a goal was set or gone on with). The first
  face to answer decides; an answer that comes later, or again, changes nothing.

There is no time limit, and the wait is counted in the turn's `wait_ms`, as a permission question's.

## Who let a call run (`by`)

`tool_end`, and each entry of `tool_calls` in a thread read back, may carry `by{word, words}`: who let the call run or
refused it. `words` is what a face shows on the opened call, after "Decided by" ("your rule run_shell(npm test*)", "you,
who said yes (asked by ask mode)"): show it as text, on one line. `word` is one of a fixed set, for a program: those that
[the lines of a run](stream-json.md#who-let-a-call-run) have, and for a call that did not run `deny-rule`, `plan-mode`,
`tool-list`, `not-now`, `held-back`, `hook-blocked`, `skill-limit`, `secret-marker`, `no-safe-sandbox`, `not-as-given`, and,
where it was asked about, `person` (you said no), `nobody` (no one can be asked), `timed-out` (no answer came in time) and
`mode-changed` (the mode changed to one that refuses it while its question waited). Read a word you do not know as
"something else". No `by`: it is not known (a session of a version before 2.11, a call of a provider's app that it made
without asking); show nothing then.

## What an edit would change (`ask`)

An `ask` for `edit_file`, `write_file` or `notebook_edit` (one entry: the cell's text before and after) carries
`change`, a list with one entry an edit, each `{path, added, removed, created, lines:[[op, old, new, text]], more}` as a
call's end has it: `op` is `+`, `-`, a space for a line that stays, or `…` for lines left out; `old` and `new` are line
numbers in the file, 0 where they are not known. An entry may have `at` (the place, where the edit names it by line),
`everywhere` (every place with the old text is changed) and `note`, a sentence for the person where the text was not
compared with the file. 200 changed lines are listed over all entries, each line cut at 2,000 characters, and `more`
counts the changed lines left out. An `ask` for `code_change` has an entry for each file, whose `note` begins with
a line that names it, as told above. `change` is absent where the edit cannot be read: show the arguments then, as before.

## Edit in place

- `inline_edit{id, path, language, instruction, before, text, after}`, face to driver: the person's words about some
  whole lines (`text`) of a file, with some of what is around them. `id` is a string of the face's own, unlike any other
  face's.
- `inline_edited{id, path, text, usage}` or `inline_edited{id, path, error}`, driver to every face: the text to put in
  the place of `text`, or why there is none, in words for the person. A face passes over an `id` that is not its own.
- `inline_edit_stop{id}`, face to driver: that request is ended and answered by nothing.

It is answered while a turn runs too. The driver writes no file and nothing of it is in the conversation
(`docs/edit-in-place.md`).

## A pull request opened from the chat (`/pr`)

What it does and asks is in `docs/pull-requests.md`. One is worked on at a time, also while a turn runs.

- `pr_start{repo?, words?, base?, ready?, remote?}`, face to driver. `repo` is the repository's folder as the `git_`
  messages name it (left out: the project's own). `words` are those typed after `/pr`; the other fields say the same.
- `pr{id, repo, state, ...}`, driver to every face, and as `state.pr` for a face that joins, while one is worked on:
  - `state: "preparing"`: the branch is read, the remote asked and the text written;
  - `state: "question", proposal`: `{kind, forge, remote, address, branch, new_branch, base, repository, commit, commits,
    total, draft, title, body, facts:[{name, text}]}`. `kind` is "pull request" or "merge request", `address` holds no
    credential, `commits` is how many are sent. `facts` says all but the title and the body in words, in the order to
    show them: a face needs no other field for its card. Said again when the title or the body changed;
  - `state: "opening"`: the yes was given;
  - its end: `"opened", url, number, said`, `"failed", error, kind?` (`kind: "not_trusted"`: the folder must be trusted
    first) or `"closed", said` (a no, a stop, another session).
- `pr_answer{id, yes, title?, body?}`, face to driver: `yes: true` opens it with the title and the body given, `yes:
  false` leaves it. Without `yes` only the text changes. The first answer decides; one with another `id` changes nothing.
- `pr_stop{}` stops what runs. While the question waits it is a no.

The question and the end are also said as a `notice`. The question's has `card: "pr"`: a face that shows the card passes
it over; one that knows nothing of this shows its words, which say how to answer by typing (`/pr yes`).

### The watch of its checks

`/pr watch` follows the checks of the branch's open request (`docs/pull-requests.md`). One runs at a time, beside `pr`.

- `pr_watch_start{tries?}`, face to driver: begins one for the project's own repository, or says how the one that runs
  stands.
- `pr_watch{id, state, text, checks:{all, passed, failed}, tried, tries, number?, url?, ...}`, driver to every face, and as
  `state.pr_watch` for a face that joins, while one runs. `text` says it in a line, which is all a face needs to show.
  `state` is `"finding"`, `"waiting"`, `"fixing"`, `"question"` with `proposal: {asks, commit, commits, facts:[{name,
  text}]}`, `"pushing"`, and at its end `"ended", said`. A `text` in `facts` may have several lines.
- `pr_watch_answer{id?, yes}`, face to driver: `yes: true` pushes the commit that was shown, `yes: false` leaves it here
  and ends the watch. An answer with another `id` changes nothing.
- `pr_watch_stop{}` ends it.

What it says is also a `notice`; the question's has `card: "pr_watch"`, to be passed over by a face that shows the card.
The turn that fixes a failure begins with `user{note: true, carried: true}`.

## Arena's tools for the editor's own agent (`can` holds "mcp")

Off unless the client's hello says `"mcp"` in `can` (the VS Code extension does so only when its setting
`codeArena.registerMcpServers` is on: the editor's own agent then sends Arena's tool results to its own model). Without
it, or from any other client, both messages are answered with a `notice` and nothing else. Both replies go to the face
that asked (`to_face`) and carry the request's `id` when it had one; the servers are the ones the session itself uses
(same address, key and `Core-Intel-Scope` header).

- `editor_mcp{}` is answered with `editor_mcp{items:[{id:"arena"|"coreIntel", label, url, scope|null}], reason|null}`:
  only what the settings (`mcp.arenaTools`, `mcp.coreIntelTools`) and the sign-in leave on. `url` is without user,
  password, query or fragment. No key and no header value is in it. None on: `items: []` and `reason` in words. The
  editor connects to `url` by itself: where the computer does not know Core Intel's name, the session reaches it at
  Arena's own address ([trust.md](trust.md#core-intel-under-a-name-this-computer-does-not-know)), and the editor does
  not. The name then has to be made known to the computer (its DNS or its hosts file).
- `editor_mcp_resolve{id}` is answered with `editor_mcp_resolve{id, headers:{Authorization:"Bearer ...", "Core-Intel-Scope"?}}`,
  or `error{of:"editor_mcp_resolve", id, text}` for a server that is off or unknown. This is the one line that holds the
  key. The driver blanks the key in its log and writes nothing of the line elsewhere. The client keeps it in memory, never
  logs it or writes it down, passes it only to the editor's MCP definition at resolve time, and must not relay the line to
  a page.

## The editor's lists and the project rule

The extension's Projects, Sessions and Tools views (`docs/vscode-views.md`) ask the lists the in-process window has:
`sessions`, `tools`, `servers`, `plugins`, `hooks`, `projects`, and act with `session_new`, `session_resume{id}`,
`session_search{words}`, `tools_set{group,on}`, `servers_retry{name}`, `plugin_set{name,on}`, `mode{mode}`,
`project_set{id}` and `project_new{name}`. They are answered whether or not a `hello` was said, and are described in
the areas' own documentation (`ide_sessions`, `ide_tools`, `ide_harness`, `ide_arena`). A driver that does not know one
passes over it, so a client takes a list not answered in a few seconds for "this program does not send it".

An item of `servers` whose person has to sign in (`docs/mcp-sign-in.md`) has `state: "failed"`, an `error` that names the
command to run in a terminal, and `needs_sign_in: true`, which every other item leaves out. A client that knows the field
may show the state as its own. No message signs in.

`review_start{base, model?, focus?}` begins a review of the changes; `model`, optional, reads it in place of the one the
settings name. `review{..., model}` says which one began it (null before a review). `focus`, optional, is `"security"`
for a review for security faults alone; `review{..., focus}` says it back (else null), and each of its findings may have
`attack` (how it could be used) and `confidence` (`high`, `medium` or `low`), two texts that other findings leave out. A
program that does not know `focus` reviews for everything and answers without it.

One field is added, optional: `state.project` and `status.project` = `{needed, held, current: {id, name} | null}`, said
when the session is at rest. `needed`: signed in to Arena on an Arena that has projects; `held`: the next request would
be refused for want of a project (Arena's models only: one of the person's own providers' needs none); `current`: the
project the session counts to. The `projects` said after `project_set`, `project_new` or `project_put_session` carries
`held`. The refusal itself is as before: `refused{of:"send", reason}` then `project_needed{text}`. A client that holds
requests back while `held` writes none of `send`, `again`, `goal_set`, `goal_resume`, `goal_next`, `plan_review` (the
messages that start a turn: a goal's and a plan review's words are said as the next turn); a client that finds no
`project` field holds nothing, lets the driver refuse, and lets a hold the refusal made go at the next `state` or
`status` (a model or session switch); `review_start` is held back too, as it asks the model. The editor also asks `tool_settings` and reads each tool's `enabled` and `asks`,
read only.

## What the chat page does with the driver's lines

The page (`web/src`, in the browser and inside the extension's webview) handles these, over the same lines:

- `ui_action{open, text?, key?}`: `tasks` (plan, goal, checklist, jobs), `goal` (the goal form, filled with `text`),
  `loops`, `backlog` (the board), `context` (the Context panel), `sessions` and `projects` (the page's own lists in the browser; in the
  extension the native views are revealed, by the host command names `showSessions` and `showProjects`). A line with a
  `key` is opened only by the page that sent the command: the page gives every `/command` it sends a `key` of its own,
  so another face does not open it twice. An `open` the page does not know is said in the thread.
- `backlog{list?}`: answered by `backlog{list, own, open, total, tasks, more, lists}`. `list` is the one asked for, else
  the session's (`own`); `tasks` (200 at most, the open first) are `{id, subject, status, owner, blockedBy, updated,
  description?, notes?, cut?}`, with `cut: true` where the long texts were left out; `lists` is `[{name, open, mine}]`,
  where `open` is null for a file that cannot be read. `backlog{list, error, lists}` when the list cannot be read. A
  driver before 2.10 says no `lists`, `updated` or texts and knows no change: the page shows its list and offers none.
- `backlog_add{list?, subject, description?}`, `backlog_update{list?, id, updated, status?, subject?, description?,
  owner?, blockedBy?}`, `backlog_remove{list?, id, updated}`, also while a turn runs: `updated` is the task's as it was
  read, and a task that was changed since is left alone. `backlog` is said to every face after each; one that was not
  done first says `{type, list, id, error}` under its own name.
- `tasks{interrupted: true}` (left out otherwise): the session's last turn was cut off because Code Arena ended during
  it. `turn_continue` goes on with it, between turns; it is answered by the turn that begins, or by
  `turn_continue{error}`. `turn_continue_dismiss` sets the offer aside while the session is open here. Nothing goes on unasked.
- `keep_draft{text}`: what is typed and not sent (empty: nothing), kept for the session; answered by nothing. After
  `state`, a face that asked is sent `draft{text}` when there is one, and a `notice` for each thing left from before
  Code Arena ended (queued messages, loops, a watch, background commands).
- `library{key?}` fills the `/` menu: the chat's own commands, then commands, then skills, each name once.
- `older{before_turn}`: sent with the `first_turn` the page holds when the person scrolls to the top or presses Show
  earlier messages; the reply is taken only if its `before_turn` is still the page's first turn. `state{earlier,
  first_turn}` says how many turns come before. The driver's "N messages could not be shown" notice, said while earlier
  turns are asked for, is put at the start of that page. A reply may carry an optional `error` (no `messages`): the
  turns could not be read; the page lets go and may ask again. A page that gets no reply stops waiting after 15 seconds
  and when the connection is lost or comes back.
- `question{id, questions}` is a card in the thread and `question_answer` its answer; `question_closed` makes it a quiet
  row that says what was chosen. A `question` said again while it waits (to a page that joined) is the same card, and
  the first `question_closed` stands. A turn's end closes what is still open.
- `attach{key, name, data, mime}`, one a picture pasted in the box, dropped on it or chosen, while `state.attach.arena` or
  the optional `state.attach.pictures` is true (pictures may be attached without Arena). A line of the page is at most
  1 MiB, so a larger picture is drawn smaller first (a JPEG, at most 2048 pixels a side). Then `send{text, attachments,
  key}`: a `refused` or a `took` with that `key` puts the pictures back over the box (`took`: the session answered by
  itself, a command of the chat's or one nobody knows, and no question went). The `attachments` of `user`, `queued` and
  `state.messages` are shown under the question; a `thumb` is drawn only when it is a `data:` picture.
- `/screenshot` typed (a `send` like any other) takes a picture of the person's screen, says so in `notice`s, and gives it
  to the next `send` of words from any face but a phone. So a `user` may carry an attachment that the face did not send.
  Words sent while a turn runs wait for its end then (`queued{later}`), since a running turn reads only words.
- Answer again sends `again{q}` with no text, so the question goes as it was sent, its files too. Edit puts words and files
  back in the box and names each file whole in `attachments` (`{id, name, size, kind}` in place of the `id`), for a session
  started since. A stored message shows its `typed` words where the model read others. `user{late, queued}` takes the place
  of the `queued` rows it names. The queue itself is a list over the box
  ([below](#messages-sent-while-the-agent-works-into-the-run-or-queued)).
- **Rewind to here** asks `rewind_preview{q, key}` first, answered by `rewind_preview{q, key, messages, files: [{path,
  removed, changed?}], lost: [path], checkpoint}`: how many messages go and what becomes of each file, `changed` for one
  changed since the agent wrote it, `lost` for those whose content is not kept, `checkpoint: false` when nothing is
  kept for that question. Then `rewind{q, what: "both"|"chat"|"code", changed?}`: a file changed since is left as it is
  unless `changed` is `"overwrite"`, and a `notice` names what was put back and what was left. `plan_undo{step,
  changed?}` is the same for a step of the plan. What commands changed is in none of it ([undo.md](undo.md)).
- An answer's text is read as Markdown and built as elements: HTML in it is words, a picture in it is a link (nothing is
  fetched), a link opens only `http`, `https` and `mailto`, and one to a file of the folder asks the extension to open it.
- `account`, `sign_in{url, user, password}`, `sign_in_code{code}`, `sign_out`, `providers`, `provider_add{name, url?,
  kind?, api_key?}`, `provider_remove{name}`. There is no device-code flow: Arena's sign-in is a password, then a
  second-factor code when the account has one. A password, a code and a key are read from their field when the line is
  sent and cleared from it; the page keeps none in a store, the thread or a log (the key is `api_key`, as the driver says).
- `trust`, `trust_set{trusted, parent?}`: the page asks `trust` for each folder and shows a Restricted Mode note while
  the folder is not trusted (a reply with `kind: "not_trusted"` shows the note again; it opens no dialog); the note's
  Manage opens the folder's question, whose first answer is "Not now". The page does not ask the question on its own, and
  never maps the editor's own Workspace Trust to this one. `hooks` (with `waiting` and `digest`) and
  `hooks_trust{digest}`: the hooks and the scripts they run are listed with the digest they were listed with, and only
  those are trusted. `plugins` and `plugin_set{name, on: true, hash?}` for a plugin that is not as it was trusted. `hash` is optional: the folder hash the
  person was shown. When it is there and the plugin's folder hashes to something else now, the driver does not trust or
  turn on anything and answers with words that say the plugin changed since it was shown and to look at it again; without
  it, a trust is of the folder as it is (as before).

Two fields are added to the `plugins` items, optional, said for a plugin in force (`on`): `trust` (`"trusted"`,
`"never"` or `"changed"`: whether the plugin's folder is as the person trusted it; its hooks and MCP servers run only
while it is `trusted`) and `hash` (the SHA-256 of its whole folder as it is now, the one a trust keeps). A client that
does not read them is as before. One installed from a catalogue also has `from` (`{catalogue, address, commit}`) and
`newer` (words said when the catalogue has another version, else null).

## Catalogues of plugins and skills

Optional, additive (`docs/catalogue.md`). All of it is answered while a turn runs too. Only `catalogue_add`,
`catalogue_refresh` and `catalogue_show` of an entry in a repository of its own fetch anything.

- `catalogue{key?}` answers `catalogue{sources: [{name, address, commit, read, entries, error}], items: [{name,
  catalogue, kind, description, version, from, installed, newer}], more, error?}` as last read; `kind` is `"plugin"` or
  `"skill"`.
- `catalogue_add{address, name?, ref?}`, `catalogue_refresh{name?}` and `catalogue_remove{name}` answer a `notice` with
  that name in `of` (and `error: true` when it did not work), then `plugins` and `catalogue`.
- `catalogue_show{name, catalogue, key?}` answers `catalogue_entry{name, catalogue, text, sha256, commit, warnings, runs,
  changes, on}`, or `catalogue_entry{name, catalogue, error}`. `text` is all the entry holds, to be shown as it is.
- `catalogue_install{name, catalogue, sha256}` installs what `catalogue_entry` showed, named by its `sha256`, or nothing.
  A new plugin is off. One that is on (`on`) is replaced and trusted as it was shown, so a client says so before it asks.
- `plugin_line{line}` is the chat's `/plugin LINE`: a `notice` with its words, then `plugins` and `catalogue`.

## Chats of the older .NET Code Arena

Optional, additive (`docs/import-legacy.md`). When such chats are on the machine and not yet brought over, `state` gains
`legacy_chats{count, said}`: the words for a notice with two buttons. A client answers with `legacy_import` (reply
`legacy_done{imported, messages, already, empty, skipped_messages, bad_lines, too_long?, problems, said, dry_run}`, counts and words
of its own, never a chat's) or `legacy_dismiss` (reply `legacy_found{count: 0}`, and the offer is not made again). A client sends
`legacy_dismiss` only for an explicit Not now: a notice closed without a click is no answer, and the offer comes again at
the next start.
`legacy_scan` asks how many wait now (reply `legacy_found{count, said}`). The `sessions` items gain `imported`, true for a
session brought over. A client that knows none of it shows no offer.

## What each session does

Optional, additive (`docs/sessions.md`). Each item of `sessions` gains `state`: `working`, `waiting` (it asked the person
something), `idle` or `interrupted` (its last turn was cut off). A client shows a state it does not know as none.

- `sessions_all{words?, state?, limit?}` is answered with `sessions_all{words, state, items, more, all}`, newest first: the
  sessions whose title or folder holds every word, in that state. An item has `id`, `title`, `folder`, `model`, `state`,
  `updated`, `age` (in words), `messages`, `turns`, `resume` (the command that takes it up in a terminal), `current`, and
  where they are known `since`, `open{pid, face}` and `cost{words, by, approx, partial}`. The window is answered with every
  folder's (`all: true`); a page and an editor's client with those of the folder they are on (`all: false`).
- `session_window{id}` opens a session in a window of its own and is answered with `session_window{id, error?}`. A page and
  an editor's client are refused.

## Messages sent while the agent works: into the run, or queued

A `send` that comes while a turn runs is as it always was: a message the turn reads at its next step, or, for a command
and for files, one that waits for the turn's end. `send` may have `when`, optional:

- `when: "now"`: that, said outright.
- `when: "after"`: into the session's **queue**. A message of the queue is held until the work is over, then runs as a turn
  of its own; several run one after the other, in their order. With nothing running and an empty queue it is sent at
  once; with something in the queue it goes behind it.

With no `when` a message goes as `"now"`: **the driver does not apply the person's setting `chat.whileWorking`** (`steer` or
`queue`) for a client. `state` and `status` say it as `while_working`; a client that offers both ways reads it and
always says `when` while a turn runs. A driver before 2.13 does not know `when` and says no `state.queue`: offer one way.

The work is over when the turn has ended, under a goal when the goal is met or paused, and with a proposed plan once the
person answered it. Commands in the background do not delay the queue. The driver begins the turns; a client starts none.
One message begins at a time, and it is taken off the queue only when its turn has begun.

What the driver says:

- `queued{id, text, key?, later?, after?, quote?, files?, attachments?}` as a message is put to wait. `later`: it waits for
  the turn's end; `after`: it is in the queue (always with `later`).
- `queue{items, says?, held?, waits?, id?}` at each change: all that waits, first what waits for the running turn, then the
  queue in its order. An item: `{id, text, later, after?, again?, files_gone?, phone?, quote?, files?, attachments?}`. `again`: its
  turn had begun when Code Arena ended. `phone`: the paired phone that sent it, by its name; the driver alone says so. In yolo
  mode nothing from a phone begins: the queue is held (`yolo`) before it, also after `queue_now`; and so (`refused`) before a message of a phone
  that was taken away since, or may not write any more. A `queue_edit` of the
  client's makes the words the person's own. `files_gone`: Code Arena was started again since, and its attachments are lost: the queue
  is held (`refused`) before such a message, and only `queue_now` for it sends it, without them. `says`: how the queue stands, in words to show (left out while it is empty). `held`: nothing of it begins by itself, and why:
  `person` (held by hand), `stopped`, `failed` (the last turn was stopped or failed), `left` (Code Arena ended before),
  `refused` (the first could not be sent; `says` has the reason). `waits`: `goal`, `plan` or `models`. `id`: the message a
  request was about.
- `state.queued` is those items and `state.queue` is `{says?, held?, waits?}`.
- `user{late: true, queued: [id]}`: its turn begins. It runs with the mode, the model and the project in force then.
- `refused{of: "send", key, reason}`: the queue is full (100 messages, or 2,000,000 bytes): give the words back.
- `notice{of: "queued"}` after `state`, for a client with no list: what an earlier run left and how to go on with it by
  typing. A client that shows the queue leaves it out.

What a client asks, also while a turn runs, each answered by `queue` to every face or by `queue_error{id, reason}`:

| Request | What it does |
|---|---|
| `queue_edit{id, text}`, `queue_cancel{id}` | change or remove a message until it is read; its quote and files stay with it |
| `queue_move{id, before}` | put it before that message of the queue (`null`: last) |
| `queue_now{id}` | while a turn runs: into that run (words only, not a command or files); at rest: its turn begins |
| `queue_hold`, `queue_continue` | nothing begins until continued; go on |
| `queue_clear{only?}` | remove all that waits; `only: "after"`: the queue alone; `only: "now"`: the rest alone; any other `only` removes nothing (`queue_error`) |

Every request names a message by its `id`, so two faces that change the queue at once do not act on each other's places:
one that comes for a message already read or removed is answered by `queue_error`. The queue belongs to the session and is
kept with it: after a restart it is there again, held.

## A paired phone in the session

While phones are switched on (`phone.enabled`) a phone may follow the session and work in it ([phone-protocol.md](phone-protocol.md)).
A client needs nothing for it: what a phone sends comes as `user`, `queued` and `queue` as any face's does. `answered{id,
answer, by?, job?}` says that a question is settled: `by` is the phone that answered it, by its name, and `job` the
background task whose question it was.

A session a phone works in cannot be opened while its turn runs: `ide --stdio --resume ID` is answered with
`remote_refused{error}`, and `session_resume` with a `notice` that says so. Between turns it is let go of there.

## The PET's characters

All of it is answered while a turn runs too, and, but for `pet_now`, to the client that asked alone. A client shows a state it
does not know as `idle`. A character's words are a stranger's: show them as plain text. What a pack is: [pets.md](pets.md).

- `pets` answers `pets{items, chosen, installed?, error?}`. An item has `id`, `name`, `names?` (the name by language),
  `description?`, `version`, `author`, `license`, `from` (`"built-in"`, `"yours"` or `"installed"`), `at?` (its folder), `states`,
  `palette: [{id, name, color}]`, `looks: [{id, name, colors}]`, `new?` (its page was not shown yet: it is not drawn before
  `pet_import` with `at`, and `pet_install`) and `error?` (it cannot be used). `chosen` is the id chosen, whether it is there or
  not, the first character's when none was, and `"none"` for no character. `installed` is the id just brought in, `error` why
  one was not taken away.
- `pet_strip{id, state, px, have?, key, colors?, outline?}` answers `pet_strip{key, id, state, shown, hash, data?, cell: [w, h],
  frames, ms, play, still}` or `{key, id, state, error}`: one PNG (base64) with a state's frames in a row, each `px` high (16 to
  512). `shown` is the state the character has for it, `ms` how long each frame stays, `play` `"loop"`, `"once"` or `"rest"`,
  `still` the frame shown where nothing moves. There is no `data` when `have` is its `hash`. `colors` are ones being tried
  (`{"look": "night", "skin": "#b3202a"}`), else the settings' own (`pet.colors`); `outline` (`"#rrggbb"`) draws a line around the
  character, for a high contrast theme.
- `pet_import{path}` (a whole path, or one after `~/`) answers `pet_shown{sha256, report, preview: {data, cell, still} | null}` or
  `{error, faults?: [{file, why}]}`: nothing is brought in yet. `pet_install{sha256}` brings in what was shown last, and nothing
  else, then answers `pets`, or `pet_shown{sha256, error}`; `pet_remove{id}` answers `pets`. The window alone may send these three:
  a page and an editor's client are refused.
- `pet_now{state, count, since}`, to every client when it changes, once one has asked for `pets`, and to each that asks for them:
  how the work stands, the most urgent first: `asks`, `failed`, `done`, `working`, `thinking`, `idle`, `sleeping`.
- `pet_seen`, with no answer: the person saw what failed or is done, so it need not be said longer.

## The PET's quick chat

Beside the session ([quick-chat.md](quick-chat.md)): nothing of it is in the thread. Every answer goes to the client that asked,
but for `pet_reminder`.

- `pet_ask{key, text, files?}` answers `pet_taken{key}` at once, `pet_words{key, delta}` as the words come (twenty a second at
  most), `pet_note{key, text}` (it is asked again, it waits in the model's line), and at the end `pet_said{key, text, ms,
  first_ms, cut, usage}` or `pet_said{key, error}`. `files` are paths; the program's own window alone may give them. One question
  is answered at a time for a client: a newer one ends the one before, which is then answered by nothing more.
- A line that asks what the program knows itself is answered `pet_rows{key, title, rows: [{text, state?, job?, ask?, stop?,
  turn?, elsewhere?, remind?, reminder?}]}` with no model asked. `job` is for `job_open`, and for `job_stop` where `stop` is true;
  `turn` is the session's own answer (`stop`); `elsewhere` is another program's session. `remind{text, at}` is a reminder as it
  was understood and not kept yet; `reminder` is the id of one that is kept.
- `pet_remind{key, text, at}` keeps a reminder (`at` in milliseconds since 1970), `pet_remind{key, remove: id}` takes one out; both
  answer `pet_rows`. `pet_reminder{id, text, at, late_min?}` goes to every client when its time has come.
- `pet_stop{key}` ends an answer: no `pet_said` follows. `pet_new` begins a new talk.
- `pet_history` answers `pet_history{items: [{text, said}], reminders: [{id, text, at, made}], elsewhere: {working, waiting}}` and
  has the connection to the model's server made ready: ask it when the person goes to the box, not at a start or by a timer.
- `--client pet` is the PET's own process: its driver begins with `client: "pet"` in the hello, watches nothing, says no
  `alive`, connects the settings' tool servers only with `"work"` in `can`, and takes these alone, whatever else they
  hold: `hello`, `state`, `pets`, `pet_seen`, `pet_ask{text, files?}`, `pet_stop`, `pet_new`, `pet_history`,
  `pet_remind{text, at | remove}`, `attach_pick`, `jobs`, `agent_task_new{prompt, edits}`, `job_stop{id}`,
  `job_answer{id, ask, answer: "yes" | "no"}` and `quit`, each with its `key`. All others are dropped and written to the log.

## The scenes in empty places

A small picture of the season behind the words of an empty editor and an empty chat ([scenes.md](scenes.md)). The native
window works its own out; a page asks.

- `scene_ask{day: "2027-03-18", hour, zone, languages}` answers the page that asked with `scene{day}`, all of it the client's
  own: its day, its hour, its time zone's name and its languages, neither kept nor logged. With a scene it also has `id`,
  `name`, `art` (`crates/ca-core/src/season/art.rs` says how it is read), `toy` (whether a press plays with it) and
  `chosen` (whether the person picked it, whatever the day). Without `id` there is no scene.
- `scene_not_today{day, id}` shows none for the rest of that day; with `until: "told"` none until `until: "now"` is said. It is
  kept in the data folder and answered to every face with `scene_quiet{not}`: the day, `told`, or empty. `state` has the
  same as `scenes{not}`.

## The page's look

The page in a browser is drawn in the window's theme: the driver works it out from the settings, as the window does, and
the page has the window's own table of colours, sizes and icons (`web/src/generated/`, written by a test of `ca-native`).

- `look_ask{dark, high_contrast}` says how the page's system is and answers `look{theme, id, kind, colors, tokenColors,
  names, follows, accessible}` to the face that asked, and again when a setting changes it. `theme` is the theme's name;
  `kind` is `dark`, `light`, `hc` or `hcLight`; `names` lists every theme there is to choose (`{name, kind, from?}`);
  `follows` says it goes with the system's dark and light; `accessible{contrast, focus, colors, motion}` is what the
  accessibility settings ask of a page. With `window.autoDetectHighContrast`, and while the theme goes with the system, a
  system that asks for more contrast gets a high contrast theme; a theme chosen by name stays. A face is told again only a
  look that is another than its last.
- `look_ask{dark, preview: NAME}` answers `look{preview, …}` with that theme, for a picker. Nothing is kept.
- `look_choose{theme}` writes what the window's theme picker writes (`workbench.colorTheme`, then
  `window.autoDetectColorScheme` off) and answers `look` at once; while a turn runs the settings are written when it ends.
  A name no theme has is `refused{of, reason}`. Every face may choose: each may write the two settings with `set_setting`.

## A file saved in parts

A page's message may be 1 MiB at most, and a file that opens may be 5 MB. A longer text goes as `save_part{of, path, part,
last, text}`: `of` is `save` or `backup`, the parts are numbered from 0 and sent in order, and the one with `last: true` may
carry `modified` and `force` as a `save` does. The whole is answered as that `save` or `backup` is. A part that is missing, or
a text over 5 MB, gives up what came and is answered `saved{path, error}` (of a `backup`: a `notice`), once: the parts
of that text still on their way are let fall.

## Safety

- Standard output carries the protocol and nothing else; the key in the hello is held in memory and kept out of the log
  and of every line the driver writes.
- Only the hello's `arena` key is taken from the client; the driver never writes it to disk.
- The extension has no telemetry; the driver sends nothing the session does not.

## Versioning

`protocol` stays 2: a message only ever gains fields, and a reader passes over a field it does not know. `client` and
`can` are optional hello fields added to protocol 2; a hello without them is a window on another computer. A change a
reader of an older build could not work with is a new protocol number.

## Windows

What holds by construction (compiled and linted for `x86_64-pc-windows-gnu` here, run only by CI on Windows):

- **Standard output guard.** Before anything runs, the driver takes private duplicates of the process's standard input
  and output for the protocol (`ca_pty::take_stdio`: `DuplicateHandle`, not inheritable), clears the inherit flag of
  the originals (`SetHandleInformation`), points `STD_INPUT_HANDLE` at `NUL` and `STD_OUTPUT_HANDLE` at the standard
  error (`NUL` when there is none). A tool, hook, shell or tool server started from the driver gets neither the
  protocol's handles nor a way to write to them. The C runtime's descriptor 1 is not moved: the Rust standard library
  does not use it, and a program is started with the process's handle table, not with descriptors.
- **Take-over without a signal.** A driver that wants a session another driver holds writes `drivers/<session>.take`
  (its process number in it) beside the lock and waits for the lock as on Linux (30 s). The holder looks for the
  file every 500 ms, deletes it, tells its client `remote_refused` with the same words as on Linux (`TAKEN_UP`,
  `TAKEN_UP_EDITOR`), ends as `quit` ends it, and its process ends by itself 25 s later at the latest. The file is
  written again when the holder deleted it and the lock has not come yet (a third driver may hold it by then), and
  taken back when the wait is given up or the lock is had. This is used on every system; Linux and macOS also still
  send USR1. The file logic is portable and unit-tested on Linux (`remote_face` tests, `ide_stdio_local`).
- **Stale requests.** A request is heard only when it is newer than the lock the holder took, and not when it is the
  process's own. A request older than that, left by a driver that ended before it heard, is deleted when the next
  lock is taken, so it never makes a new driver quit.
- **End.** The extension kills the driver by handle: there is no `bye`. The lock file is opened with no sharing and
  not inheritable (Rust's default), so a tool the driver started does not keep it open, and the operating system
  closes it as the process ends: the next driver can take it at once. Nothing deletes the lock file; a number left in
  it names nobody until a driver holds it.

Only CI on Windows proves: that the guard's calls succeed on the handle kinds a spawned stdio pipe has, that a child
really gets no protocol handle, that the sharing-violation lock is freed at once by the kill, that a `.take` file's
modification time compares as intended on NTFS, and the `ide_stdio_local` tests themselves. Processes the driver
started (tool servers) are not stopped by a kill of the driver by handle; they end when their pipes close. The
`ide_stdio` tests stay Linux-only (they use the fake ssh).
