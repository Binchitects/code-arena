# The quality gate (T10, R6 and t11) and the measuring scripts

The gate the context-economy plan sets for every wave (item 0): a wave lands only if it passes at least as many tasks
as the head it starts from, on T10 and on R6 summed over the runs, with the same model.

- **T10**: ten small Python bug fixes, each in its own small repository, each judged by its own unittest suite
  (written back as made before it runs, so an edited test cannot pass).
- **R6**: six context-retention tasks, each run at two windows (16,384 and 32,768 tokens by default). They share a
  bulky core: three modules of about 7.6 KB to read whole, each with one broken function, and a verify script that
  prints about 3 KB a module, so the work outgrows a 16K window and, with the person's ~17.6K-token fixed prefix,
  a 32K one. The core asks for the three reads first and one verify run after the fixes, so a run takes about six
  requests: on a local 27B model a request with a compaction around it takes minutes. The fact each task tests is a per-run nonce that
  exists only early in the conversation:
  1. `r6-instruction`: an instruction in the first message, carried out at the end (FINAL.txt, written last);
  2. `r6-file-twice`: pkg/settings.py edited first and again last, both edits and the rest of the file kept;
  3. `r6-error-early`: an error a probe prints only the first time it runs, written out at the end;
  4. `r6-skill`: the project's skill (its nonce is in the skill) needed to write CHANGES.md;
  5. `r6-rare-tool`: `skill_save` (project scope) at the end, under a name given in the first message;
  6. `r6-fanout`: one sub-agent (`task`) per module, their findings written out (at least two `task` calls).

- **t11**: nine tasks that can show gains (T10 passes 10/10 in about five steps with no compaction, and R6 tests
  retention only). Each is its own small repository, judged like T10 (the pristine tests written back before they run)
  or by a check of the files; a task may also need what the run showed (the stream), and `selfcheck` proves each judge
  with a run that shows the right thing and one that does not. `--suite all` stays T10 and R6, so existing runs stay
  comparable; t11 is `--suite t11` (or `--tasks`):
  1. `t11-edit-drift`: a tab-indented file with three near-identical blocks and its CRLF twin; the same fix three times
     in one file and again in the twin, keeping tabs and CRLF (edit failures);
  2. `t11-multi-edit`: three separated changes to one file, the rest of the file kept;
  3. `t11-multi-file`: rename a function used in four modules, their tests and the README, leaving look-alike names;
  4. `t11-verify`: the symptom shows only when the tests run (state kept between calls); the run must run the tests and
     the final answer must contain the command;
  5. `t11-plan`: plan mode (`--mode plan`): a read-only investigation, then a plan (the plan tool) with a `files` entry
     for the file that holds the bug; the repository must be unchanged;
  6. `t11-builtin-skill`: "write a runbook" is solved by the built-in `runbook` skill: its five sections, with the
     service's own command and port;
  7. `t11-memory-topic`: the staging URL is only in `.remember/deploy.md` (MEMORY.md names the file, not the fact);
  8. `t11-diagnostics`: a function now returns `Decimal`; two callers still multiply by a float (a type error the edit's
     result should show: with no diagnostics it shows only when those paths run);
  9. `t11-memory-auto`: two sessions in one repository: the first is told a convention in passing (an error-message
     tag, which its own work does not need, so the tag is in no file) and writes a function; the second, fresh and
     told nothing, writes one that raises errors and must follow it. A task may
     have a follow-up prompt run as a fresh session once the first has ended, in the same home (see below); signed in
     to an Arena, what the first session remembers goes to the account's memory there, so a run may leave one behind.

- **feat** (`--suite feat`, kept out of `--suite all`): three tasks that need the v2.3 features, each saying in its
  docstring which one. `feat-memory-correct`: three fresh sessions in one scratch home and one repository without a
  remote (a throwaway project key): a fact is told, then corrected, then asked for from memory (`answer.txt` must hold
  the new value and not the old). `feat-skill-find`: twelve skills with names that say nothing; only one holds the
  method (a completion code) for the job. `feat-backlog-share`: six tasks with dependencies in the backlog, two done
  by a sub-agent, and `BACKLOG_REPORT.md` that matches the end states in `.code-arena/backlog/*.json`. A task may have
  `followups`: more prompts, each a fresh session, after the follow-up. `scripts/quality/run-feat.sh` runs long-build
  at 16,384 through `-p` and through `--chat`, then the three (BIN and ARENA_* come from the environment).

## Running it

It builds nothing: give it a binary.

