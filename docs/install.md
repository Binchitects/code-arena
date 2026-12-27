# Installing Code Arena

The ways to install it that work today, with the exact commands. Every release from 2.1.0 on stays installable from the
apt and dnf repositories, from Homebrew and from Scoop.

| Method | System | Install | Update | Remove |
|---|---|---|---|---|
| Install script | Linux, macOS | `curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh \| sh` | `code-arena update` | `code-arena uninstall`, then delete `~/.code-arena` (and the link `~/.local/bin/code-arena`) |
| Install script | Windows | `irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 \| iex` | `code-arena update` | `code-arena uninstall`, then delete `%LOCALAPPDATA%\Programs\code-arena` |
| apt | Debian, Ubuntu (amd64, arm64) | see [apt](#apt-debian-ubuntu) | `sudo apt update && sudo apt install --only-upgrade code-arena` | `sudo apt remove code-arena` |
| dnf | Fedora, RHEL family (x86_64, aarch64) | see [dnf](#dnf-fedora-rhel) | `sudo dnf upgrade code-arena` | `sudo dnf remove code-arena` |
| Homebrew | macOS, Linux | see [Homebrew](#homebrew-macos-linux) | `brew update && brew upgrade code-arena` | `brew uninstall code-arena` |
| Scoop | Windows | see [Scoop](#scoop-windows) | `scoop update; scoop update code-arena` | `scoop uninstall code-arena` |
| .deb file | Debian, Ubuntu | `sudo apt install ./code-arena_VERSION_amd64.deb` (from the [releases page](https://github.com/Binchitects/code-arena/releases)) | install the newer file | `sudo apt remove code-arena` |
| .rpm file | Fedora, RHEL, openSUSE | `sudo dnf install ./code-arena-VERSION-1.x86_64.rpm` (from the [releases page](https://github.com/Binchitects/code-arena/releases)) | install the newer file | `sudo dnf remove code-arena` |
| cargo | any with Rust 1.89+ | `cargo install --git https://github.com/Binchitects/code-arena --locked ca-cli` | the same with `--force` | `cargo uninstall ca-cli` |
| Archive | any | download `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows), check it against `SHA256SUMS`, unpack, put the folder on PATH | `code-arena update` | delete the folder |

## apt (Debian, Ubuntu)

The repository is signed, and apt is told to trust its key for this source only. The commands stop at the first one that
fails, so no source is left behind without its key:

```sh
curl -fsSL https://github.com/Binchitects/code-arena/releases/download/apt/code-arena-archive-keyring.asc -o /tmp/code-arena.asc &&
sudo install -D -m 0644 /tmp/code-arena.asc /etc/apt/keyrings/code-arena.asc &&
echo "deb [signed-by=/etc/apt/keyrings/code-arena.asc] https://github.com/Binchitects/code-arena/releases/download apt/" | sudo tee /etc/apt/sources.list.d/code-arena.list &&
sudo apt update && sudo apt install code-arena
```

A version of your choice: `sudo apt install code-arena=2.4.1` (add `--allow-downgrades` to go back); `apt list -a
code-arena` lists them. A `.deb` installed by hand before is taken over by the repository.

If an earlier version of this page had you add `https://binchitects.github.io/code-arena/apt`, the commands above
replace it.

## dnf (Fedora, RHEL)

```sh
printf '[code-arena]\nname=Code Arena\nbaseurl=https://github.com/Binchitects/code-arena/releases/download\nenabled=1\ngpgcheck=0\nrepo_gpgcheck=1\ngpgkey=https://github.com/Binchitects/code-arena/releases/download/repodata/code-arena.asc\n' | sudo tee /etc/yum.repos.d/code-arena.repo &&
sudo dnf install code-arena
```

`repo_gpgcheck=1` checks the signature of the index, which holds each package's SHA-256. A version of your choice:
`sudo dnf install code-arena-2.4.1` (`sudo dnf downgrade code-arena-2.4.1` to go back).

## Homebrew (macOS, Linux)

This repository is the tap. Homebrew loads the formulas of other people's taps only once you have trusted the tap:

```bash
brew tap binchitects/code-arena https://github.com/Binchitects/code-arena &&
brew trust binchitects/code-arena &&
brew install binchitects/code-arena/code-arena
```

An older Homebrew has no `brew trust` and needs none: leave that line out. A version of your choice:
`brew uninstall code-arena`, then `brew install binchitects/code-arena/code-arena@2.4.1`.

## Scoop (Windows)

This repository is the bucket:

```powershell
scoop bucket add code-arena https://github.com/Binchitects/code-arena
scoop install code-arena/code-arena
```

A version of your choice: `scoop uninstall code-arena`, then `scoop install code-arena/code-arena@2.4.1`. Scoop leaves
it at that version: to go on to the newest, uninstall it and install `code-arena/code-arena`.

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

## The PET while a package is changed

The [PET](pet.md) stays when the IDE closes, and so its program's file is in use. Linux and macOS replace it all the same.
On Windows:

- Scoop leaves an app that runs as it is and says so: `code-arena pet stop`, then `scoop update code-arena`. (By itself
  Code Arena asks Scoop only once the PET has ended too: "Quit ... and Update" in its menu.)
- winget may fail for the same reason: `code-arena pet stop` first.
- Chocolatey ends the PET itself before it changes the package.
- `code-arena uninstall` ends the PET and takes its start at login away. When the next version's `code-arena install` runs
  (Scoop does both in an update), the start at login is put back.
- With [phones](phone.md) on it does the same with the process that answers them: ended, not started at login
  any more, and both put back by the next `code-arena install`. An update you start yourself finds the file in use by it:
  `code-arena phone off` first, and `code-arena phone on` after it. An update Code Arena asks for by itself needs neither
  ([below](#updates-by-themselves)).

## Not published yet

winget, Chocolatey, the AUR and Nix have recipes but nothing published to them. A recipe can still be tried by hand
from a release's `code-arena-packaging-VERSION.tar.gz`; what the owner has to do to publish each is in
[packaging-owner-steps.md](packaging-owner-steps.md).

## Which build a package holds

From 2.7.0 the Linux packages (apt, dnf, .deb, .rpm, and Homebrew on Linux) hold the build whose IDE opens its own window
(glibc 2.35 or later: Ubuntu 22.04, Debian 12, Fedora 36; a GPU driver). `code-arena ide --web` serves the IDE to a
browser instead. Packages of 2.6.0 and earlier, the Nix recipe, the install script on an older system and the `-static`
archives hold a build without the window, which serves the IDE to a browser.
On macOS and Windows every method holds the build that opens its own window. `cargo install` builds from
source: the IDE's page is not in it unless `web/` is built first (`npm ci && npm run build` in `web/`), so `code-arena ide`
without a built page opens the window only.

## The Android app

`code-arena-android-VERSION.apk` is in each release from 2.13.0 on, for Android 11 or later on a 64-bit phone. It is installed
on the phone from the releases page and is no use without Code Arena on a computer, or an Arena: [phone.md](phone.md). None of the
ways above installs it, and none of them updates it: the app says when there is a newer one.

## Updates by themselves

With `update.auto` on, as it is at first, Code Arena looks once a day and has the package manager update it where you may
do that without an administrator:

- **Homebrew:** `brew update`, then `brew upgrade --formula code-arena`: this one formula, with nothing else upgraded and
  nothing cleaned away. `code-arena@2.4.1` and a pinned formula (`brew pin code-arena`) stay as they are.
- **Scoop, winget:** Windows does not replace a program that runs, so they are asked once the last Code Arena of yours
  has ended, in a hidden window; the next Code Arena says how it went. The PET counts as one: its menu then offers to quit
  and update. A held app (`scoop hold`), and one installed for all users, are left alone.
  [Phones](phone.md) may stay on: once nothing else of Code Arena runs, the process that answers them makes room, and is
  started again when the manager is through, whether it updated anything or not. Your phone cannot reach the computer
  meanwhile. Should the computer be shut down in the middle, they are answered again when you next open Code Arena;
  where they start at login, mostly at your next login already. While work begun from a phone goes on, or a phone has
  a chat open that no window has, nothing is updated: it is tried again when you next close Code Arena.
- **pacman, Nix, Chocolatey, `cargo install`, and a system package of unknown origin:** only said, with the command.

apt and dnf need an administrator, and Code Arena never asks for, sees or keeps that password. There are two ways:

**The system does it.** Many systems install updates by themselves, and Code Arena takes part. Code Arena turns this
neither on nor off, and `update.auto` does not change it: it is the administrator's.

- *Debian, Ubuntu* (`unattended-upgrades`; Ubuntu has it on at first, `sudo dpkg-reconfigure unattended-upgrades` turns
  it on or off for the whole system). It takes only the repositories it is told of. From 2.13 the package brings
  `/etc/apt/apt.conf.d/51code-arena`, which names one: Code Arena's own. To keep Code Arena out of it, put `//` before the
  line in that file, or delete the file: apt keeps your choice at every update. `sudo apt purge code-arena` removes the file
  with the package (after `apt remove` it stays, as all such files do, and does nothing).
- *Fedora, RHEL* (`dnf-automatic`, off at first): it takes every repository that is on. `sudo dnf install dnf5-plugin-automatic`
  (`dnf-automatic` on RHEL), then `apply_updates = yes` in `/etc/dnf/automatic.conf` and
  `sudo systemctl enable --now dnf5-automatic.timer` (`dnf-automatic.timer`). With `upgrade_type = security` Code Arena is left
  out, because its repository marks none of its updates as security updates. `excludepkgs=code-arena` in that file keeps it out.

**An older version you put back by hand** is updated again like any other, unless `update.auto` is off: Code Arena remembers no
such choice. Where the system updates its packages by itself, the system has to be told (`sudo apt-mark hold code-arena`).

**One click.** Otherwise Update Now in the window runs the manager's command for Code Arena alone, as root, through the
system's own password dialog (`pkexec`). Where there is none, in a terminal and in a browser, the command is said.

## Updates when a package manager installed it

A program a package manager owns is never replaced by Code Arena itself: the package manager does it. `code-arena update`
refuses and names the manager's command (`--check` still says whether there is a newer one), and `code-arena version` and `code-arena doctor` say how it was
installed (`code-arena --version` stays one line, the version, because the install scripts and editor extensions read it):

    $ code-arena version
    Code Arena 2.1.0 (MIT licence) https://github.com/Binchitects/code-arena
    installed by apt; update it with: sudo apt update && sudo apt install --only-upgrade code-arena

An install by the script, `cargo install` or an archive says so instead: `code-arena update` replaces the script's and the
archive's, after checking them against the release's `SHA256SUMS`. Code Arena tells a package from the program's path:
`/usr/bin` with `/usr/share/code-arena/installed-by` (written by the .deb, .rpm and AUR packages), Homebrew's `Cellar`
and prefixes, `/nix/store`, `\WinGet\Packages` and `\WinGet\Links`, `\scoop\apps`, `\chocolatey\lib`.

The VS Code extension has a program of its own inside, with an `installed-by` beside it that holds `vscode`. VS Code
updates it with the extension and deletes the old one, so it also refuses `code-arena install`, `pet stay`, `pet login on`,
`schedule install` and `acp --print-config`: these are for a Code Arena you installed.

## What the checks are worth

The archives, the .deb and .rpm files and the manifests are listed in the release's `SHA256SUMS` (signed once the
release has a key: `SHA256SUMS.sig`). Each package manager checks what it fetches its own way: winget, Scoop,
Chocolatey, Homebrew, the AUR and Nix against the SHA-256 in the manifest; apt against the repository's signature;
dnf against the packages' and the repository's signatures. The manifests' hashes are the archives' own, put there by
`scripts/package-manifests.sh` from `SHA256SUMS`.
