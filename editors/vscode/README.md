# Code Arena for VS Code

Code Arena's chat in the VS Code side bar. The extension is a thin client: it starts the `code-arena` program in your
workspace folder and shows its chat page in a view. Your files, models and sessions stay with that program.

## Install

From a `.vsix` file (one per platform, attached to each release of Code Arena):

```
code --install-extension code-arena-vscode-<version>-<platform>.vsix
```

Platforms: `linux-x64`, `linux-arm64`, `darwin-x64` (Intel Mac), `darwin-arm64` (Apple silicon), and `win32-x64` and `win32-arm64` (Windows, a preview: the program's guard that keeps
its output clean for the editor is proven only by the tests CI runs on Windows, not by hand). The Linux packages carry a static program, so they run on any distribution. The program inside is the
same version as the extension. On a remote window (SSH, WSL, container) install the package for the remote's platform;
the extension runs where the folder is.

What needs signing in: the extension itself needs nothing. The chat uses the models and sign-ins you set up in Code
Arena (the same settings as in the terminal or the web page); until you do, the chat tells you what is missing.
Farzan's tools need your Arena key (see `codeArena.registerMcpServers`, off by default).

macOS: the bundled program is not signed or notarized yet, so Gatekeeper may stop it the first time. See
`docs/vscode-publishing.md` in the repository for the workaround.

## Use

1. Open a folder.
2. Pick the Code Arena icon in the activity bar. The chat opens and the program starts.

The extension bundles a `code-arena` program for its platform. To use another one, set `codeArena.cliPath`.
No usage data is collected by the extension.

## Commands

- **Code Arena: Open Chat** shows the chat view.
- **Code Arena: Restart** stops the program and starts it again.
- **Code Arena: Show Log** opens the log. It holds status lines and the program's messages on stderr; keys and
  chat text are never written to it.

## Settings

- `codeArena.cliPath`: path to the `code-arena` program. Empty uses the bundled one. Machine scope.
- `codeArena.startOnOpen`: start when the extension loads (default). When off, it starts when the chat view is first
  shown or when you run **Code Arena: Restart**.
- `codeArena.logDriverOutput`: write the program's own error output to the log, with keys masked (default off; for problem reports).

- `codeArena.registerMcpServers`: offer Farzan's tools (Arena's tools and Core Intel's tools, as far as your Code Arena settings and sign-in enable them) to this editor's own agent and to other extensions that use MCP servers (default off; machine scope). **Read this before turning it on:** the agent then receives your Arena key and sends what those tools return to whatever model it uses, which is not the model chosen in Code Arena. When off, nothing is registered and the program is not asked. The key is held in memory only, passed to the editor when a server starts, and never written to settings, state or the log. This needs a VS Code that has the MCP server provider API (1.101 or later); on an older one the setting does nothing and the log says so. **Code Arena: Refresh Farzan Tool Servers** asks again.

The extension needs a trusted workspace and runs where the folder is (it is not offered for virtual workspaces). If Code Arena refuses the connection, the reason is shown and nothing restarts by itself; run **Code Arena: Restart** after fixing it.

## How it works

The extension runs `code-arena ide --stdio --client vscode` and exchanges one JSON line each way over its
stdin and stdout. It first asks the program for its version (`code-arena --version`) and sends that back in its hello,
so a bundled program always matches. The program sends a sign of life every 5 seconds; after 15 seconds of silence the
extension restarts it, waiting 1 s, 2 s, 4 s, up to 30 s between tries. The protocol is described in
`docs/editor-protocol.md` of the Code Arena repository.

## Build

```
make vsix                                         # without a bundled program, for testing
editors/vscode/scripts/build-vsix.sh --binary path/to/code-arena --target linux-x64
```

The script builds the page with `vite build --mode vscode`, compiles the extension, and zips the `.vsix` with `zip`.
