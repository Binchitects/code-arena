# Publishing the VS Code extension

What is built, what is yours to do, and what to test first. CI builds nothing here for a registry and holds no token:
the GitHub release gets the `.vsix` files and nothing else is published by a script.

## What ships

One universal `.vsix`, `code-arena-vscode-VERSION.vsix`, for every VS Code platform. It carries **no program**: the
extension is only a view over the `code-arena` installed on the machine where the folder is, run headless
(`code-arena ide --stdio --client vscode`). There is no `bin/`, no per-platform build and no `TargetPlatform` in the
package; `scripts/vsix-check.sh` refuses a package that has any of them. The extension declares `extensionKind:
["workspace"]`, so in Remote SSH, WSL and dev containers it runs on the remote machine and finds the program there:
Code Arena must be installed on that machine (`curl ... | sh` from the README's Install section; PowerShell's `irm ...
| iex` on Windows). It never searches its own folder for a program and downloads nothing.

The program is found by `codeArena.cliPath`, then `PATH`, then the folders the install scripts use (`~/.code-arena/bin`,
`%LOCALAPPDATA%\Programs\code-arena`, `CODE_ARENA_INSTALL_DIR`, `~/.local/bin`, `~/.cargo/bin`, `/usr/local/bin`,
`/opt/homebrew/bin`). The extension declares the oldest driver it works with (`MIN_DRIVER_VERSION` in
`editors/vscode/src/program.ts`, 1.8.0, with a test); an older program is refused with the version found, the version
needed and the update command. The build no longer checks that the program's version equals the extension's: there is
no program to check, and a newer program keeps working through the hello exchange. The extension's own version still
equals the release tag (`release.yml` stops when `package.json`'s is not the tag's).

Build it (from the repository root; the page is built by `vite build --mode vscode`, which needs `npm ci` in `web/`):

```
editors/vscode/scripts/build-vsix.sh --out dist/code-arena-vscode-2.12.1.vsix
sh scripts/vsix-check.sh dist/code-arena-vscode-2.12.1.vsix
```

`build-vsix.sh` refuses `--binary`, `--target`, `--allow-any-target` and `--no-version-check` (exit 2): they belonged to the
per-platform packages. The package is reproducible: file order, modes and time stamps are fixed (`SOURCE_DATE_EPOCH` or
2020-01-01), so a rebuild gives the same bytes.

CI wiring: `release.yml` has a separate `vsix` job that needs no other job. It checks that
`editors/vscode/package.json`'s version is the tag, builds the page, runs `build-vsix.sh` and `vsix-check.sh`, and uploads
the one `.vsix` as the `vsix-universal` artifact, from where it goes to the GitHub release (listed in SHA256SUMS and
signed with the rest). `ci.yml` runs the extension's `tsc` build, `node --test editors/vscode/test/*.test.js`,
`scripts/vsix-all-test.sh` (the packaging checks) and `node editors/vscode/test/smoke.js` against a debug build. No
secret is used by either, and nothing is published to a registry.

## Names

- Publisher id: `binchitects` (in `package.json`). It must exist as a publisher on each registry, with the same id; if
  the id is taken or you want another, change `publisher` in `package.json` and rebuild.
- Extension id: `binchitects.code-arena`. The `name` field is `code-arena`.
- The package is marked `preview: true` (a Preview badge) until you decide otherwise.

## Open VSX (VS Code forks, VSCodium, and others)

1. Create an account at open-vsx.org (sign in with a GitHub account) and create an access token in your settings.
2. Sign the Eclipse Foundation publisher agreement from your Open VSX profile. Publishing is refused before that.
3. Create the namespace once: `npx ovsx create-namespace binchitects -p "$OVSX_PAT"`. To own it (a verified badge), claim it
   as the Open VSX pages describe.
4. Publish the one package. The token is an environment variable, never a file or an argument you commit:

```
export OVSX_PAT=...        # in your shell only
npx ovsx publish --packagePath code-arena-vscode-2.12.1.vsix -p "$OVSX_PAT"
```

## Visual Studio Marketplace

1. Create an Azure DevOps organization (any name), then a publisher with id `binchitects` at
   marketplace.visualstudio.com/manage.
2. Create a Personal Access Token in Azure DevOps: organization "All accessible organizations", scope Marketplace
   (Manage). Keep it in `VSCE_PAT` in your shell only.
3. Publish the one package (it is universal; there is no target):

```
export VSCE_PAT=...
npx @vscode/vsce publish --packagePath code-arena-vscode-2.12.1.vsix
```

The Marketplace refuses an SVG icon (the package uses `resources/icon.png`, 256 x 256, from `assets/icon/`) and
a README with SVG images. `vsix-check.sh` refuses the second, and a README picture that is not an https address: the
pictures are read from `docs/pictures/` on `main`, so push them before you publish.

## Terms to read again at publish time

