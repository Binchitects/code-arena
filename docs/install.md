# Installing Code Arena

The ways to install it that work today, with the exact commands. Package managers and their repositories are
[not published yet](#not-published-yet).

| Method | System | Install | Update | Remove |
|---|---|---|---|---|
| Install script | Linux, macOS | `curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh \| sh` | `code-arena update` | `code-arena uninstall`, then delete `~/.code-arena` (and the link `~/.local/bin/code-arena`) |
| Install script | Windows | `irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 \| iex` | `code-arena update` | `code-arena uninstall`, then delete `%LOCALAPPDATA%\Programs\code-arena` |
| .deb file | Debian, Ubuntu | `sudo apt install ./code-arena_VERSION_amd64.deb` (from the [releases page](https://github.com/Binchitects/code-arena/releases)) | install the newer file | `sudo apt remove code-arena` |
| .rpm file | Fedora, RHEL, openSUSE | `sudo dnf install ./code-arena-VERSION-1.x86_64.rpm` (from the [releases page](https://github.com/Binchitects/code-arena/releases)) | install the newer file | `sudo dnf remove code-arena` |
| cargo | any with Rust 1.89+ | `cargo install --git https://github.com/Binchitects/code-arena --locked ca-cli` | the same with `--force` | `cargo uninstall ca-cli` |
| Archive | any | download `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows), check it against `SHA256SUMS`, unpack, put the folder on PATH | `code-arena update` | delete the folder |

A `.deb` or `.rpm` installed by hand is not updated by `apt upgrade` or `dnf upgrade`: there is no repository to take
the newer one from. Download the newer file and install it the same way.

## In the menus and file managers

The app is in the applications (or Start) menu, `code-arena` is on PATH, and folders and files offer Code Arena. A
folder is opened to work in; a file is opened in its folder.

| Installed by | What it adds | Removed by |
|---|---|---|
| .deb, .rpm (apt, dnf) | For everyone: the menu entry, icons, "Open With" for folders and text files, an "Open in Code Arena" item in Dolphin and Nemo | removing the package |
| install.ps1, Scoop, Chocolatey | Start menu and desktop shortcuts, Explorer's item on folders, folder backgrounds and files (by `code-arena install`) | `code-arena uninstall` (Scoop and Chocolatey run it) |
| install.sh | Linux: the menu entry and file manager items; macOS: `Code Arena.app` in `~/Applications`; a link in `~/.local/bin` when that is on PATH | `code-arena uninstall`, then the link |
| winget, Homebrew | PATH only: run `code-arena install` yourself | `code-arena uninstall`, before removing the package |

`CODE_ARENA_NO_DESKTOP=1` keeps the install scripts out of the menus. What cannot be done:

- GNOME Files, Caja and Thunar have no system-wide menu item without another package. The .deb and .rpm offer Code
  Arena there under "Open With"; `code-arena install` adds the item for you alone.
- macOS's Finder gets no right-click item: `Code Arena.app` is only for starting it.
- On Windows 11 the Explorer item is under "Show more options".

An entry of your own that `code-arena install` made for an older copy hides the newer one's. On Linux the window
replaces it when it starts (with a package's entry there, it takes yours away), `code-arena doctor` names it, and
`code-arena install` writes it again. Entries Code Arena did not write are never touched.

## Not published yet

winget, Scoop, Chocolatey, Homebrew, the AUR, Nix, an apt repository and a dnf repository have recipes but nothing
published to them. Do not add an apt or dnf source for Code Arena now: its address does not exist, and a source that
does not answer makes `apt update` fail. If you added one by an earlier version of this page, remove it:

```sh
sudo rm -f /etc/apt/sources.list.d/code-arena.list /etc/apt/keyrings/code-arena.asc
```

```sh
sudo rm -f /etc/yum.repos.d/code-arena.repo
```

A recipe can still be tried by hand from a release's `code-arena-packaging-VERSION.tar.gz`. What the owner has to do
to publish each is in [packaging-owner-steps.md](packaging-owner-steps.md).

## Which build a package holds

The Linux packages (apt, dnf, .deb, .rpm, Homebrew) hold the build whose IDE opens its own window (glibc 2.35 or later:
Ubuntu 22.04, Debian 12, Fedora 36; a GPU driver). `code-arena ide --web` serves the IDE to a browser instead. For an
older system or musl, the install script and the `-static` archives have a build without the window.
On macOS and Windows every method holds the build that opens its own window. `cargo install` builds from
source: the IDE's page is not in it unless `web/` is built first (`npm ci && npm run build` in `web/`), so `code-arena ide`
without a built page opens the window only.

## Updates when a package manager installed it

A program a package manager owns is never replaced by Code Arena itself. `code-arena update` (and Update Now in the
IDE) refuses and names the manager's command, and `code-arena version` and `code-arena doctor` say how it was
installed (`code-arena --version` stays one line, the version, because the install scripts and editor extensions read it):

    $ code-arena version
    Code Arena 2.1.0 (MIT licence) https://github.com/Binchitects/code-arena
    installed by apt; update it with: sudo apt update && sudo apt install --only-upgrade code-arena

An install by the script, `cargo install` or an archive says so instead: `code-arena update` replaces the script's and the
archive's, after checking them against the release's `SHA256SUMS`. Code Arena tells a package from the program's path:
`/usr/bin` with `/usr/share/code-arena/installed-by` (written by the .deb, .rpm and AUR packages), Homebrew's `Cellar`
and prefixes, `/nix/store`, `\WinGet\Packages` and `\WinGet\Links`, `\scoop\apps`, `\chocolatey\lib`.

## What the checks are worth

The archives, the .deb and .rpm files and the manifests are listed in the release's `SHA256SUMS` (signed once the
release has a key: `SHA256SUMS.sig`). Each package manager checks what it fetches its own way: winget, Scoop,
Chocolatey, Homebrew, the AUR and Nix against the SHA-256 in the manifest; apt against the repository's signature;
dnf against the packages' and the repository's signatures. The manifests' hashes are the archives' own, put there by
`scripts/package-manifests.sh` from `SHA256SUMS`.
