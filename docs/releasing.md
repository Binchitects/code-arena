# Releasing

A release is a tag `vX.Y.Z` pushed to GitHub: `.github/workflows/release.yml` builds, packages, signs and publishes it.

## Versions to bump (all the same number, before the tag)

- `Cargo.toml` (`[workspace.package] version`) and `Cargo.lock` (the workspace's crates)
- `web/package.json` and `web/package-lock.json`
- `editors/vscode/package.json` (the extension has no lock file: it has no packages of its own)
- `CHANGELOG.md`: a section for the version (the release's notes come from it)

The release stops before signing when `Cargo.toml`'s version is not the tag's, and when
`editors/vscode/package.json`'s is not (the `vsix` job checks the extension's too, before it builds). The extension's version must equal the program's: the extension bundles the program of its
platform and starts it, and the two speak one protocol.

## What the release holds

- `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows) for each system: what `install.sh`, `install.ps1`, `code-arena
  update` and `scripts/mirror-release.sh` take, by that name only.
- `code-arena-vscode-VERSION-TARGET.vsix` for linux-x64, linux-arm64, darwin-x64, darwin-arm64, win32-x64 and win32-arm64: the VS Code
  extension with the program inside (the Linux ones carry the static build, `--no-default-features`, which runs on
  any Linux; the macOS and Windows ones the release build of the same system, the Windows ones from the `.zip`
  packages). They are listed in `SHA256SUMS` and signed with
  it like the rest, and no installer or updater takes one for a Code Arena package (`scripts/install-test.sh` has them
  in its made-up release).
- `install.sh`, `install.ps1`, `SHA256SUMS`, `SHA256SUMS.sig`.

A system whose build failed is missing from the release; its `.vsix` is then skipped with a warning (the `vsix`
job still succeeds, also when no system built).

### Windows

The Windows `.vsix` files (`win32-x64`, `win32-arm64`) are a preview. The `vsix` job takes the `win-x64` and
`win-arm64` `.zip` packages apart with `unzip` and bundles `code-arena.exe`. The program's `--stdio` guard (stdout and
stdin kept for the protocol, take-over by a request file) is proven only by CI on Windows (the `vscode-extension` job's
`windows-2025` entry); read that job's result before you publish them. They are not signed (Authenticode).

## Packages by hand

    make vsix-all                                  # from the packages in dist/ (scripts/package.sh, make dist-all)
    make vsix BINARY=target/release/code-arena TARGET=linux-x64
    sh scripts/vsix-all-test.sh                    # made-up packages; checks names, contents and skips

## The registries (not done by CI: no secrets or accounts there)

Nothing is published to a registry by the release. The steps are yours, with your publisher id and tokens:

1. Visual Studio Marketplace: a publisher with the id in `editors/vscode/package.json` (`publisher`), a personal
   access token, then for each file of the release `npx @vscode/vsce publish --packagePath code-arena-vscode-VERSION-TARGET.vsix`.
   Re-read the Marketplace's terms before the first publish (a bundled program and its licence matter).
2. Open VSX: an Eclipse account and the signed Publisher Agreement, a namespace, a token, then
   `npx ovsx publish code-arena-vscode-VERSION-TARGET.vsix --pat TOKEN --target TARGET` for each file.
