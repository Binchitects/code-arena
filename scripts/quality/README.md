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
     have a follow-up prompt run as a fresh session once the first has ended; the tag is per run, but the person's own
     memory (their home) is used as it is, so a run may leave a memory behind there.

## Running it

It builds nothing: give it a binary.

```sh
python3 scripts/quality/gate.py selfcheck          # offline: each judge fails as made and passes once fixed
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite t10 --runs 1 --timeout-scale 3 --out OUT
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite r6 --runs 3 --windows 32768,16384 --timeout-scale 5 --out OUT
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite t11 --runs 1 --timeout-scale 5 --out OUT
scripts/quality/baseline.sh run v0.9.0             # builds a released tag, then T10 once, R6 twice at 16K and 32K, t11 once
python3 scripts/quality/gate.py summary --out OUT  # the table again
```

`selfcheck` also replays the recorded stream and usage log in `fixtures/` through the metrics below and the prefix
breakdown through its fixture request, all offline.

A run is recorded as one line in `OUT/results.jsonl` when it ends, with the binary's sha256. Running the same
command again skips every (task, window, run) already recorded there for that binary, so a stopped baseline carries on
where it was (a run cut off before its line was written is made again from the start); an OUT folder holds one
binary's runs, and the table counts each (task, window, run) once, its last line. A run that got no answer at all and ended on an
error (the gateway down, or listing no model) is written with `no_engine: true`, is not counted, and stops the gate
(exit 3): run it again once the engine is back.

The scales above are the baseline's (T10 1,800 s a task, R6 7,500 s a run: on a local model at 2 tokens a second one compaction takes half an hour): keep them when comparing a wave
against it. Options: `--tasks a,b` (only these), `--windows 16384,32768`, `--keep` (keep each run's repository),
`--timeout-scale 1.5`, `--halt-after 3` (stop after that many runs in a row went past their limit).

Each run uses the person's normal Code Arena home: their login, settings and default model (`code-arena -p … --mode
yolo --output stream-json -C REPO`). It writes:

- `OUT/results.jsonl`: one line a run (task, window, run, pass, detail, wall time, requests, prompt, cached and
  completion tokens, compactions, clearings, tool calls by name, exit code, time-out);
- `OUT/summary.md`: the table, and the pass counts per suite and window;
- `OUT/runs/<task>[-w<window>]-r<n>/`: the run's stream, stderr, judge line and usage log (when written);
- `OUT/meta.json`: the binary, its sha256 and version, and the windows forced per model.

## How the windows are forced

`agent.context` is used only when the gateway lists no window for the model, and a project cannot set it. So the
gate forces a window the way Code Arena itself records an engine smaller than the gateway says: a temp data folder
(`OUT/data-w<window>/code-arena`) whose entries are links to the person's own, but for `engine-windows.json`, which
says `{"said": <listed>, "holds": <window>}` for every model `code-arena models` lists, keyed by the gateway that
`code-arena doctor` names (`GATE_GATEWAY` overrides it). The run gets `XDG_DATA_HOME` pointed at it. Nothing of the
person's is changed. It does not work with `CODE_ARENA_HOME` set.

## What is counted

- **usage log** (the token columns when the binary writes it): every run sets `CODE_ARENA_USAGE_LOG` to
  `runs/…/usage.jsonl`, one line per request the gateway completed: main, summary and side requests, a sub-agent's
  included, and a run cut off at its limit keeps what it logged. They are summed into `log_*` fields: requests by
  purpose, prompt, cached, completion and reasoning tokens, the summary requests' prompt and completion, the
  largest single prompt (`log_peak_prompt`) and the answers cut at their length (`log_cut`). `meta.json` says
  whether the binary supports it (its name is in the binary).
- **steps**: `step_end` lines in the stream, one per main request.
- **stream tokens** (`prompt`, `cached`, `completion`): the `result` line's usage, the turn's main requests only;
  a run that ends on an error or a time-out has none. The table uses them only for a binary with no usage log.
- **compactions**: notices that start "Compacting"; **clearings**: "Cleared earlier tool results".
- **errors**: runs whose `result` line is an error (a refused last request, say). The judge still reads the
  repository, so such a run can pass.

## Failure signals (per run, and the second table of `summary.md`)

From the stream-json and the usage log, beside the pass columns: tool errors by tool (`tool_end` lines with `is_error`;
edit_file and write_file apart from the rest), calls mended by the program ("This call was mended before it ran"), the
notes that asked the model to try another way ("The model made the same calls with the same results"), requests,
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

## The memory eval

`cargo test -p ca-cli --test memory_eval -- --nocapture` (a scripted gateway and a fake Arena, no network): (a) a
decision kept in one session is in the next one's prompt, passing at the head; (b) a 5 s recall, (c) 'yes, continue' makes no
recall request, (d) a start with Arena delayed 10 s, (e) precision at 3 on 20 labelled queries are `#[ignore]`d until
the memory lane merges (`-- --ignored`). It prints a table of chars injected per message and ms to the first request.

## Baseline

`BASELINE.md` holds the v0.9.0 binary's sha256, the offline numbers, and the live table to fill with
`scripts/quality/baseline.sh run v0.9.0`.