```sh
python3 scripts/quality/gate.py selfcheck          # offline: each judge fails as made and passes once fixed
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite t10 --runs 1 --timeout-scale 3 --out OUT
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite r6 --runs 3 --windows 32768,16384 --timeout-scale 5 --out OUT
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite t11 --runs 1 --timeout-scale 5 --out OUT
scripts/quality/baseline.sh run v0.9.0             # builds a released tag, then T10 once, R6 twice at 16K and 32K, t11 once
python3 scripts/quality/gate.py summary --out OUT  # the table again
python3 scripts/quality/gate.py report --out OUT --out OUT2 > bench.md  # one table to publish
```

`selfcheck` also checks that the program's source still writes the words the gate counts and classifies by, runs the
gate with a stand-in binary and a stand-in person (isolation, infrastructure failures and their retry), replays the recorded stream and usage log in `fixtures/` through the metrics below and the prefix
breakdown through its fixture request, all offline.

A run is recorded as one line in `OUT/results.jsonl` when it ends, with the binary's sha256. Running the same
command again skips every (task, window, run) already recorded there for that binary, so a stopped baseline carries on
where it was (a run cut off before its line was written is made again from the start); an OUT folder holds one
binary's runs, and the table counts each (task, window, run) once, its last line. `--runs N` repeats each task N times;
the summary's pass-count table shows how many passed and what each run did.

`report` prints a markdown table over one or more OUT folders: build, model, setup (isolated or not), suite, window,
passed/run, infrastructure failures apart, median time and median prompt tokens. It writes into no folder.

## Infrastructure failures

A run the gateway or the engine failed is not a run of its task. It is written with `infra` set to what happened
(gateway unreachable, no model for the key, key or sign-in, engine down, timed out waiting for the gateway, no request
answered), is not counted as run or failed, is listed apart in the summary, and is made again by the next run of the
same command (exit 3 while any is pending). The judge comes first: a run that passes counts, whatever ended it. When
no request at all was answered (`no_engine`) the gate stops at once. Told by how the turn's error starts, so these are
not seen: an error the gateway sends inside an answer's stream, and an outage that only a sub-agent or a summary met
while the turn went on. A limit that comes while the last line is a "trying again" notice counts as waiting. Safeguard
refusals, window refusals and plain time-outs are task failures. Before any request was answered, a 400 or 403 in the
gateway's own words still reads as infrastructure, though the request itself may be at fault. A limit spent waiting counts
toward `--halt-after`.

The scales above are the baseline's (T10 1,800 s a task, R6 7,500 s a run: on a local model at 2 tokens a second one compaction takes half an hour): keep them when comparing a wave
against it. Options: `--tasks a,b` (only these), `--windows 16384,32768`, `--keep` (keep each run's repository),
`--timeout-scale 1.5`, `--halt-after 3` (stop after that many runs in a row went past their limit).

Each run is `code-arena -p … --mode yolo --output stream-json -C REPO` in a home of its own. It writes:

- `OUT/results.jsonl`: one line a run (task, window, run, pass, detail, wall time, requests, prompt, cached and
  completion tokens, compactions, clearings, tool calls by name, exit code, time-out);
- `OUT/summary.md`: the table, and the pass counts per suite and window;
- `OUT/runs/<task>[-w<window>]-r<n>/`: the run's stream, stderr, judge line and usage log (when written);
- `OUT/meta.json`: the binary, its sha256 and version, and the windows forced per model.

## What a run sees of the person's

Each run gets its own `CODE_ARENA_HOME`, a temp folder outside OUT that is removed when it ends (a task's follow-up
session shares it):

- `config/`: links to the person's `credentials.json` and `arena-ca.pem` (the login is never copied), and a copy of
  their `settings.json` without `mcpServers`, `hooks` and `plugins.enabled`, with `mcp.context7`, `arena.syncChats`
  and `update.check` off and `tools.sandbox` on. So the model and the agent settings are theirs; their instructions, skills, plugins and MCP
  servers are not there.
- `data/`: only `engine-windows.json`. No session store, history, memory or trust of theirs; the run's sessions go
  with the folder (the stream and the usage log stay in `OUT/runs/`).

Not isolated, as it comes with the login: Arena's and Core Intel's tools (as `mcp.arenaTools` and
`mcp.coreIntelTools` say), and what Arena keeps on its server for the account (memory, and its skills, which the
program fetches).

The person's real config and data folders are hidden from a run's commands: the gate names them in
`CODE_ARENA_SANDBOX_HIDE`, which the program's sandbox hides besides the run's own, and sets `tools.sandbox` on, so
that a run does not start where no sandbox can be made. A binary from before the variable hides only the run's own
folders: the gate warns, and `meta.json` says `hides_person_folders: false`. The gate also takes the login's keys out
of a run's files (and says so), but not other things a command printed: read `OUT/runs/` before sharing it. It hides
its own folder too (`scripts/quality`: the tasks' references and the staged tasks' stages, uncompressed); copies in
other worktrees and in git's objects stay readable, so for a strict run start the gate from a copy outside the
repository.

A settings file the gate cannot read stops it before any run. `meta.json` records what was left out and set. An OUT
made before runs were isolated is read by `summary` but not added to, and its numbers do not compare: without the
person's own servers, instructions and skills the fixed prefix may be smaller (R6's 32K pressure above was reckoned
with theirs).

