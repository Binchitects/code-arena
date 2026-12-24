# Homebrew

`code-arena.rb` is the formula (url and sha256 for osx-arm64, osx-x64, linux-arm64 and linux-x64; the Linux ones are
the `-static` builds). Its `test do` runs `code-arena --version`.

Users: see `docs/install.md` (tap this repository, trust it, install).

## How it is updated

This repository is the tap. `.github/workflows/packages.yml` writes `Formula/` after each release with
`scripts/publish-manifests.sh`, then installs an old version and the newest one on macOS.

Homebrew's own `homebrew-core` takes a formula built from source only; this binary formula belongs in a tap.
