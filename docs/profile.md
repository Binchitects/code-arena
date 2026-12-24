# Where a command's time goes

```
code-arena profile [-C FOLDER] -- COMMAND
code-arena profile --compare "COMMAND A" "COMMAND B" [--runs N]
```

The first runs a command under a profiler that is installed and lists the functions **of this project** the time went
to, the largest share first, each with its file and line:

```
Where the time went, by perf:
  41.3%  src/search.rs:212  walk
  17.0%  src/parse.rs:88  declarations
   9.8%  with no function of the project running
The whole recording: /home/you/.local/share/code-arena/profiles/…/perf.data
```

A share counts for the innermost function of the project that ran, with what it called outside the project (a library,
the system). cProfile keeps who called whom and not whole stacks, so there the share is an estimate where a library
function was called from several places, and part of what the program's imports took may be counted as outside. **For Go it is the function's own time alone**: what a function spent in the
standard library or in the runtime is in the line for the rest. At most 15 functions are listed; the rest are one line. The profiler's own file is kept and named, for its
own viewer; delete the `profiles` folder in the data folder when you need them no more.

The agent has the same as the tool `profile`. It is listed to the model and sent whole only when it asks for it. A
command it profiles is held to the permission rules of `run_shell` for that very command, and runs in the sandbox where
the session has one. A rule of its own (`profile(cargo bench*)`) is read part by part as one of `run_shell` is, a hook
that guards commands (`Bash`) guards it too, and it runs nothing as root. Your own `code-arena profile` runs as you type it, outside any sandbox and with no time limit.

## Which profiler

| Command | Profiler |
| --- | --- |
| `python …` | `py-spy` where it is installed, else Python's own `cProfile` (a script or `-m MODULE`, not `-c`) |
| `node FILE …` | Node's own `--cpu-prof` |
| `go test …` | Go's own `-cpuprofile`, read with `go tool pprof` |
| anything else | `perf`, on Linux |

**Nothing is installed for you**, and where none fits it says so. perf needs a program with symbols to name functions; a
release build without them gives it none.

Where the system does not let you use perf, it names the setting that stops it (`kernel.perf_event_paranoid`) and its
value now. It does not change it: that is yours to decide, for the whole machine.

## Is it faster?

`--compare A B` runs each command five times (`--runs`, 2 to 20; another number is refused), in turn, and says the time in the middle, the shortest
and the longest of each. **A difference that is no larger than the spread of the runs is called noise**, not a gain. It
is the time on the clock, with the start of the shell in it, so commands of a few milliseconds cannot be told apart. No
profiler is needed. When a run fails nothing is compared.

## Tested how

The readers are tested with recorded outputs of each profiler, and the runs with stand-in programs. By hand, cProfile and
Node's profiler were run for real on Linux. perf, py-spy and Go's were not.
