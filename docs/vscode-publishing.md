# Publishing the VS Code extension

What is built, what is yours to do, and what to test first. CI builds nothing here for a registry and holds no token:
the GitHub release gets the `.vsix` files, and publishing them to a registry is the owner's alone.

## What ships

Nine packages of one extension, all of the release's version:

| File | For | The program inside |
|---|---|---|
| `code-arena-vscode-VERSION-linux-x64.vsix`, `-linux-arm64` | Linux with glibc | the static build |
| `code-arena-vscode-VERSION-alpine-x64.vsix`, `-alpine-arm64` | Alpine (musl) | the static build, the same file |
| `code-arena-vscode-VERSION-darwin-x64.vsix`, `-darwin-arm64` | macOS | the archive's `code-arena` |
| `code-arena-vscode-VERSION-win32-x64.vsix`, `-win32-arm64` | Windows | the archive's `code-arena.exe` |
| `code-arena-vscode-VERSION.vsix` | every other platform | none: it uses the `code-arena` installed on the machine |

A registry gives each editor the package for its platform, and the one without a platform where there is none for it
(<https://code.visualstudio.com/api/working-with-extensions/publishing-extension#platformspecific-extensions>). The
extension declares `extensionKind: ["workspace"]`, so in Remote SSH, WSL and dev containers it runs on the remote machine,
and VS Code puts the package for that machine's system there. It downloads nothing.

In a package with a program are, more than in the universal one, `extension/bin/code-arena` (`.exe`) and
`extension/bin/installed-by`, a file that says `vscode`. The program reads it to know that it is the extension's own
(`crates/ca-core/src/inside.rs`): its update command, `version` and `doctor` say that VS Code updates it; it looks for no
update; its log is in the data folder and not beside it; and it refuses to be made a menu entry, a start at login, a timer
or a PET that stays, since VS Code deletes its folder at an update.

The program that runs is `codeArena.cliPath`, else the one inside, else (in the universal package) the one on `PATH` or in
the folders the install scripts use. The extension declares the oldest driver it works with (`MIN_DRIVER_VERSION` in
`editors/vscode/src/program.ts`, 1.8.0, with a test); an older program is refused with the version found, the version needed
and the update command. The program inside always has the extension's own version, and the extension's is the release tag
(`release.yml` stops when `package.json`'s is not the tag's).

Build them (from the repository root; the page is built by `vite build --mode vscode`, which needs `npm ci` in `web/`):

```
sh scripts/vsix-all.sh dist dist            # all nine, from the release's archives in dist/
editors/vscode/scripts/build-vsix.sh --binary FILE --target linux-x64 --out one.vsix      # one, with a program of yours
editors/vscode/scripts/build-vsix.sh --out universal.vsix                                 # the one without a program
sh scripts/vsix-check.sh one.vsix linux-x64                                               # looks one through
```

`build-vsix.sh` and `vsix-check.sh` read the program's file (`scripts/vsix-program.js`): it must be for the target's system
and processor, static on Linux, signed for Apple silicon, and of the extension's version. `vsix-check.sh` also wants its
executable bit in the package, the marker beside it and no file that is no part of a package. The packages are
reproducible: file order, modes and time stamps are fixed (`SOURCE_DATE_EPOCH` or 2020-01-01), so a rebuild from the same
archives gives the same bytes. Make them on Linux or macOS: Windows loses the executable bit.

CI wiring: the `vsix` job of `release.yml` takes the archives the build jobs made, so the program in a package is the very
file of the archive, and runs `scripts/vsix-all.sh`. The packages go to the GitHub release, listed in SHA256SUMS and signed
with the rest; `scripts/release-complete.sh` wants all nine. `ci.yml` runs the extension's tests, `scripts/vsix-all-test.sh`
(the packaging checks, with made-up programs) and, on Linux, macOS and Windows, makes a package with a real program for the
runner's system, unpacks it and drives that program with `editors/vscode/test/smoke.js`. No secret is used by either, and
nothing is published to a registry.

## Names

- Publisher id: `binchitects` (in `package.json`). It must exist as a publisher on each registry, with the same id; if
  the id is taken or you want another, change `publisher` in `package.json` and rebuild.
- Extension id: `binchitects.binchitects-code-arena`. The `name` field is `binchitects-code-arena`, as `code-arena` is
  taken on the Marketplace. Up to 2.12 it was `binchitects.code-arena`: for VS Code that is another extension, so nobody
  who has it is updated to the new one. The new one, when it is installed beside it, says so, waits, and removes the old
  one by a button (`src/old-extension.ts`).
- Shown name: `displayName` in `package.json`, `Code Arena`. **The Marketplace wants this one to be unlike every other
  extension's too**
  (<https://code.visualstudio.com/api/references/extension-manifest>). If it is refused, change `displayName` (for example
  to "Code Arena by Binchitects"), and with it the test in `editors/vscode/test/program.test.js` that holds it, and make
  the packages again. Commands and views say "Code Arena" by themselves and need no change.
- The settings, commands and views are named `codeArena.*` as before.
- The package is marked `preview: true` (a Preview badge) until you decide otherwise.

## Open VSX (VS Code forks, VSCodium, and others)

1. Create an account at open-vsx.org (sign in with a GitHub account) and create an access token in your settings.
2. Sign the Eclipse Foundation publisher agreement from your Open VSX profile. Publishing is refused before that.
3. Create the namespace once: `npx ovsx create-namespace binchitects -p "$OVSX_PAT"`. To own it (a verified badge), claim it
   as the Open VSX pages describe.
4. Publish the nine packages. The token is an environment variable, never a file or an argument you commit:

```
export OVSX_PAT=...        # in your shell only
for f in code-arena-vscode-2.13.0*.vsix; do npx ovsx publish --packagePath "$f" --skip-duplicate -p "$OVSX_PAT"; done
```

## Visual Studio Marketplace

1. Create an Azure DevOps organization (any name), then a publisher with id `binchitects` at
   marketplace.visualstudio.com/manage.
2. Create a Personal Access Token in Azure DevOps: organization "All accessible organizations", scope Marketplace
   (Manage). Keep it in `VSCE_PAT` in your shell only.
3. Take the nine `.vsix` files of the GitHub release into an empty folder, check them against `SHA256SUMS`
   (`sha256sum --check --ignore-missing SHA256SUMS`), and publish them there. Each file says itself which platform it is for,
   so `--target` is not given (it is refused beside `--packagePath`):

```
export VSCE_PAT=...
for f in code-arena-vscode-2.13.0*.vsix; do npx @vscode/vsce publish --packagePath "$f" --skip-duplicate; done
```

   In PowerShell: `Get-ChildItem code-arena-vscode-2.13.0*.vsix | ForEach-Object { npx @vscode/vsce publish --packagePath $_.FullName --skip-duplicate }`

   When one fails, the same command again goes on with those that are not there yet. Publish all nine of a version: a
   platform whose own package is missing gets the universal one, which has no program.

The Marketplace refuses an SVG icon (the package uses `resources/icon.png`, 256 x 256, from `assets/icon/`) and
a README with SVG images. `vsix-check.sh` refuses the second, and a README picture that is not an https address: the
pictures are read from `docs/pictures/` on `main`, so push them before you publish.

The Marketplace scans every version for malware and secrets, also by running it in a virtual machine, before it is public
(<https://code.visualstudio.com/docs/configure/extensions/extension-runtime-security>). Packages with an unsigned program
have not been through that yet: allow some time for the first version, and look at the publisher page for a refusal. No
size limit is in those pages; if there is one, the publish command says so. The name of an extension that you delete stays
taken for good: unpublish instead.

## Terms to read again at publish time

Registry terms change. Read them when you publish, not from this file: the Visual Studio Marketplace publisher
agreement and its name/branding rules; the Open VSX publisher agreement and its terms of use; each registry's rules on
extensions that bring a native program; the licence of everything in the package (Code Arena is MIT, see `LICENSE.txt`
inside). The release's archives carry that licence and no list of the licences of the libraries built into the program, and
so do the packages. The extension collects no usage data, which the listing may state.

## Windows (preview)

The extension host starts the `code-arena.exe` inside the extension's folder (or the one of `codeArena.cliPath`; the
universal package takes the installed one) without a shell (a path with spaces is fine), hides its window, sends `quit` and
then kills it by its handle after 3 seconds; it uses no POSIX signal. The missing-program view of the universal package
types PowerShell's `irm ... | iex` in a PowerShell terminal (not run).

Windows does not let a running `.exe` be replaced or deleted. VS Code unpacks a new version into a folder of its own, marks
the old folder, and deletes it when it starts later, so an update meets no running program. The same version installed again
over a running one is refused by VS Code with words to restart it first. (Read in VS Code 1.151.1's own code; not tried on
Windows.)

What the program does on Windows is in `docs/editor-protocol.md`, section Windows (stdout and stdin guard, take-over by a
`.take` file, end by handle). What only CI proves: the `windows-2025` entry of the `vscode-extension` job builds a
debug program and runs `editors/vscode/test/smoke.js` on it; nothing else here has run on Windows, and the `.vsix` is
not tried in a real VS Code on Windows (do that before you publish; see below). Still open: Authenticode signing of the
program: SmartScreen and virus scanners know an unsigned `code-arena.exe` no better inside an extension than elsewhere.

## Tested in the real editor by itself

`make vscode-real` (after `cargo build -p ca-cli --no-default-features --target x86_64-unknown-linux-musl`) puts that program
into the `linux-x64` package, installs it in the VS Code of this machine and uses it with a stand-in model. No `code-arena`
is on the run's `PATH` or in its home. It opens no window, and it touches nothing of yours: the editor's home, data,
extensions and shared data are in one new folder that is removed afterwards. It runs on Linux and is skipped, with a
word, where no VS Code is. It last ran on VS Code 1.151.1. CI does not run it. Its
pictures are in `target/vscode-pictures`; the two in the README are from it (`docs/pictures/`). `OLD=FILE` names a package of
2.12 or before for the last point below; without it a copy of this one under the old name stands in.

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
11. The program that runs is the one in the extension's folder; it is made executable where the bit was lost; it writes
    nothing into that folder and leaves nothing that points there; and it ends with the editor.
12. With the old `binchitects.code-arena` beside it (installed first, as it comes about), one program runs and the old
    chat goes on; the button removes the old one; asked again before the reload it offers the reload and no error; and
    after Reload Window the new one works with the sessions of before. VS Code notes in its own log that both packages
    name the same views, commands and settings: the new one's stand (it comes first by its name), so nothing is shown
    twice.
13. A package made for Windows, which VS Code installs on Linux from its file all the same, starts nothing of its own.
    A machine with a Code Arena in `/usr/bin` gets that one; any other reads in the view that the package is another
    system's and which to install. (That view was seen here only with a package changed not to look in `/usr/bin`.)
14. The extensions' folder of the run has a space and a Persian letter in its name.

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
9. Remote: connect to a folder over Remote SSH (Linux), over WSL, in a dev container and in an Alpine one, with no Code Arena there: VS Code installs the package for that system, and the chat starts. Files edited are the remote's.
10. The universal package, on a machine with no Code Arena: the view says "not installed on this computer", **Open terminal** types the command and does not run it, and after installing **Check again** starts the chat. Install Code Arena 1.7.x and see the refusal with both versions and the update command.
11. On Windows and on macOS: the package with the program starts at once (macOS may ask, or refuse, an unsigned program); the chat, a change with its diff and Revert, in a folder inside a repository. Then install the next version while a chat is open, reload, and see that the new program runs and the old folder goes after VS Code is restarted.
12. On the oldest VS Code the package allows (1.96): the chat, and Show Last Answer's Edits.

## Known risks

- Antivirus and endpoint tools may flag or delay an unsigned native program that starts a shell and edits files, mostly
  on Windows and managed machines. If one takes the program out of the extension's folder, the view says to reinstall.
- A registry may refuse or take down an extension with a native program; have the GitHub release's `.vsix` files as the
  fallback install path.
- A home mounted `noexec` lets no program start from the extension's folder: the view says "permission denied", and
  `codeArena.cliPath` names one elsewhere.
- The universal package works with a program of another version: it must be 1.8.0 or newer (`MIN_DRIVER_VERSION`). Raise it
  when the extension starts to need a newer driver, and test that an older program is refused.
- Not yet run in a real VS Code on macOS or Windows, on Alpine or arm64, on a remote, on 1.96, or against a real model
  from the extension. Nothing has been published to a registry.
