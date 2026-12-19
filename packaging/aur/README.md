# AUR (Arch Linux)

`PKGBUILD` is the package `code-arena-bin` (the release's prebuilt programs for x86_64 and aarch64, nothing is
built). It installs `/usr/bin/code-arena`, the licence, and `/usr/share/code-arena/installed-by` (`pacman`), which
makes the program say "update with your AUR helper" and not replace itself. `.SRCINFO` is rendered by
`scripts/package-manifests.sh` (written by hand, as `makepkg` is not run there, and its fields are not in
`makepkg`'s order): on Arch, regenerate it with `makepkg --printsrcinfo > .SRCINFO` before pushing.

Users: `yay -S code-arena-bin` (or any AUR helper), `yay -Syu` to update.

## How a maintainer updates it

1. `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS`; `dist/packaging/aur/` has `PKGBUILD` and `.SRCINFO`.
2. On Arch: in that folder `makepkg -f` then `namcap PKGBUILD *.pkg.tar.zst`, and `makepkg --printsrcinfo > .SRCINFO`.
3. Push the two files to the AUR repository (needs the owner's AUR account and SSH key):
   `git clone ssh://aur@aur.archlinux.org/code-arena-bin.git`, copy `PKGBUILD` and `.SRCINFO`, commit, `git push`.
