# The quality gate (T10 and R6)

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

## Running it

It builds nothing: give it a binary.

```sh
python3 scripts/quality/gate.py selfcheck          # offline: each judge fails as made and passes once fixed
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite t10 --runs 1 --timeout-scale 3 --out OUT
BIN=/path/to/code-arena python3 scripts/quality/gate.py run --suite r6 --runs 3 --windows 32768,16384 --timeout-scale 5 --out OUT
python3 scripts/quality/gate.py summary --out OUT  # the table again
```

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
