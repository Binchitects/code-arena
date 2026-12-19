# Homebrew

`code-arena.rb` is the formula (url and sha256 for osx-arm64, osx-x64, linux-arm64 and linux-x64; the Linux ones are
the `-static` builds). Its `test do` runs `code-arena --version`.

Users, once the tap exists:

    brew install binchitects/tap/code-arena        # brew tap Binchitects/tap first, or this does it
    brew upgrade code-arena

## How a maintainer updates it

The tap is the repository `Binchitects/homebrew-tap`, which the owner creates (this repository does not). Its
`Formula/code-arena.rb` is this file rendered:

1. `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS`, then `dist/packaging/homebrew/code-arena.rb`.
2. In a clone of the tap: copy it to `Formula/code-arena.rb`, then
   `brew audit --new --strict --online binchitects/tap/code-arena` and `brew install --build-from-source binchitects/tap/code-arena`
   then `brew test binchitects/tap/code-arena`, and commit and push.
3. Later this can be a CI job in this repository that pushes to the tap with a token (`docs/packaging-owner-steps.md`),
   or the tap's own `brew bump-formula-pr`/autobump workflow.

Homebrew's own `homebrew-core` takes a formula built from source only; this binary formula belongs in a tap.
