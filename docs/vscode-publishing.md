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
editors/vscode/scripts/build-vsix.sh --out dist/code-arena-vscode-2.0.0.vsix
sh scripts/vsix-check.sh dist/code-arena-vscode-2.0.0.vsix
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
npx ovsx publish --packagePath code-arena-vscode-2.0.0.vsix -p "$OVSX_PAT"
```

## Visual Studio Marketplace

1. Create an Azure DevOps organization (any name), then a publisher with id `binchitects` at
   marketplace.visualstudio.com/manage.
2. Create a Personal Access Token in Azure DevOps: organization "All accessible organizations", scope Marketplace
   (Manage). Keep it in `VSCE_PAT` in your shell only.
3. Publish the one package (it is universal; there is no target):

```
export VSCE_PAT=...
npx @vscode/vsce publish --packagePath code-arena-vscode-2.0.0.vsix
```

The Marketplace refuses an SVG icon (the package uses `resources/icon.png`, 256 x 256, from `assets/icon/`) and
a README with SVG images. Both are fine today.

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

## Test in a real VS Code before publishing

Nothing here has run in a real VS Code yet; only a fake of its API and the real program through the host core
(`test/smoke.js`). Install Code Arena on the machine, install the `.vsix` (`code --install-extension file.vsix`) and check:

1. The Code Arena icon appears in the activity bar; opening it shows the chat page with no console errors (Help, Toggle Developer Tools) and the status is not "refused".
2. With no folder open the chat says to open a folder; opening one starts the program (status bar item "Code Arena", log shows ready).
3. A chat message gets an answer from a model that is set up in Code Arena; the answer streams and stops.
4. Dark, light and high-contrast themes: the chat page reads correctly in each.
5. Ask for an edit to a file: the change shows in the chat with an Open diff action, and it opens as a VS Code diff with the right before and after.
6. Revert from the chat takes the change back, asks first, and the file on disk is as before; reverting a file edited since says so rather than overwriting.
7. A file that is open and unsaved in the editor is named as such to the model (ask "what is in the file I have open?").
8. Select text, run Add Selection to Chat (context menu and palette): it is inserted into the composer with file and lines; Add File to Chat does the same for the file.
9. The context note: with a file and selection active, ask "what am I looking at?" and the answer matches; switch files and ask again.
10. Problems: introduce an error in a file, ask about it; the model sees the message with the right line.
11. Restart (command palette) restarts the program and the chat state returns; Show Log opens a log with no keys or chat text in it.
12. Kill the `code-arena ide` process from a terminal: the status shows reconnecting and the program comes back within about 30 s; open a second window on the same session: the first shows the take-over words and does not restart by itself.
13. MCP provider: turn `codeArena.registerMcpServers` on (VS Code 1.101 or later), accept the prompt, and see "Code Arena (Farzan)" servers in the MCP servers list with their tools; turn it off and they go. The key is not in settings.json, the log, or the user data folder (search it).
14. Remote: connect to a folder over Remote SSH (Linux), over WSL and in a dev container with no Code Arena on the remote: the view says "not installed on the SSH host" (or "in WSL", "in the container"), **Open terminal** types the command in the remote's terminal and does not run it, and after installing there **Check again** starts the chat. Files edited are the remote's.
15. A VS Code started from a desktop launcher (no shell `PATH`) with Code Arena in `~/.code-arena/bin` finds it. Install Code Arena 1.7.x (older than 1.8.0) and see the refusal with both versions and the update command. Uninstall and install again from the `.vsix`.
16. On Windows: the missing-program view types the PowerShell command in a PowerShell terminal.

## Known risks

- Antivirus and endpoint tools may flag or delay an unsigned native program that starts a shell and edits files, mostly
  on Windows and managed machines. That concerns the installed program; the package holds none.
- A registry may refuse or take down an extension that runs a program it does not carry; have the GitHub release `.vsix`
  as the fallback install path.
- The extension and the program are no longer the same version by construction: the program must be 1.8.0 or newer
  (`MIN_DRIVER_VERSION`). Raise it when the extension starts to need a newer driver, and test that an older program is refused.
- Not yet run in a real VS Code, on macOS, or against a real model from the extension (see the checklist).
