# Code Arena from your own program

Two small clients that start the `code-arena` program on this machine, and give what a run does as typed events and how
it ended. Each is one file with nothing but the language's own library:

| | File | Needs |
| --- | --- | --- |
| TypeScript, JavaScript | [`typescript/code-arena.ts`](typescript/code-arena.ts) | Node 22.18 or later as it is; compiled, Node 20 or later |
| Python | [`python/code_arena.py`](python/code_arena.py) | Python 3.9 or later |

**Copy the file into your project.** They are in no package registry: a package of a like name there is not ours. Take
the file of the version you have installed, and the new one when you update. The other files in these folders are their
tests.

They read [the lines of `--output stream-json`](../docs/stream-json.md), which is the format to read from any other
language.

## TypeScript

```ts
import { Session, start } from "./code-arena.ts";

const run = start("Find out why the build is slow", { folder: "/work/shop", mode: "plan", maxSeconds: 600 });
for await (const event of run) {
  if (event.type === "text") process.stdout.write(event.text);
  if (event.type === "tool_start") console.error(event.name, event.subject);
}
const end = await run.end();
if (end.exitReason !== "completed") console.error(end.exitReason, end.result);

// One session over several runs.
const talk = new Session({ folder: "/work/shop", mode: "auto-edit" });
await talk.start("Add a test for the cart").end();
await talk.start("Now make it pass").end();
console.log(talk.id); // new Session({ folder: "/work/shop" }, id) goes on with it another day.
```

## Python

```python
import code_arena

with code_arena.start("Find out why the build is slow", folder="/work/shop", mode="plan", max_seconds=600) as run:
    for event in run:
        if isinstance(event, code_arena.Text):
            print(event.text, end="", flush=True)
    end = run.wait()
if not end.ok:
    print(end.exit_reason, end.result)

talk = code_arena.Session(folder="/work/shop", mode="auto-edit")
talk.start("Add a test for the cart").wait()
talk.start("Now make it pass").wait()
print(talk.id)  # code_arena.Session(id, folder="/work/shop") goes on with it another day.
```

## Good to know

- **The program** is the path you give (`program`), else the one the variable `CODE_ARENA_PROGRAM` names, else
  `code-arena` on `PATH`. Folders of `PATH` that are not absolute are passed over. On Windows it is an `.exe`, and never
  a batch file.
- **No shell.** The prompt goes through the standard input, and each option is an argument of its own, so what is in
  them is never a command. What the agent then does with a prompt is another matter: the words of a stranger in it are
  read as yours.
- **Nobody is there to ask.** A run does what its `mode` lets it do. What would ask is not run, the run ends with
  `needs_decision`, and the end lists those calls. Show one to a person, and give it as `allow_once` (`allowOnce`) with
  `resume` to let it run, once.
- **The end** has the program's [`exit_reason`](../docs/stream-json.md#how-a-run-ends) and its exit code. The clients add
  one reason of their own: `stopped`, where the run was stopped before it could say how it ended. One that crashed is an
  `error`, with what it last wrote to its standard error. A run that failed is
  an end too and not an exception. Exceptions are for a program that is not there, or does not start, or writes a later
  format than the file reads.
- **Stopping.** `stop()` asks the run to end, which ends the command it is running too, and after 10 seconds ends it
  by force. The session is kept and can be gone on with. On Windows Node cannot ask, and Python can only from a program
  with a console: there the run is ended at once, and a command it was running may go on.
- **Limits.** There is none unless you give one: `max_seconds`, `max_turns`, `max_cost`. `max_turns` does not go with
  `goal`, and `max_cost` needs the prices of your models ([costs.md](../docs/costs.md)).
- **What is new is passed over**: lines and fields of a later version that the file does not know. The end has the whole
  result line in `raw`.
- Leaving the loop over the events early does not stop the run. In Python, leaving the `with` block does.
- The events wait in memory until they are read.
- A session has one run at a time. Runs of different sessions may go side by side.

## Tests

```
python3 -m unittest discover -s sdk/python
node --test sdk/typescript/code-arena.test.ts
```

They have a stand-in for the program. `crates/ca-cli/tests/sdk_clients.rs` runs both clients with the program itself and
a scripted model. All of these run on Linux and macOS; on Windows the clients have not been tested.
