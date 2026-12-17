# Publishing the VS Code extension

What is built, what is yours to do, and what to test first. CI builds nothing here for a registry and holds no token:
the GitHub release gets the `.vsix` files and nothing else is published by a script.

## What ships

One `.vsix` per VS Code platform, each with that platform's `code-arena` program inside (no download at first run):

| VS Code target | program inside | notes |
|---|---|---|
| `linux-x64` | the static (musl, `--no-default-features`) release build, rid `linux-x64-static` | runs on any distribution |
| `linux-arm64` | rid `linux-arm64-static` | same |
| `darwin-x64` | the release build of rid `osx-x64` | not signed or notarized |
| `darwin-arm64` | the release build of rid `osx-arm64` | not signed or notarized |
| `win32-x64` | `code-arena.exe` from the release package of rid `win-x64` (a `.zip`) | preview; not signed (Authenticode) |
| `win32-arm64` | `code-arena.exe` from rid `win-arm64` | preview; the same |

Not shipped: `linux-armhf`, `alpine-*`, `web`. `build-vsix.sh` refuses those
names unless `--allow-any-target` is given (for tests).

The extension version must equal the program's version and the release tag without the `v`. Run by hand,
`build-vsix.sh` runs the bundled program with `--version` and refuses a mismatch (`--no-version-check` skips that, for
test dummies). In the release the program is not run (a macOS or arm64 program cannot run on the build machine):
`vsix-all.sh` takes it from the package named `code-arena-<package.json's version>-<rid>.tar.gz`, and `release.yml`
stops when `package.json`'s or `Cargo.toml`'s version is not the tag's. So a version bump touches `editors/vscode/package.json` together with the crates (see the bump steps in the release checklist).

Build one (from the repository root; the page is built by `vite build --mode vscode`, which needs `npm ci` in `web/`):

```
editors/vscode/scripts/build-vsix.sh --binary dist/.../code-arena --target linux-x64 --out dist/code-arena-vscode-1.7.0-linux-x64.vsix
```

The package is reproducible: file order, modes and time stamps are fixed (`SOURCE_DATE_EPOCH` or 2020-01-01), and the
program is stored with mode 755 (`unzip -Z file.vsix | grep bin/`). The extension also restores the execute bit once
at start-up if an unzip tool dropped it, and says so in words when it cannot.

CI wiring: `release.yml` has a separate `vsix` job. It checks that `editors/vscode/package.json`'s version is the tag,
downloads the `package-*` artifacts of the build job, builds the page once, and runs `scripts/vsix-all.sh`, which turns
each platform's release package into `code-arena-vscode-VERSION-TARGET.vsix`. The files go up as the `vsix-all`
artifact and from there to the GitHub release (listed in SHA256SUMS and signed with the rest). `ci.yml` runs the
extension's `tsc` build, `node --test editors/vscode/test/*.test.js`, `scripts/vsix-check.sh`, `scripts/vsix-all-test.sh`
and `node editors/vscode/test/smoke.js` against a debug build. No secret is used by either, and nothing is published
to a registry.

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
4. Publish each target. The token is an environment variable, never a file or an argument you commit:

```
export OVSX_PAT=...        # in your shell only
for t in linux-x64 linux-arm64 darwin-x64 darwin-arm64; do
  npx ovsx publish --packagePath code-arena-vscode-1.7.0-$t.vsix -p "$OVSX_PAT"
done
```

## Visual Studio Marketplace

1. Create an Azure DevOps organization (any name), then a publisher with id `binchitects` at
   marketplace.visualstudio.com/manage.
2. Create a Personal Access Token in Azure DevOps: organization "All accessible organizations", scope Marketplace
   (Manage). Keep it in `VSCE_PAT` in your shell only.
3. Publish each target (the package already carries its target platform):

```
export VSCE_PAT=...
for t in linux-x64 linux-arm64 darwin-x64 darwin-arm64; do
  npx @vscode/vsce publish --packagePath code-arena-vscode-1.7.0-$t.vsix
done
```

The Marketplace refuses an SVG icon (the package uses `resources/icon.png`, 256 x 256, from `assets/icon/`) and
a README with SVG images. Both are fine today.

## Terms to read again at publish time

Registry terms change. Read them when you publish, not from this file: the Visual Studio Marketplace publisher
agreement and its name/branding rules; the Open VSX publisher agreement and its terms of use; each registry's rules on
bundled native binaries and on extensions that run another program; the licence of everything in the package (the
program is MIT, see `LICENSE.txt` inside). The extension collects no usage data, which the listing may state.

## Windows (preview)

`win32-x64` and `win32-arm64` are built by `vsix-all.sh` from the `.zip` release packages (extracted with `unzip`) and
carry `bin/win32-<arch>/code-arena.exe`. `build-vsix.sh` runs the program for `--version` only where it can run (a
Windows shell; `win32-arm64` only on arm64 Windows) and says so when it skips the check. The extension host starts the
`.exe` without a shell (a path with spaces is fine), hides its window, sends `quit` and then kills it by its handle after
3 seconds; it uses no POSIX signal and does not chmod on Windows.

What the program does on Windows is in `docs/editor-protocol.md`, section Windows (stdout and stdin guard, take-over by a
`.take` file, end by handle). What only CI proves: the `windows-2025` entry of the `vscode-extension` job builds a
debug program and runs `editors/vscode/test/smoke.js` on it; nothing else here has run on Windows, and the `.vsix` is
not tried in a real VS Code on Windows (do that before you publish; see below). Still open:

1. Authenticode signing, or a plan for SmartScreen and antivirus warnings.
2. `win32-arm64` is built on `windows-11-arm` in the release but has no CI run of the smoke test.

## Test in a real VS Code before publishing

Nothing here has run in a real VS Code yet; only a fake of its API and the real program through the host core
(`test/smoke.js`). Install the `.vsix` for your machine (`code --install-extension file.vsix`) and check:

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
14. Remote: connect to a folder over Remote SSH (Linux) and over WSL; the extension installs in the remote with the remote's platform package (install the matching `.vsix` there if the Marketplace does not offer it), the chat works, and files edited are the remote's.
15. Uninstall and install again from the `.vsix`: the program is executable (no "could not make executable" warning), and on macOS record what Gatekeeper shows on first start (below).

## Known risks

- macOS Gatekeeper: the bundled program is not signed or notarized. A file that came through a browser download or
  a copy with the quarantine flag may be refused at first start ("cannot be opened because the developer cannot be verified");
  the extension then shows the program as failed to start. A workaround for a user: `xattr -d com.apple.quarantine <extension folder>/bin/darwin-*/code-arena`
  (the folder is under `~/.vscode/extensions/binchitects.code-arena-<version>-darwin-<arch>/`). An extension installed
  by the Marketplace usually carries no quarantine flag, but test it. Signing and notarizing needs an Apple developer account (yours).
- Antivirus and endpoint tools may flag or delay an unsigned native program that starts a shell and edits files, mostly
  on Windows (not shipped) and managed machines. Report false positives to the vendor.
- A registry may refuse or take down an extension that bundles a program; have the GitHub release `.vsix` files as the fallback install path.
- Remote windows: the extension runs where the folder is, so a Remote SSH host needs the package for its own platform (a Linux host on armv7 or musl-less 32-bit is not covered).
- The extension and the program must be the same version; an update of one without the other is refused by the program's hello.
- Not yet run in a real VS Code, on macOS, or against a real model from the extension (see the checklist).
