# Releasing

A release is a tag `vX.Y.Z` pushed to GitHub: `.github/workflows/release.yml` builds, packages, signs and publishes it.

It is public only when all its files are there. Until then it is a draft that only the repository's members see, and the
run has failed, naming what is missing (`scripts/release-complete.sh`). So `releases/latest`, the installers and
`code-arena update` never meet a version without a build for one system.

Once a week, and by hand (`gh workflow run weekly.yml`), `.github/workflows/weekly.yml` tries what the tests have only
stand-ins for: a real SSH server, one that asks for a password, a Mac as the host, Windows' own ssh, the macOS sandbox
under attack, each system's own timer. No release waits for it; what it finds is mended in the next one. It installs no
outside tool: `crates/ca-cli/tests/real_tools.rs` says which it missed.

## When a job fails

`.github/workflows/release-retry.yml` runs the failed jobs again by itself (`scripts/release-again.sh`, and
`scripts/release-retry.sh` for how often); those that succeeded are not built again:

- a job that got no machine: after 10 minutes, then 30, then an hour, and no more;
- a job that failed at its work: once, after a minute.

GitHub can be short of Macs with Apple silicon for hours. So from the second attempt on, that package is built on an Intel
Mac for Apple silicon, without the tests, which CI has run there on the same commit. `weekly.yml` builds one that way and
starts it on Apple silicon.

A run you cancelled is left alone. Once a later attempt has every file, the release is made public and the package
repositories (`packages.yml`) follow by themselves, once (`scripts/packages-due.sh`). It becomes the latest unless a newer
version is public by then.

