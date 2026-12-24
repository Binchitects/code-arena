# Do the tests notice the change? `/test-strength`

Tests that pass say little when they would pass without the change too. `code-arena test-strength [--base REF]`, or
`/test-strength` in the terminal's chat, finds out. No model is asked, and nothing is installed. It runs only when you ask.

## The change taken back

In a git worktree ([worktrees.md](worktrees.md)) the project's check (your
`verify.command`, or else the one its files call for) runs once with your change in place. Then the part of
the change that is not a test is taken back, the tests stay as they are now, and the check runs again.

| It says | Exit code | It means |
|---|---|---|
| The tests notice the change | 0 | Something failed without it. The tests that did are named where the output names them |
| The tests do not notice the change | 1 | Everything still passes without it |
| Cannot tell | 5 | See below |

Exit code 5 is also given when it could not begin at all, as with no git repository or a `REF` that is not there. So 1 always means that the tests were run and did not notice.

*Cannot tell* is said when the check fails with the change in place, when only tests or text for people (`.md` and the
like) changed, when there is no check that
is known, and **when the build fails without the change**. The last is common: a test that calls a new function cannot be
built without it. That says nothing about what the test looks at, so it is not counted as noticed.

The change is what is not committed yet, new files included. With `--base REF` it is all that this branch has added since
it left `REF`, committed or not.

What is a test is decided by the file's path and name (`tests/`, `_test.go`, `.test.ts`, `test_*.py` and the like). What
only tests read stays with them (`testdata/`, `fixtures/`, snapshots, `conftest.py`). Two kinds of file are left as they are, and named:

- Manifests and lock files, since the tests are built with them.
- A Rust file whose tests cannot be told from its code. They can be when they are one `#[cfg(test)] mod … { }` at the
  end of the file; then only the code above goes back.

A Python package that your environment has installed from this folder (`pip install -e .`) is imported from the folder, not
from the worktree. Its tests then pass with and without the change, and the answer is wrong. Tests that find the package
by the folder they run in are not affected.

## Small faults in the changed lines

When `cargo-mutants`, `mutmut` (2.x) or Stryker is installed, you are asked whether it should put small faults into the
changed lines, and see which of them no test notices. Each that survived is a line:

```
cargo-mutants: 1 fault that no test noticed:
  src/lib.rs:12:5: replace total -> u64 with 0
```

It is given 10 minutes (`--minutes N`), and says when it did not get through. `--mutants` runs it without the question;
where nobody can answer it runs only then, and says so when none of the tools is installed. `mutmut` 3 cannot be held to changed lines, so it is not run. A fault that
survives is a place to look at, not always a missing test: some faults change nothing that anyone could see.

These three were written against the tools' documents from memory, and tested with stand-ins only. A test that uses the
real cargo-mutants is there (`crates/ca-cli/tests/real_tools.rs`) and has not run yet: it needs the tool installed.

## Flags

| | |
|---|---|
| `--base REF` | What this branch adds since it left `REF` |
| `--mutants` | Also the second part, without a question |
| `--minutes N` | How long the second part may take, 1 to 600 (10) |

The check runs under your permission rules and in the sandbox. Your folder is not touched, and the worktree is removed at
the end. In the window's chat, the page and an editor the command answers with where to run it.
