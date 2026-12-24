# Checks: what counts, what to run, what the tests miss

A turn that changed code is checked when a check passed after the last change. This page says what that means, and the
commands around it. Everything here goes by the text of the code and of the commands: nothing is asked of a model, and no
gain in results was measured yet.

## The end of a turn

A command counts as a check when it is a test, a build, a lint or a type check of a tool Code Arena knows, the `check` or
`reproduce` of a step of the plan, your `verify.command`, or when it runs a program that was changed. It passed when it
ended with exit code 0 and that code was its own:

| Command | Counts as |
|---|---|
| `cargo test`, `cd web && npm test`, `CI=1 pytest -q 2>&1` | passed or failed |
| `cargo test \| tail`, `cargo test; echo done`, `cargo test \|\| true` | not known: the code is another command's |
| `set -o pipefail; cargo test \| tail`, `cargo test \|\| exit 1` | passed or failed |
| `if cargo test; then …`, a loop of checks | not known |
| `pytest --collect-only`, `cargo test -- --list`, a run that found no test (unless it built the code) | no check |
| a command left running in the background | not passed, until `command_output` says it ended with 0 |
| `ls`, `git status`, `cat test.py` | no check |

A `run_code` program counts when it imports a changed module, or runs a check with `check=True`.

At the end of a turn the model is sent back once when code changed and no check passed after it, and once when the last
check failed, with its failing lines. Then the turn ends, and you are told what still fails. A turn whose check passed gets
nothing added. Nothing is asked in plan mode, without a tool that runs commands, or where no command is known.

The command is found by the nearest project above the changed file: Cargo, npm, Go, pytest or unittest, .NET, Maven,
Gradle. `verify.command` in the settings replaces it; a project's own value counts only in a folder you trust. It is also
the check of `/best`, `/upgrade` and `/test-strength`.

## Which tests a change reaches

`code-arena tests --changed [-C FOLDER] [--since COMMIT] [--json]` prints the tests that what your branch changed reaches,
with what is not committed, and what to run first. At most ten files are given: tests that changed, a Rust file's own
tests, tests that use a changed name, tests that import the file, tests named after it. **It goes by name and may miss
dynamic use**, so the whole suite is always named too. The end of a turn says the same in one line.

`code-arena tests --list` lists the tests of the code index and runs nothing. `code-arena tests --run FILE::NAME` runs one:
exit code 0 passed, 1 failed, 2 it could not be told (a build that broke, a tool that is missing, no such test) or its
own mark left it out (`#[ignore]`, `skip`, `@Disabled`), so that nothing was tried. Both take `--json`, where `status` is
`passed`, `failed`, `error` or, new in 2.11, `skipped`; before, a skipped test was given as passed. Ctrl+C ends the test
with all it started. A single test cannot be run through an npm `test` script whose runner is not jest, vitest or
`node --test`.

A check in which every test was left out by its own mark proves nothing at the end of a turn, except that what compiles
(such as cargo's) was built. `code-arena flaky` says it of such a test instead of counting its runs. `go test` without
`-v` does not say that a test was skipped, so there it cannot be seen; jest and vitest say the same of a skipped test as
of a name that is not there, so one of them asked for alone reads `error`. What cargo, Node 22 and unittest write of a
skipped test was tried; what pytest, Go, .NET, Maven, Gradle, jest and vitest write is known from their documents only.

## Coverage of the changed lines

`code-arena coverage --changed [--min N] [--report FILE] [--since COMMIT] [--json]`, or `/coverage` in the terminal's and the
window's chat, prints what the tests do not run:

```
src/a.rs: 40-52, 61 not run
12 of 26 changed lines that can run were run (46%).
```

It runs the whole suite (ten minutes at most) with the project's own tool, when that is installed: `cargo llvm-cov`,
`pytest-cov`, `coverage`, `go test`, jest, vitest, `node --test`, coverlet. **Nothing is installed for you**: when the tool is
missing you are told how to get it. `--report` reads a report you made (LCOV, Cobertura XML, a Go cover profile, 256 MB at
most) and runs nothing. JaCoCo's own XML, which Maven and Gradle make, is not read.

The exit code is 1 when a test failed or fewer than `--min` percent of the changed lines were run, 2 when nothing could be
measured: the tool is missing, there is no git repository, the report cannot be read, has nothing in it, or names none of
the changed code. Where no code changed there is nothing to measure, and the code is 0. In the chat, Esc stops it in the terminal; in the window it runs beside the conversation, and what it found is said
when it ends. A command or a skill of yours named `coverage` goes on being yours there. In an editor over ACP, `/coverage` says what to run instead.

## Flaky tests

`code-arena flaky TEST [--runs 10]`, and the agent's tool `flaky_test`, run a test 2 to 50 times with the tests of its file,
then up to three times alone when it failed: `failed 3 of 10; passes alone`, with each distinct message. Where the first run does
not name the test it is run alone once before the rest, since its file passes without a test that is not there. When it fails
only then, it leans on the other tests of its file, and that is said. A run takes five
minutes at most and all of them ten. A flaky test is kept for the project in the data folder until as many runs pass, and
`/pr watch` says when a failed check is one. A run is never repeated to turn it green. A rule that refuses a command to
`run_shell` refuses it here too, also where the test is given by its name: the rules, your hooks for commands and the question
are about the commands that run. The exit code is 0 when the test never failed, 1 when it did, and 2 when it could not be
run or there is no such test. Each call is asked about, and nothing is run as root.

## Proof of a fix

A step of the plan may hold `reproduce`, a command that shows the fault. The plan and the end of the turn say how it went
before and after ([plans.md](plans.md)). When it still fails after the change, the model is told to check whether the test
itself is wrong.

## The last passing state

See [undo.md](undo.md#the-last-passing-state).

## Clearing old results earlier

`agent.clearAt` (percent, 85) says how far a turn's older tool results are cleared before anything is summarized. Lower,
they are also cleared as soon as a request is over that share. The newest three results and a quarter of the window
always stay, which bounds what a low value can do: there is no setting for that.