Registry terms change. Read them when you publish, not from this file: the Visual Studio Marketplace publisher
agreement and its name/branding rules; the Open VSX publisher agreement and its terms of use; each registry's rules on
extensions that run another program installed on the machine; the licence of everything in the package (the
program is MIT, see `LICENSE.txt` inside; the package holds no program). The extension collects no usage data, which the listing may state.

## Windows (preview)

The package is the same on Windows. The extension host starts the installed `code-arena.exe` (found on `PATH`, in
`%LOCALAPPDATA%\Programs\code-arena` where `install.ps1` puts it, or by `codeArena.cliPath`) without a shell (a path with
spaces is fine), hides its window, sends `quit` and then kills it by its handle after 3 seconds; it uses no POSIX signal.
The missing-program view types PowerShell's `irm ... | iex` in a PowerShell terminal (not run).

What the program does on Windows is in `docs/editor-protocol.md`, section Windows (stdout and stdin guard, take-over by a
`.take` file, end by handle). What only CI proves: the `windows-2025` entry of the `vscode-extension` job builds a
debug program and runs `editors/vscode/test/smoke.js` on it; nothing else here has run on Windows, and the `.vsix` is
not tried in a real VS Code on Windows (do that before you publish; see below). Still open: Authenticode signing of the
program (the extension has none to sign).

## Tested in the real editor by itself

`make vscode-real` (after `cargo build -p ca-cli`) installs the package in the VS Code of this machine and uses it with
the real program and a stand-in model. It opens no window, and it touches nothing of yours: the editor's home, data,
extensions and shared data are in one new folder that is removed afterwards. It runs on Linux and is skipped, with a
word, where no VS Code is. It last ran on VS Code 1.151.1. CI does not run it. Its
pictures are in `target/vscode-pictures`; the two in the README are from it (`docs/pictures/`).

It proves these:

1. The package installs, activates, and registers every command it names.
2. The chat page loads with no error in its console, and takes the colours of a dark, a light and a high contrast theme.
3. A message is answered. A question shows as a badge, in the status bar and, with the chat hidden, as a message.
4. In a folder inside a repository, a change opens as a diff of the right file with the right text on both sides, and
   the last answer's edits open in one editor.
5. Revert asks first, leaves a file with unsaved text alone, and otherwise puts the file back.
6. A problem has both quick fixes; Fix changes the file after Allow; Explain asks for no change.
7. Review Changes puts its finding on the right line of the Problems list, and Dismiss takes it out.
8. Restart brings a working chat back.
9. Edit in Place opens the file beside what it would be, with its three buttons; Reject changes nothing; Accept is one
   edit that is not saved and that Undo takes back.
10. With no folder, and with a program that is not there, the view says so.

## To do by hand before publishing

Install the `.vsix` (`code --install-extension file.vsix`) and check what the test above does not:

1. A chat message gets an answer from a real model that is set up in Code Arena; the answer streams and stops.
2. Look at the chat in each theme: the test sees that the colours change, not that they read well.
3. Add Selection to Chat and Add File to Chat, from the menus.
4. With a file and a selection active, ask "what am I looking at?"; switch files and ask again.
5. Introduce an error in a file whose language has an extension (TypeScript, Rust): the lightbulb has Fix and Explain.
6. Show Log opens a log with no keys or chat text in it.
7. Kill the `code-arena ide` process from a terminal: the status shows reconnecting and the program comes back within about 30 s; open a second window on the same session: the first shows the take-over words and does not restart by itself.
8. MCP provider: turn `codeArena.registerMcpServers` on (VS Code 1.101 or later), accept the prompt, and see "Code Arena (Farzan)" servers in the MCP servers list with their tools; turn it off and they go. The key is not in settings.json, the log, or the user data folder (search it).
9. Remote: connect to a folder over Remote SSH (Linux), over WSL and in a dev container with no Code Arena on the remote: the view says "not installed on the SSH host" (or "in WSL", "in the container"), **Open terminal** types the command in the remote's terminal and does not run it, and after installing there **Check again** starts the chat. Files edited are the remote's.
10. A VS Code started from a desktop launcher (no shell `PATH`) with Code Arena in `~/.code-arena/bin` finds it. Install Code Arena 1.7.x (older than 1.8.0) and see the refusal with both versions and the update command. Uninstall and install again from the `.vsix`.
11. On Windows and on macOS: the chat, a change with its diff and Revert, in a folder inside a repository. On Windows the missing-program view types the PowerShell command in a PowerShell terminal.
12. On the oldest VS Code the package allows (1.96): the chat, and Show Last Answer's Edits.

## Known risks

- Antivirus and endpoint tools may flag or delay an unsigned native program that starts a shell and edits files, mostly
  on Windows and managed machines. That concerns the installed program; the package holds none.
- A registry may refuse or take down an extension that runs a program it does not carry; have the GitHub release `.vsix`
  as the fallback install path.
- The extension and the program are no longer the same version by construction: the program must be 1.8.0 or newer
  (`MIN_DRIVER_VERSION`). Raise it when the extension starts to need a newer driver, and test that an older program is refused.
- Not yet run in a real VS Code on macOS or Windows, on a remote, on 1.96, or against a real model from the extension.
