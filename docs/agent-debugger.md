# A debugger for the agent: `debug_test`

Off by default. With `tools.debugger` on, the agent has one more listed tool, `debug_test`: a command, the lines to stop
at, expressions to show, and a question. A helper agent that has the debugger and nothing else steps through the program
and answers in 1,500 characters at most. The main agent never handles the debugger.

## Before you turn it on

- It costs tokens. A study of agents with debuggers reported 280,000 to 760,000 more tokens a task, with large hosted
  models. We have not measured it.
- It is not tested on local models.
- In a window under 32,000 tokens it is not offered, even when the setting is on.

## What it can debug

- Python, with debugpy: `python file.py`, `python -m module`, `pytest …`.
- A built program, with gdb 14 or later: `./target/debug/deps/tests-1a2b name`. Give the test's own binary, not the tool
  that builds it (`cargo test`, `ctest`).

The command is one program with its arguments: no pipes and no shell. Nothing is installed; `code-arena doctor` names the
debuggers it finds.

## What holds it

- It starts only in a folder you trust ([trust.md](trust.md)), as the window's debug sessions do.
- It asks as a command does, with the exact command, and asks each time: there is no "always" for it. A deny rule for
  `run_shell` refuses the command here too; a rule that allows one is written for `debug_test` itself. A hook written for
  `Bash` sees the command too.
- The debugger and the program run in the sandbox of the agent's commands. Where that sandbox lets no program trace
  another, the call says so and nothing runs.
- The helper may evaluate expressions that only look: names, members, items, arithmetic, comparisons, and `len`, `type`,
  `repr`, `str` and the like. Other calls and assignments are refused, as you were asked about the command alone. Reading
  a member can still run the program's own code (a Python property).
- One call has at most 40 stops, 30 seconds between two stops, 2 minutes of running and 15 minutes in all.
- The program and what it started are ended however the call ends. On Windows without a sandbox, only the debugger and
  the program are.
