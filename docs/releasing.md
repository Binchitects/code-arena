# Releasing

A release is a tag `vX.Y.Z` pushed to GitHub: `.github/workflows/release.yml` builds, packages, signs and publishes it.

## Versions to bump (all the same number, before the tag)

- `Cargo.toml` (`[workspace.package] version`) and `Cargo.lock` (the workspace's crates)
- `web/package.json` and `web/package-lock.json`
- `editors/vscode/package.json` (the extension has no lock file: it has no packages of its own)
- `CHANGELOG.md`: a section for the version (the release's notes come from it)

The release stops before signing when `Cargo.toml`'s version is not the tag's, and when
`editors/vscode/package.json`'s is not (the `vsix` job checks the extension's too, before it builds). The extension is released
with the program under the same number, but it carries no program: it runs the `code-arena` installed on the machine
where the folder is, and works with any program from `MIN_DRIVER_VERSION` (`editors/vscode/src/program.ts`) on. Raise
that constant only when the extension needs a newer driver.

## What the release holds

- `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows) for each system: what `install.sh`, `install.ps1`, `code-arena
  update` and `scripts/mirror-release.sh` take, by that name only.
- `code-arena-vscode-VERSION.vsix`: the VS Code extension, one package for every platform with no program inside (it
  is a view over the Code Arena installed on the host). It is listed in `SHA256SUMS` and signed with it like the rest,
  and no installer or updater takes it for a Code Arena package (`scripts/install-test.sh` has it in its made-up
  release).
- `install.sh`, `install.ps1`, `SHA256SUMS`, `SHA256SUMS.sig`.

The `vsix` job needs no program and no other job: it builds the page and the package once. A system whose build failed
is missing from the release (its program archive); the extension is not affected. The static Linux builds
(`linux-x64-static`, `linux-arm64-static`) stay: `install.sh` takes them on musl or an older glibc.

Releases up to 1.8.2 had six `code-arena-vscode-VERSION-TARGET.vsix` files; later ones have one, so the asset count
goes down by five (the program archives, `install.sh`, `install.ps1`, `SHA256SUMS` and `SHA256SUMS.sig` are as they were).

## Packages by hand

    make vsix                                      # editors/vscode/code-arena-vscode-VERSION.vsix, no program inside
    sh scripts/vsix-check.sh editors/vscode/code-arena-vscode-VERSION.vsix
    sh scripts/vsix-all-test.sh                    # the packaging checks: shape, refusals, same bytes

## The registries (not done by CI: no secrets or accounts there)

Nothing is published to a registry by the release. The steps are yours, with your publisher id and tokens:

1. Visual Studio Marketplace: a publisher with the id in `editors/vscode/package.json` (`publisher`), a personal
   access token, then `npx @vscode/vsce publish --packagePath code-arena-vscode-VERSION.vsix`.
   Re-read the Marketplace's terms before the first publish (an extension that runs another program installed on the machine).
2. Open VSX: an Eclipse account and the signed Publisher Agreement, a namespace, a token, then
   `npx ovsx publish code-arena-vscode-VERSION.vsix --pat TOKEN` (one universal package, no `--target`).