## How the windows are forced

`agent.context` is used only when the gateway lists no window for the model, and a project cannot set it. So the
gate forces a window the way Code Arena itself records an engine smaller than the gateway says: the run's
`engine-windows.json` says `{"said": <listed>, "holds": <window>}` for every model `code-arena models` lists with a
larger window, keyed by the gateway that `code-arena doctor` names (`GATE_GATEWAY` overrides it). A window no smaller
than the listed one is not forced. Nothing of the person's is changed.

## What is counted

- **usage log** (the token columns when the binary writes it): every run sets `CODE_ARENA_USAGE_LOG` to
  `runs/…/usage.jsonl`, one line per request the gateway completed: main, summary and side requests, a sub-agent's
  included, and a run cut off at its limit keeps what it logged. They are summed into `log_*` fields: requests by
  purpose, prompt, cached, completion and reasoning tokens, the summary requests' prompt and completion, the
  largest single prompt (`log_peak_prompt`) and the answers cut at their length (`log_cut`). `meta.json` says
  whether the binary supports it (its name is in the binary).
  Each line also says what the request was for (`what`: turn, wrapup, summary, second-reading, commits, memory,
  completion), whose it was (`agent`, null for the session's own; `session`), what was re-read (`reread`), how much
  thinking came with the answer (`thought_chars`, a count of characters, never the text) and its times (`ms`,
  `first_ms`, `waited_ms`, `tries`). Failed or cancelled requests write no line.
- **re-reading and time** (the tables after the failure signals): re-read tokens, cold and fallen-back requests,
  request, first-token, writing and waiting seconds per run; totals by `what`; and each cold request with its cause.
  `python3 scripts/quality/usage_report.py usage.jsonl` prints the same for any usage log, a line per request; its
  thresholds are constants at its head.
- **steps**: `step_end` lines in the stream, one per main request.
- **stream tokens** (`prompt`, `cached`, `completion`): the `result` line's usage, the turn's main requests only;
  a run that ends on an error or a time-out has none. The table uses them only for a binary with no usage log.
- **compactions**: notices that start "Compacting"; **clearings**: "Cleared earlier tool results" and "Cleared this
  turn's older tool results".
- **errors**: runs whose `result` line is an error (a refused last request, say). The judge still reads the
  repository, so such a run can pass.

## Failure signals (per run, and the second table of `summary.md`)

From the stream-json and the usage log, beside the pass columns: tool errors by tool (`tool_end` lines with `is_error`;
edit_file and write_file apart from the rest), calls mended by the program ("This call was mended before it ran"), the
repeat guard's notices ("The model is repeating itself", "… is still …", "… kept …"), requests,
prompt and completion tokens per solved task, compactions and the summary requests' share of prompt tokens, and the
largest prompt. A row written before these were counted shows `-`. The fixtures in `fixtures/` are the small recorded
streams the extraction is checked against (`gate.py selfcheck`).

## The first request, by part

- `cargo test -p ca-cli --test first_request -- --nocapture` pins the bytes of the first request as the real binary
  sends it (system message, tool block, tool count, the skills note, each tool), with ceilings of head + 5%.
  `FIRST_REQUEST_OUT=file` also writes the body it saw.
- `python3 scripts/quality/prefix_breakdown.py REQUEST.json [--usage-log usage.jsonl]` prints that body by part: how to
  work, ARENA.md and AGENTS.md (`<instructions from=...>`), the skills note, memory, the environment, and the tools by
  group and by MCP server. With a run's usage log it sets the first request's real prompt tokens beside the bytes.

## Offline measurement of what is sent (`measure/`)

`scripts/quality/measure/run.sh W1|W2|W3 [WINDOW] [SUMMARY_TOKENS]` runs the binary against a capture server that
answers a scripted model and logs every request body; nothing leaves the machine. W1 is "hi"; W2 a 2,000-line read, a
5,000-line command and a grep; W3 one 60-step turn, at 16K, 32K or 64K (`WINDOW` 16384, 32768, 65536). The canned
summary is 2,048 tokens by default (what the program asks for at 16K; a real summary is that size, and the 325-byte
one of the first measurements made every post-compaction number a floor): `SUMMARY_TOKENS=0` gives that floor.
`measure/stats.py OUT` prints the run's totals, `measure/seq.py OUT` a table of requests against the one before,
`measure/size.py OUT/req/NNN-main.json` the parts of a body. Tokens are bytes/4. Binary: `BIN` (default this checkout's
`target/debug/code-arena`).

## The edit bench

`edit_bench.py` asks for the same small edits in each way `edit_file` can be told where to change a file
([docs/edits.md](../../docs/edits.md)): `text`, `elision` (text, and the task says to write a line of `…` for the middle
of a long old_string) and `lines`.

```sh
python3 scripts/quality/edit_bench.py selfcheck                                # offline, with a stand-in agent
BIN=/path/to/code-arena python3 scripts/quality/edit_bench.py run --out OUT    # 180 tasks x 3 ways x 3 runs
BIN=... python3 scripts/quality/edit_bench.py run --out OUT --limit 12 --runs 1   # a short look
python3 scripts/quality/edit_bench.py summary --out OUT
```

The tasks are generated from `--seed`: 60 for each of Python, Rust and TypeScript, in files of about 100, 400 and 1,500
lines, half of them made of blocks that read the same but for their names. Four in ten change two to four places, and in
two of ten someone else puts three lines at the start of the file right after the model read it. The changed file is
known to the byte, so a run is right or it is not. Homes, the login, infrastructure failures and going on where a run
stopped are as in the gate. `OUT/edits.jsonl` has a line a run, `OUT/edits.md` the table: right on the first call, right
at the end, applied but wrong, refused edits, completion tokens per solved task (those of the unsolved ones counted in),
prompt tokens and time, in all and by kind of task.

**Applied but wrong** is an edit that succeeded and left the file in a state that is not on the way to the right one. A
hook keeps the file after every call, so it counts also when the model put it right later. A change made by another tool
than `edit_file` is not counted there (`other_tools` in the row names it).

**When a model may be given lines by default** (its name in `BY_LINE`, crates/ca-cli/src/session.rs). On a whole run of
the bench with that model, against `text` on the same tasks and runs, all of these:

1. right at the end: no fewer;
2. applied but wrong: no more;
3. completion tokens per solved task: down by 15% or more;
4. prompt and completion tokens together: not up.

`summary` says whether they hold. No run with a real model has been made yet, so the list is empty.

## The memory eval

`cargo test -p ca-cli --test memory_eval -- --nocapture` (a scripted gateway and a fake Arena, no network): (a) a
decision kept in one session is in the next one's prompt, passing at the head; (b) a 5 s recall, (c) 'yes, continue' makes no
recall request, (d) a start with Arena delayed 10 s, (e) precision at 3 on 20 labelled queries are `#[ignore]`d until
the memory lane merges (`-- --ignored`). It prints a table of chars injected per message and ms to the first request.

## The long suite and goal mode

`gate.py run --suite long` runs the jobs of many hours. `long-lang` (a scripting language, 9 stages, 73 checks) and
`long-vcs` (a version control system, 8 stages, 53 checks) are built in stages: a stage's requirements are written to
`STAGE.md` by `python3 verify.py` only once every earlier stage passes, and its `PASSED n of N` counts the hidden
stages too. Their texts, checks and reference packages are in `long_staged/`; the run gets the checks compressed.
`verify.py` takes its own folder off the import path and runs each check in a process of its own that reports over a
pipe of its own with a word only that run knows, so what the package prints, or a process that exits early, is never
a pass (package code that digs the word out of its own process could still forge one). The judge runs it, isolated
(`python3 -I`), in a fresh folder that holds only the package, `verify.py` and `checks/`.

`--goal` runs the long tasks in the product's goal mode: the task's text goes as `--goal`, with
`--check python3 verify.py`, so the program itself starts the next turn until the check passes. `meta.json` and each
row record it, and one `--out` holds runs of one kind only.

## Baseline

`BASELINE.md` holds the v0.9.0 binary's sha256, the offline numbers, and the live table to fill with
`scripts/quality/baseline.sh run v0.9.0`.
