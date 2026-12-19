# winget

`Binchitects.CodeArena`, the three-file manifest set (schema 1.10.0): `Binchitects.CodeArena.yaml` (version),
`.installer.yaml` and `.locale.en-US.yaml`. The installer is the release's `code-arena-VERSION-win-x64.zip` and
`-win-arm64.zip` (type `zip`, nested `portable`, command alias `code-arena`); winget unpacks the zip, links
`code-arena.exe` into `%LOCALAPPDATA%\Microsoft\WinGet\Links` and puts that folder on PATH.

Users: `winget install Binchitects.CodeArena`, `winget upgrade Binchitects.CodeArena`.

## How a maintainer updates it

1. After the release exists on GitHub (the archives and `SHA256SUMS`):
   `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS` (or take `packaging/winget/` from the release's
   `code-arena-packaging-2.1.0.tar.gz`). The three files are in `dist/packaging/winget/`.
2. Validate on Windows: `winget validate --manifest .\winget` (the folder with the three files). To try it:
   `winget settings --enable LocalManifestFiles`, then `winget install --manifest .\winget`.
3. Submit to `microsoft/winget-pkgs`. The files go to `manifests/b/Binchitects/CodeArena/2.1.0/`. Either:
   - `wingetcreate update Binchitects.CodeArena --version 2.1.0 --urls <x64 zip url>|x64 <arm64 zip url>|arm64 --submit`
     (first release: `wingetcreate new`), or
   - `komac update Binchitects.CodeArena --version 2.1.0 --urls <x64 zip url> <arm64 zip url> --submit`, or
   - copy the three files into a fork and open the pull request by hand.
4. The pull request is checked by Microsoft's bots (hash, install, SmartScreen); fix what they ask and wait.

`docs/packaging-owner-steps.md` says what needs an account and what a CI job can do later.