When it has stopped trying, the draft stays. `gh run rerun RUN --failed` (or "Re-run failed jobs" on the run's page)
goes on whenever you like. To give people what there is meanwhile, make the draft a pre-release yourself:

    gh release edit vVERSION --draft=false --prerelease --latest=false

`releases/latest`, the updater and the package repositories do not take a pre-release. When a later attempt has all
files, it becomes the ordinary, latest release. While a release is a draft its tag is there, but installing that version
by its number fails.

What a folder or a release lacks, by hand:

    sh scripts/release-complete.sh VERSION dist
    gh release view vVERSION --json assets -q '.assets[].name' | sh scripts/release-complete.sh VERSION -

A release that is public without its two Linux packages with the native window, because the tests of its tag end the
machine they run on (2.9.0), is completed from that tag without its tests:

    gh workflow run complete-release.yml -f version=VERSION

It adds what is missing, the .deb and .rpm files and the manifests with it, replaces no published file but `SHA256SUMS`,
does not make the release the latest, and publishes the package repositories again.

## The release key (once, and only the owner can)

The release's `SHA256SUMS` is signed with a key, and Code Arena installs a newer version of itself without a click
(`update.auto`) only when that signature is right. Until there is a key the releases are unsigned, and every update from GitHub waits
for a click. It is one command, on a computer of your own with `openssl` and with `gh` signed in as an owner of the repository:

    sh scripts/make-release-key.sh            # or: ... BACKUP_FILE

It makes an ECDSA P-256 key, tries it as the release uses it, and puts

- the **private half** into the GitHub secret `CODE_ARENA_RELEASE_SIGNING_KEY` of the environment `release` (Settings,
  Environments; `release.yml` and `complete-release.yml` run in it, and required reviewers can be set there), and into
  `~/code-arena-release-key.pem`, readable by you alone. **Keep that file** in a password manager or on a stick in a
  drawer, and take it off the computer. It is not printed, and must never be committed.
- the **public half** into `keys/release-keys.pem`. Commit it to `main` before the next tag:

      git add keys/release-keys.pem && git commit -m "build(release): the key the releases are signed with"

From that tag on the release is signed, the programs carry the public half, and a program of that release takes only
signed ones after it. The programs released before have no key: they still ask for a click, the last time. A release with
a key in the file and no secret, or another key's, stops before it is published.

Changing the key takes two releases, because a program believes only the keys it was built with: add the new public half
below the old one, release that (signed with the old key), and only then change the secret; take the old one out in a
later release. If the private half is lost with GitHub's copy, nobody's Code Arena takes a new release by itself or by a click any
more: everybody has to install once by hand. If somebody else got it, take it out of the file and the secret, release
with a new key, and say so: whoever has it can give every Code Arena a program of their own.

## The app's key (once, and only the owner can)

The Android app is signed with a key of its own. **It can never be changed**: Android takes a new version of an app only when it is
signed with the same key, and so everybody who has the app would have to delete it, with what it keeps, and install another. It is one
command, on a computer of your own with `openssl` and with `gh` signed in as an owner of the repository:

    sh scripts/android-key.sh            # or: ... BACKUP_FILE

It makes an RSA key with 4096 bits and a certificate for 30 years, looks at both as the release does, and puts

- the **private key** into the GitHub secret `CODE_ARENA_ANDROID_KEY` of the environment `release`, and into
  `~/code-arena-android-key.pem`, readable by you alone. **Put two copies of that file in two places off the computer** and delete it
  there. It is not printed, and must never be committed.
- the **certificate**, which is public, into `keys/android-cert.pem`. Commit it to `main` before the next tag:

      git add keys/android-cert.pem && git commit -m "build(release): the certificate the Android app is signed with"

If the secret is lost at GitHub, that file gives it back (the certificate is in it too):

    openssl pkcs8 -topk8 -nocrypt -outform DER -in code-arena-android-key.pem | openssl base64 -A |
      gh secret set CODE_ARENA_ANDROID_KEY --repo Binchitects/code-arena --env release

The script makes no second key while that file is there. With the certificate in it the key is made, and the script says how
`keys/android-cert.pem` is put back from it. With a key alone in it, a run was cut off before anything was signed: move the file
away and run the script again.

If the file is lost and GitHub's copy too, nobody who has the app can ever get a newer one: it would have to be another app, with another
id. If somebody else got it, they can make an app that phones take for an update of ours: say so publicly, and give out an app under
another id.

`release.yml` builds the app without the key and signs it in the job `release` (`scripts/android-sign.sh`). An APK with another
signature, a debug build, another id or another version never gets among the files. Without the secret, or with one that does not fit
the certificate, the other files go to the draft, the run fails and names the APK, and the release does not become public. After the
secret is right, `gh run rerun RUN --failed` is enough; a certificate that was not in the tagged commit needs a new version.

**A version without the app** has to be named in `WITHOUT_APP` in `scripts/release-complete.sh`, in the commit that is tagged and on
`main`. That line is the only place, and it is empty.

The app's id, `io.github.binchitects.codearena`, stands in `android/app/build.gradle` (`applicationId`) and nowhere else in the code.
It cannot be changed after the first release either: Android would take it for another app.

**To try the app before a release** there is `android.yml`, which runs for every push to the branch `android`, for a push to
`main` that touches the app, and by hand. Its file `android-debug-apk` (kept 14 days) is an APK under the id that ends in
`.debug`, signed with a key of that runner's: it stands beside the real app on a phone, cannot be updated into it, and is never
put on a release. The same run signs the release's APK once with a key it makes and throws away, to show that the release's
way works, and on the branch `android` and by hand it starts the app in Android's emulator, pairs it with the program and uses it
(`scripts/android-emulator.sh`, which is given both). The emulator and its Android are fetched each time, about 1.1 GB. GitHub offers
"by hand" once the workflow is on `main`. Its file `android-emulator` (kept 7 days) has a picture of each screen on the way. The
screens of pairing, of signing in and of a certificate are in no picture on any phone; the try-out APK alone, in the emulator
alone, leaves them to be pictured when the walk starts it with the word for that. That job had not passed yet when this was written (2026-12-26). The emulator runs the engine for x86_64: the one for phones (arm64) first runs on a phone.

## Versions to bump (all the same number, before the tag)

- `Cargo.toml` (`[workspace.package] version`) and `Cargo.lock` (the workspace's crates)
- `web/package.json` and `web/package-lock.json`
- `editors/vscode/package.json` (the extension has no lock file: it has no packages of its own)
- `android/app/build.gradle`: `versionName`, and `versionCode`, which is the version as one number (2.13.0 is 2013000, 2.13.1 is 2013001)
- `CHANGELOG.md`: a section for the version (the release's notes come from it)

The release has no APK, and so stays a draft, when the app's version is not the tag's. It stops before signing when `Cargo.toml`'s version is not the tag's, and when
`editors/vscode/package.json`'s is not (the `vsix` job checks the extension's too, before it builds). The extension is released
with the program under the same number, and the packages for a platform have that program inside. The universal package has
none: it works with any installed program from `MIN_DRIVER_VERSION` (`editors/vscode/src/program.ts`) on. Raise that
constant only when the extension needs a newer driver.

## What the release holds

- `code-arena-VERSION-RID.tar.gz` (`.zip` on Windows) for each system: what `install.sh`, `install.ps1`, `code-arena
  update` and `scripts/mirror-release.sh` take, by that name only.
- `code-arena-vscode-VERSION-TARGET.vsix`: the VS Code extension with the program inside, for each of `linux-x64`,
  `linux-arm64`, `alpine-x64`, `alpine-arm64`, `darwin-x64`, `darwin-arm64`, `win32-x64` and `win32-arm64`; and
  `code-arena-vscode-VERSION.vsix`, the same without a program, for any other system. They are listed in `SHA256SUMS` and
  signed with it like the rest, and no installer or updater takes one for a Code Arena package (`scripts/install-test.sh`
  has them in its made-up release).
- `code-arena-android-VERSION.apk`: the Android app, signed with the app's key and listed in `SHA256SUMS` like the rest. No
  installer or updater takes it.
- `install.sh`, `install.ps1`, `SHA256SUMS`, `SHA256SUMS.sig`.
- The package-manager assets, made by the `packages` job from the archives (no compiling), each listed in `SHA256SUMS`
  and so signed with it:
  `code-arena_VERSION_amd64.deb`, `code-arena_VERSION_arm64.deb` (`scripts/build-deb.sh`),
  `code-arena-VERSION-1.x86_64.rpm`, `code-arena-VERSION-1.aarch64.rpm` (`scripts/build-rpm.sh`) and
  `code-arena-packaging-VERSION.tar.gz` (`scripts/package-manifests.sh`: the manifests for winget, Homebrew, Scoop,
  Chocolatey, the AUR, Nix, the rpm spec and the dnf repo file, with the archives' hashes filled in).
  None of these names is a program archive's (`code-arena-VERSION-RID.tar.gz`), so no installer or updater takes one for it.

### The asset list, exactly (27 assets from 2.13.0; 18 from 2.1.0; 13 before)

| Asset | Count |
| --- | --- |
| `code-arena-VERSION-{linux-x64,linux-arm64,linux-x64-static,linux-arm64-static,osx-x64,osx-arm64}.tar.gz` | 6 |
| `code-arena-VERSION-{win-x64,win-arm64}.zip` | 2 |
| `code-arena-vscode-VERSION.vsix` | 1 |
| `code-arena-vscode-VERSION-{linux-x64,linux-arm64,alpine-x64,alpine-arm64,darwin-x64,darwin-arm64,win32-x64,win32-arm64}.vsix` | 8 |
| `code-arena-android-VERSION.apk` | 1 |
| `install.sh`, `install.ps1` | 2 |
| `SHA256SUMS`, `SHA256SUMS.sig` (the signature only once a key is set) | 2 |
| `code-arena_VERSION_amd64.deb`, `code-arena_VERSION_arm64.deb` | 2 |
| `code-arena-VERSION-1.x86_64.rpm`, `code-arena-VERSION-1.aarch64.rpm` | 2 |
| `code-arena-packaging-VERSION.tar.gz` | 1 |

`scripts/release-complete.sh` has this list, and `scripts/release-test.sh` holds it against the build matrix: change both
when a file is added. The `packages` job needs only the `build` jobs; when it fails, the release stays a draft as with
any other. `SHA256SUMS` is made last, over every `code-arena-*` and `code-arena_*` file and the two install scripts.

The `vsix` job needs the `build` jobs, as `packages` does: it takes `code-arena` out of their archives and compiles no
program (`scripts/vsix-all.sh`). `linux-*` and `alpine-*` get the program of the `linux-*-static` archives, which `install.sh`
also takes on musl or an older glibc. When an archive is missing, the packages of the other systems are made all the same,
and the job fails, so that "Re-run failed jobs" makes it again with the build that failed. The `release` job run again alone
takes the packages the `vsix` job left.

Releases up to 1.8.2 had six `code-arena-vscode-VERSION-TARGET.vsix` files, those from 2.0.0 to 2.12 the universal one alone.
`scripts/release-complete.sh` wants the eight only from 2.13.0 on, and the APK too.

## The package managers

Nothing is pushed to winget, Chocolatey or the AUR by the release; `packages.yml` puts it into the apt, dnf, Homebrew and
Scoop repositories afterwards, and then installs and upgrades it with each of the four. `packaging/TOOL/README.md` says how each is updated and submitted,
`docs/packaging-owner-steps.md` what only the owner can do, and `docs/install.md` what users type. By hand, for a
release `VERSION` whose archives and `SHA256SUMS` are in `dist/`:

    sh scripts/package-manifests.sh VERSION dist/SHA256SUMS      # dist/packaging/{winget,homebrew,scoop,chocolatey,aur,nix,rpm,...}
    sh scripts/build-deb.sh VERSION                              # dist/code-arena_VERSION_{amd64,arm64}.deb
    sh scripts/build-rpm.sh VERSION                              # dist/code-arena-VERSION-1.{x86_64,aarch64}.rpm (needs rpmbuild)
    sh scripts/build-apt-repo.sh dist apt                        # the apt tree; CODE_ARENA_APT_KEY_ID=... signs it
    sh scripts/packaging-test.sh                                 # all of it against a made-up release

## Packages by hand

    sh scripts/vsix-all.sh dist dist               # all nine .vsix, from the archives in dist/
    make vsix                                      # editors/vscode/code-arena-vscode-VERSION.vsix, no program inside
    sh scripts/vsix-check.sh editors/vscode/code-arena-vscode-VERSION.vsix
    sh scripts/vsix-all-test.sh                    # the packaging checks: shape, refusals, same bytes

## The registries (not done by CI: no secrets or accounts there)

Nothing is published to a registry by the release. The steps are yours, with your publisher id and tokens:

1. Visual Studio Marketplace: a publisher with the id in `editors/vscode/package.json` (`publisher`), a personal
   access token, then `npx @vscode/vsce publish --packagePath FILE` for each of the nine `.vsix` files.
   Re-read the Marketplace's terms before the first publish (an extension with a native program inside).
2. Open VSX: an Eclipse account and the signed Publisher Agreement, a namespace, a token, then
   `npx ovsx publish --packagePath FILE --pat TOKEN` for each.

The exact commands, the names and what to try first are in [vscode-publishing.md](vscode-publishing.md).
