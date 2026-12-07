# Baseline of the v0.9.0 binary

The numbers every lane of the v1.0 plan is measured against. Two kinds: the offline ones, measured and recorded here,
and the live gate runs, which need the LLM gateway and are not yet made (the rows say so). The gate now runs each task
in a home of its own (see the README here): live runs made before that, with the person's own state, do not compare.

## The binary

- Built from the `v0.9.0` tag (`5387186d`), `cargo build --release --locked -p ca-cli --no-default-features`, in the
  build image, by `scripts/quality/baseline.sh build v0.9.0`.
- `code-arena 0.9.0`, sha256 `6f07594eb0b729987eba9aa7402b1b6ed3a5f41b9a7ae5b7d82bacfb06f1c738`.
- It writes `CODE_ARENA_USAGE_LOG`, so the gate's token columns count every request.
- The plan names a v0.9.0 binary with sha256 `70a64d00...`. That hash is `code-arena 0.8.1`, built from `913a9198`
  (`context-economy/gate/code-arena-913a9198`, `--version` says 0.8.1), the binary of the `cand-913a9198-*` runs. It
  is not v0.9.0; this page is for the binary above. The runs in `context-economy/` (36bfa49 `94b42e28...`, 33c5467,
  0925b62, 913a9198) are other binaries and are not comparable.

## First request (offline, exact)

`cargo test -p ca-cli --test first_request -- --nocapture` runs the real binary against a scripted gateway, with a
fake `virsh` on the PATH (so the VM tools are sent, as on a machine with a hypervisor) and an empty home. At the head
this lane was cut from (`fd51dead`, v0.9.0 plus the diagnostics source in the call context, which changes no byte
sent):

| part | bytes | per-tool ceiling rule |
|---|---|---|
| system message | 10,515 | head + 5% = 11,040 |
| of it: the skills note (35 built-in skills, a line each) | 8,760 | head + 5% = 9,198 |
| of it: how to work, task management, memory, environment | 1,755 | |
| tool block (compact JSON), 37 tools | 26,035 | head + 5% = 27,336 |
| system + tools | 36,550 | head + 5% = 38,377 |

The plan's figures (system 10,481, tools 26,734, 38 tools) were recorded by another method; 37 tools is what this
test sends; the plan's 38th was not identified (unverified). The skills note is
83% of the system message: the plan's "skills by name" item (the prefix lane) is where the bytes are.

By part (`python3 scripts/quality/prefix_breakdown.py scripts/quality/fixtures/first_request.json`):

| part | bytes | share |
|---|---|---|
| skills note | 8,761 | 24.0% |
| how to work | 1,369 | 3.7% |
| project memory block, environment | 385 | 1.1% |
| tools: files and shell (12) | 8,312 | 22.7% |
| tools: VM (7) | 5,456 | 14.9% |
| tools: plan and steps (5) | 4,613 | 12.6% |
| tools: memory and sessions (8) | 4,509 | 12.3% |
| tools: skills (2) | 1,619 | 4.4% |
| tools: code index (3) | 1,488 | 4.1% |

The ceilings are head + 5%, so a lane that shrinks a part passes untouched; the integration step tightens them to the
plan's targets (system <= 3.2 KB, tools <= 22 KB with a hypervisor, total <= 26 KB) by editing the `*_AT_HEAD` constants
in `crates/ca-cli/tests/first_request.rs`.

## What each workload sends (offline, `scripts/quality/measure/run.sh`)

The capture server answers a scripted model; the binary above runs with an empty home and a canned summary of 2,048
tokens (what the program asks for at 16K; the first measurements used 325 bytes, a floor). Tokens are bytes/4.

| workload | window | requests (main / summary) | total sent | first request | largest | first compaction after |
|---|---|---|---|---|---|---|
| W1 "hi" | 16,384 | 1 / 0 | 38,304 B | 38,304 B | 38,304 B | none |
| W2 2,000-line read, 5,000-line command, grep | 16,384 | 4 / 1 | 252,590 B | 38,431 B | 55,245 B | 2 steps |
| W3 60-step turn | 16,384 | 60 / 27 | 5,360,069 B | 38,451 B | 71,165 B | 7 steps |
| W3 | 32,768 | 60 / 2 | 4,907,402 B | 38,451 B | 104,549 B | 35 steps |
| W3 | 65,536 | 60 / 0 | 5,766,479 B | 38,451 B | 153,698 B | none |

At 16K the fixed 38 KB (about 9.6K tokens) is 58% of the window: with a full-size summary the run compacts 27 times in
60 steps (13 times with the old 325-byte summary): the loop the plan's compaction items remove.

## Offline memory baseline (`cargo test -p ca-cli --test memory_eval -- --nocapture`)

| scenario | at the head |
|---|---|
| (a) a decision kept with remember_project is in the next session's prompt | passes; 710 chars of project memory in the system message, 37 ms to the first request |
| arena answers at once (the plumbing) | 1 recall call per message, 123 chars injected per message, 134 ms to the first request |
| (b) recall that takes 5 s: first request under 2 s | fails: 5,178 ms |
| (c) 'yes, continue' makes zero recall requests | fails: 1 request |
| (d) Arena takes 10 s to start: first request under 2.5 s | fails: 8,203 ms (the 8 s limit) |
| (e) precision at 3 on 20 labelled queries over a fixture `.remember/` | fails: 0/20 (the head injects nothing from `.remember/` per message) |

(b) to (e) are `#[ignore]`d until the memory lane merges; they are the targets.

## Live gate (not yet run: the gateway was not used from this lane)

Run it with the gateway up:

```sh
OUT=DIR scripts/quality/baseline.sh run v0.9.0     # T10 once, R6 twice at 16384 and 32768, t11 once
```

`OUT` is the folder the runs go to; the script builds `OUT/code-arena-v0.9.0` only when it is not there, so point `OUT`
at the folder that holds the binary whose sha256 is above to run exactly that one (a rebuild may differ in its bytes;
the gate refuses an `OUT` that holds runs of another binary). `OUT=DIR scripts/quality/baseline.sh check v0.9.0` asks
that binary's `doctor` whether the gateway answers, without a model call.

That is `gate.py run --suite t10 --runs 1 --timeout-scale 3`, `--suite r6 --runs 2 --windows 16384,32768
--timeout-scale 5` and `--suite t11 --runs 1 --timeout-scale 5`, into `gate-baseline-v0.9.0/` (resumable: running it
again skips what is in `results.jsonl`). Fill the table from `summary.md`:

| suite | window | pass | tokens/solved | tool errors edit+write / other | mended | repeats | compactions |
|---|---|---|---|---|---|---|---|
| T10 (10 tasks) | listed | | | | | | |
| R6 (6 tasks x 2 runs) | 16,384 | | | | | | |
| R6 | 32,768 | | | | | | |
| t11 (9 tasks) | listed | | | | | | |

Expect from earlier binaries: T10 10/10 in about 5 steps a task with no compaction at the listed 131K window, so T10
can only show regressions; t11 and R6 at 16K are where gains show. t11-memory-auto and t11-memory-topic need a memory
that reaches a fresh session: at the head the second needs the model to call remember_project unprompted.
