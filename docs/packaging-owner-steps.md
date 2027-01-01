# Packaging: what only the owner can do

The repository holds every recipe (`packaging/`), the scripts that render and build them and the release job that makes
the .deb, .rpm and manifest assets. What follows needs an account, a key or a repository that the owner has. No
workflow makes a signing key: the owner makes the keys, with the three scripts for it, on a computer of their own.

The version below is 2.1.0 as an example. "Render" means `sh scripts/package-manifests.sh 2.1.0 SHA256SUMS`
(or take them from the release's `code-arena-packaging-2.1.0.tar.gz`).

## Before anything: the placeholders

- Maintainer of the .deb: set the repository variable `CODE_ARENA_DEB_MAINTAINER` (`Name <mail>`, GitHub: Settings,
  Secrets and variables, Actions, Variables), or edit the default in `scripts/build-deb.sh`.
- Maintainer in the rpm changelog and the AUR file: `packagers@example.invalid` in `packaging/rpm/code-arena.spec.in`
  and `packaging/aur/PKGBUILD.in` becomes the real name and address.
- The release's own signing key (`CODE_ARENA_RELEASE_SIGNING_KEY`, `keys/release-keys.pem`) is made by `scripts/make-release-key.sh`:
  `docs/releasing.md`, "The release key".

- The Android app's key (`CODE_ARENA_ANDROID_KEY`, `keys/android-cert.pem`) is made by `scripts/android-key.sh`, once and for good:
  `docs/releasing.md`, "The app's key".

## Windows installer (MSI): its signing certificate

The release's job `msi` builds `code-arena-VERSION-win-x64.msi` ([docs/msi.md](msi.md)). Without a certificate it is
unsigned, which is fine for the release and not for an IT department. To sign it, the owner needs a code-signing
certificate (an OV or EV one from a CA), exported as `.pfx`, and puts two repository secrets:
`CODE_ARENA_WINDOWS_CERT` (`base64 -w0 cert.pfx`) and `CODE_ARENA_WINDOWS_CERT_PASSWORD`. Nothing else changes. The
exe files in the zips stay unsigned. The first run of the job has never been seen on a Windows runner: after the next
release, read the job's log and walk through the checklist in docs/msi.md.

## 1. winget

Needs: a GitHub account (the owner's); nothing else.
1. Render; on Windows `winget validate --manifest .\dist\packaging\winget`.
2. First release: `wingetcreate new <x64 zip url> <arm64 zip url>` or copy the three files into a fork of
   `microsoft/winget-pkgs` under `manifests/b/Binchitects/CodeArena/2.1.0/` and open the pull request.
3. Later releases: `wingetcreate update Binchitects.CodeArena --version 2.2.0 --urls <x64 url> <arm64 url> --submit`
   (token: `WINGET_CREATE_GITHUB_TOKEN`) or `komac update Binchitects.CodeArena --version 2.2.0 --urls <urls> --submit`.
CI later: a job after the release runs `komac` with a classic token (`public_repo`) in the secret `WINGET_PAT`; the
first version must be submitted by hand. Microsoft's bots check every pull request.

## 2. Homebrew

Nothing to do: this repository is the tap. `.github/workflows/packages.yml` writes `Formula/` after each release.

## 3. Scoop

Nothing to do: this repository is the bucket. The same workflow writes `bucket/`.

## 4. Chocolatey

Needs: an account on community.chocolatey.org and its API key (profile page).
1. Render; in `dist/packaging/chocolatey/` on Windows: `choco pack`, test with `choco install code-arena -s . -y`.
2. `choco apikey --key <KEY> --source https://push.chocolatey.org/` then `choco push code-arena.2.1.0.nupkg --source https://push.chocolatey.org/`.
3. Moderators review every version (the first takes days); answer their comments on the package page.
CI later: a Windows job packs and pushes with the secret `CHOCOLATEY_API_KEY`.

## 5. AUR

Needs: an account on aur.archlinux.org with an SSH key.
1. Render; `git clone ssh://aur@aur.archlinux.org/code-arena-bin.git`; copy `PKGBUILD` and `.SRCINFO`; on Arch check
   with `makepkg -f`, `namcap` and `makepkg --printsrcinfo > .SRCINFO`; commit and `git push`.
CI later: a job pushes with the private SSH key in the secret `AUR_SSH_KEY` (an action such as KSXGitHub/github-actions-deploy-aur does this).

## 6. apt and dnf repositories (Debian, Ubuntu, Fedora, RHEL)

Once: make the key that signs them and give it to GitHub. It is not the release signing key.

    scripts/make-package-key.sh

Then run the workflow (Actions, Packages, Run workflow; or `gh workflow run packages.yml`). After that it runs after
every release by itself: it puts the signed indexes on the releases tagged `apt` and `repodata`, which point at each
version's own files, then installs an old version and upgrades it with apt and dnf. Keep the copy of the key that the
script writes: with a new key, every user has to fetch the new public key.

## 8. Nix

Needs: a repository to hold the flake, `Binchitects/code-arena-nix` (public): push the rendered `default.nix` and
`flake.nix` (and `flake.lock` from `nix flake lock`). For nixpkgs itself: a pull request adding `pkgs/by-name/co/code-arena/package.nix`
(a GitHub account; nixpkgs prefers source builds, so expect a request to build from source).
CI later: a release job pushes the two files to that repository with a token in the secret `NIX_REPO_TOKEN`.

## 9. cargo install

Works from git with no account: `cargo install --git https://github.com/Binchitects/code-arena --locked ca-cli`. Publishing to
crates.io is not possible as the workspace stands (the crates depend on each other by path and `third_party/` holds
copied crates): it would need every crate published in dependency order, with their own names reserved (a crates.io account
and token, `cargo login`, `cargo publish -p ...` crate by crate). Not planned.

## 10. Debian itself (optional)

Entering Debian proper (so that `apt install code-arena` works with no repository) means a source package built from source
with every dependency packaged in Debian: an ITP bug (`reportbug wnpp`), a sponsor and a long review. The .deb here is a
binary repackaging and does not qualify. Only worth it if the project wants to be in the distribution.

## What CI can do once the owner adds a secret

| Step | Secret (repository) | Notes |
|---|---|---|
| winget pull request | `WINGET_PAT` | after the first version was submitted by hand |
| Chocolatey push | `CHOCOLATEY_API_KEY` | a Windows runner; moderation stays manual |
| AUR push | `AUR_SSH_KEY` | the AUR package must exist |
| apt and dnf repositories | `PACKAGE_SIGNING_KEY` | made by `scripts/make-package-key.sh` |
| Nix flake repository | `NIX_REPO_TOKEN` | the repository must exist |
| Release signature | `CODE_ARENA_RELEASE_SIGNING_KEY` | already wired (`docs/releasing.md`) |

The apt and dnf repositories are made by the Packages workflow; the other jobs do not exist yet.
