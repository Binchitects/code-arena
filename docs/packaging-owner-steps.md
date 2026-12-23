# Packaging: what only the owner can do

The repository holds every recipe (`packaging/`), the scripts that render and build them and the release job that makes
the .deb, .rpm and manifest assets. What follows needs an account, a key or a repository that the owner has. No
signing key is made by any script here: the owner makes the keys and gives the repository the secrets.

The version below is 2.1.0 as an example. "Render" means `sh scripts/package-manifests.sh 2.1.0 SHA256SUMS`
(or take them from the release's `code-arena-packaging-2.1.0.tar.gz`).

## Before anything: the placeholders

- Maintainer of the .deb: set the repository variable `CODE_ARENA_DEB_MAINTAINER` (`Name <mail>`, GitHub: Settings,
  Secrets and variables, Actions, Variables), or edit the default in `scripts/build-deb.sh`.
- Maintainer in the rpm changelog and the AUR file: `packagers@example.invalid` in `packaging/rpm/code-arena.spec.in`
  and `packaging/aur/PKGBUILD.in` becomes the real name and address.
- The release's own signing key (`CODE_ARENA_RELEASE_SIGNING_KEY`, `keys/release-keys.pem`) is `docs/releasing.md`'s.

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

Needs: the repository `Binchitects/homebrew-tap` (public; the name must start `homebrew-`).
1. `gh repo create Binchitects/homebrew-tap --public` and push a `Formula/` folder.
2. Render; copy `dist/packaging/homebrew/code-arena.rb` to `Formula/code-arena.rb`; `brew audit --new --strict --online binchitects/tap/code-arena`,
   `brew install --build-from-source`, `brew test`; commit and push.
CI later: a release job pushes the rendered formula to the tap with a fine-grained token (contents: write on the tap
only) in the secret `HOMEBREW_TAP_TOKEN`.

## 3. Scoop

Needs: a bucket repository `Binchitects/scoop-bucket` (use the template at github.com/ScoopInstaller/BucketTemplate).
1. Render; copy `dist/packaging/scoop/code-arena.json` to `bucket/code-arena.json`; push.
2. The template's `excavator.yml` workflow then updates it by `checkver`/`autoupdate` on its own, no secret needed
   beyond the Actions' default token.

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

## 6. apt repository (Debian, Ubuntu)

Needs: a GPG signing key for the repository (the owner makes it: `gpg --quick-generate-key "Code Arena Packages <mail>" ed25519 sign 3y`;
this is not the release signing key), and somewhere to host static files: GitHub Pages of this repository
(Settings, Pages, deploy from a branch `gh-pages`, or a workflow), or the project's own domain.
1. Build the debs and the tree: `sh scripts/build-deb.sh 2.1.0` then `CODE_ARENA_APT_KEY_ID=<fingerprint> sh scripts/build-apt-repo.sh dist apt`.
2. Publish `apt/` at `https://binchitects.github.io/code-arena/apt` (the address in `packaging/apt/README.md`; change it there if
   the owner hosts elsewhere). Only once it answers, put the commands into `docs/install.md` and `README.md`. Keep older `.deb` files in the pool if users should be able to pin versions
   (the script rebuilds the pool from the folder it is given).
CI later: a job imports the key from the secret `APT_SIGNING_KEY` (armored private key) into a temporary `GNUPGHOME`, sets
`CODE_ARENA_APT_KEY_ID` and pushes the tree to the `gh-pages` branch with the default token (permissions: contents: write).
Back the key up and never put it in the repository.

## 7. rpm repository (Fedora, RHEL)

Needs: a signing key (the same kind as for apt; a separate one is better) and hosting (as for apt).
1. `sh scripts/build-rpm.sh 2.1.0` (needs `rpmbuild`), sign with `rpm --addsign`, `createrepo_c` for each architecture and sign
   `repomd.xml`: the commands are in `packaging/rpm/README.md`.
2. Publish at `https://binchitects.github.io/code-arena/rpm/` with `code-arena.repo` (rendered) and the public key `code-arena.asc`.
CI later: as for apt, with the secret `RPM_SIGNING_KEY`.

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

## 11. A domain (optional)

`apt.code-arena.example`-style addresses make the repository's address stable when hosting moves: buy the domain, point
a CNAME at GitHub Pages (Settings, Pages, Custom domain), then replace `binchitects.github.io/code-arena` in
`packaging/apt/README.md`, `packaging/rpm/README.md` and `packaging/rpm/code-arena.repo.in`.

## What CI can do once the owner adds a secret

| Step | Secret (repository) | Notes |
|---|---|---|
| winget pull request | `WINGET_PAT` | after the first version was submitted by hand |
| Homebrew tap push | `HOMEBREW_TAP_TOKEN` | the tap must exist |
| Chocolatey push | `CHOCOLATEY_API_KEY` | a Windows runner; moderation stays manual |
| AUR push | `AUR_SSH_KEY` | the AUR package must exist |
| apt and rpm repositories | `APT_SIGNING_KEY`, `RPM_SIGNING_KEY` | Pages enabled |
| Nix flake repository | `NIX_REPO_TOKEN` | the repository must exist |
| Release signature | `CODE_ARENA_RELEASE_SIGNING_KEY` | already wired (`docs/releasing.md`) |

None of these jobs exists yet: the release job only builds and attaches the .deb, .rpm and manifests.
