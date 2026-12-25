# Chocolatey

`code-arena.nuspec`, `tools/chocolateyinstall.ps1` (downloads the release's zip for x64 or arm64 and checks its SHA-256
with `Install-ChocolateyZipPackage`), `tools/chocolateybeforemodify.ps1` (ends the PET before the program's file is taken), `tools/VERIFICATION.txt` and the licence note. The package holds no program, so
it is small and the moderators can verify it against the release.

Users: `choco install code-arena`, `choco upgrade code-arena`.

## How a maintainer updates it

1. `scripts/package-manifests.sh 2.1.0 dist/SHA256SUMS`, then `dist/packaging/chocolatey/` (the same folder, with the
   version and checksums filled).
2. On Windows, in that folder: `choco pack` (makes `code-arena.2.1.0.nupkg`), then try it:
   `choco install code-arena -s . -y --force` and `code-arena --version`; `choco uninstall code-arena`.
3. Publish (needs the owner's account and API key, see `docs/packaging-owner-steps.md`):
   `choco apikey --key KEY --source https://push.chocolatey.org/` once, then
   `choco push code-arena.2.1.0.nupkg --source https://push.chocolatey.org/`.
   The community repository's moderators review every version; the first takes days.
