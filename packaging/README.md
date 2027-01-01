# Packaging

One folder per package manager. Every `*.in` file is a template: `scripts/package-manifests.sh VERSION [SHA256SUMS]`
renders them (version, date, the archives' hashes) into `dist/packaging/TOOL/`; the release attaches the result as
`code-arena-packaging-VERSION.tar.gz`. Each folder's README says how a maintainer updates and submits that one.

| Folder | For | Made by |
|---|---|---|
| `winget/` | Windows: winget (`Binchitects.CodeArena`) | package-manifests.sh |
| `debian/` | Debian, Ubuntu: the .deb | `scripts/build-deb.sh` |
| `apt/` | the signed apt repository | `scripts/build-apt-repo.sh` |
| `rpm/` | Fedora, RHEL: the spec, the dnf repo file | package-manifests.sh, `scripts/build-rpm.sh` |
| `homebrew/` | Homebrew formula for the tap | package-manifests.sh |
| `scoop/` | Scoop manifest | package-manifests.sh |
| `chocolatey/` | Chocolatey package | package-manifests.sh |
| `aur/` | Arch: PKGBUILD and .SRCINFO | package-manifests.sh |
| `msi/` | Windows: the MSI (WiX v4), optional | `scripts/build-msi.sh`, release.yml's job `msi` |
| `nix/` | Nix: default.nix and flake.nix | package-manifests.sh |

`sh scripts/packaging-test.sh` tests all of it against a made-up release. `docs/packaging-owner-steps.md` lists what
only the owner can do. A package that a manager installs writes `/usr/share/code-arena/installed-by` (Linux) or sits in
the manager's folder, which is how the program knows to say "update with <tool>" (`crates/ca-cli/src/installed.rs`).
