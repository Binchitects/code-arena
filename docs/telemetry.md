# Numbers sent to a collector of your own

Code Arena can send numbers about its turns to an OpenTelemetry collector. **It is off, and stays off until you name an
address in your own `settings.json`**:

```json
{ "telemetry.otlp": { "url": "http://localhost:4318" } }
```

It is read when Code Arena starts. A project's settings, an environment variable (the `OTEL_…` ones too) and your
organization's managed settings cannot turn it on; the last can hold it off, by having the key at all
(`"telemetry.otlp": {}`).

| Key | What it is |
|---|---|
| `url` | The collector's address for OTLP over HTTP. `/v1/metrics` is added when it is not there. It may name a variable, `"${NAME}"` |
| `headers` | What the collector asks for, such as a key. Name a variable, `"${NAME}"`, to keep it out of the file. With headers the address has to be https, or on this machine; one on this machine is reached past any proxy |

## What is sent

Sums, as OpenTelemetry metrics in JSON:

| Metric | Unit | With |
|---|---|---|
| `code_arena.turns` | turns | `model`, `outcome` (`ok`, `failed`, `stopped`, `other`) |
| `code_arena.turn.duration` | ms | `model` |
| `code_arena.tokens` | tokens | `model`, `type` (`input`, `cached_input`, `output`; the cached ones are among the input) |
| `code_arena.tool.calls` | calls | `tool`, `outcome` (`ok`, `error`) |
| `code_arena.tool.duration` | ms | `tool` |

With them go `service.name` (`code-arena`), `service.version` and `service.instance.id`, a random word made anew each
time the program starts. The connection itself shows the collector your computer's address and Code Arena's version, as
any request does.

- **A model's name** is sent as it is; one served from a file by the file's name alone.
- **A tool's name** is sent for Code Arena's own and Arena's. Every tool of another MCP server is `mcp`, since its name
  holds the one you gave the server; an app's tool with a name of another kind is `other`.

**Never sent**: prompts, answers, thinking, commands, paths, names of folders, projects, sessions or accounts, the text
of an error, costs.

## How it is sent

- The sums count from the start of the process (cumulative temporality). They are sent about five seconds after they
  changed, from a thread of their own: a turn only adds to them.
- A collector that is away costs a turn nothing and loses nothing while the program runs, since the next send has the
  same sums and more. It is tried again after 30 seconds, then twice as long each time, ten minutes at most, and only
  when there are new numbers. What is kept meanwhile is one number for each name, 500 of them; names past that are
  counted together as `other`.
- When the program ends, the last numbers get one second to go out, and none when the send before failed. Numbers of a
  program that is killed are lost.
- Each run of `-p` is a process, and so a series, of its own: add the series up rather than looking at the rate of one.
- A failure is a line in Code Arena's log, without the address. A redirect is not followed.
- JSON only: a collector that takes only gRPC or protobuf cannot be used. A benchmark run sends nothing.

It was tested against a stand-in for a collector, not a real one.
