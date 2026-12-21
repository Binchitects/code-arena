# Installing Code Arena

Every way to install it, with the exact commands. The install script and the archives work today; the package
managers work once the owner has published to them (`docs/packaging-owner-steps.md` says which steps are theirs, and
`packaging/TOOL/README.md` how each recipe is updated). A recipe that is not published yet can still be tried by hand
from a release's `code-arena-packaging-VERSION.tar.gz`.

| Method | System | Install | Update | Remove |
|---|---|---|---|---|
| Install script | Linux, macOS | `curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh \| sh` | `code-arena update` | `code-arena uninstall`, then delete `~/.code-arena` |
| Install script | Windows | `irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 \| iex` | `code-arena update` | `code-arena uninstall`, then delete `%LOCALAPPDATA%\Programs\code-arena` |
| winget | Windows 10/11 | `winget install Binchitects.CodeArena` | `winget upgrade Binchitects.CodeArena` | `winget uninstall Binchitects.CodeArena` |
| Scoop | Windows | `scoop bucket add binchitects https://github.com/Binchitects/scoop-bucket` then `scoop install code-arena` | `scoop update code-arena` | `scoop uninstall code-arena` |
| Chocolatey | Windows | `choco install code-arena` | `choco upgrade code-arena` | `choco uninstall code-arena` |
| apt | Debian, Ubuntu (amd64, arm64) | see [apt](#apt-debian-ubuntu) below | `sudo apt update && sudo apt install --only-upgrade code-arena` | `sudo apt remove code-arena` |
| .deb file | Debian, Ubuntu | `sudo apt install ./code-arena_VERSION_amd64.deb` (from the release) | install the newer file | `sudo apt remove code-arena` |
| dnf | Fedora, RHEL family (x86_64, aarch64) | see [dnf](#dnf-fedora-rhel) below | `sudo dnf upgrade code-arena` | `sudo dnf remove code-arena` |
| .rpm file | Fedora, RHEL, openSUSE | `sudo dnf install ./code-arena-VERSION-1.x86_64.rpm` (from the release) | install the newer file | `sudo dnf remove code-arena` |
| Homebrew | macOS, Linux | `brew install binchitects/tap/code-arena` | `brew upgrade code-arena` | `brew uninstall code-arena` |
| AUR | Arch Linux | `yay -S code-arena-bin` (or another AUR helper, or `makepkg -si` in a clone) | `yay -Syu` | `sudo pacman -R code-arena-bin` |
| Nix | NixOS, Nix on Linux/macOS | `nix profile install github:Binchitects/code-arena-nix` (the flake in `packaging/nix/`) | `nix profile upgrade code-arena` | `nix profile remove code-arena` |
| cargo | any with Rust 1.89+ | `cargo install --git https://github.com/Binchitects/code-arena --locked ca-cli` | the same with `--force` | `cargo uninstall ca-cli` |
| Archive | any | download `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows), check it against `SHA256SUMS`, unpack, put the folder on PATH | `code-arena update` | delete the folder |

## apt (Debian, Ubuntu)

The repository is signed; apt is told to trust only its key, kept in its own file:

```sh
sudo install -d -m 0755 /etc/apt/keyrings
curl -fsSL https://binchitects.github.io/code-arena/apt/code-arena-archive-keyring.asc | sudo tee /etc/apt/keyrings/code-arena.asc >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/code-arena.asc] https://binchitects.github.io/code-arena/apt stable main" | sudo tee /etc/apt/sources.list.d/code-arena.list
sudo apt update
sudo apt install code-arena
```

The package is the static build (no dependencies; its IDE is served to a browser: `code-arena ide`).

## dnf (Fedora, RHEL)

```sh
sudo curl -fsSL -o /etc/yum.repos.d/code-arena.repo https://binchitects.github.io/code-arena/rpm/code-arena.repo
sudo dnf install code-arena
```

## Which build a package holds

The Linux packages (apt, dnf, Homebrew on Linux, Nix) hold the `-static` build, which runs on any Linux and serves the
IDE to a browser; the AUR package holds the build whose IDE opens its own window (glibc 2.35 or later and a GPU
driver). On macOS and Windows every method holds the build that opens its own window. `cargo install` builds from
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
