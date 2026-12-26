# Supply chain

What is checked on the dependencies, how a release is built, and what is not done yet. Nothing here is a claim about
a result that was not measured; where a check has not run yet, the page says so.

## What is checked

### Dependencies (`deny.toml`, the "Dependencies" job in `.github/workflows/ci.yml`)

`cargo-deny` runs on every push and pull request. The job installs the toolchain named in `rust-toolchain.toml`, then a
pinned version of `cargo-deny` (`CARGO_DENY_VERSION` in `ci.yml`, cached by that version) and runs `cargo deny --locked
check`. The project's Docker action was used first and was replaced: it runs rustup inside a musl container, where the
`rust-toolchain.toml` override named `1.100.0-x86_64-unknown-linux-musl`, a toolchain that was not installed, so every
run failed before it checked anything. It checks four things:

- **Advisories.** Packages in `Cargo.lock` against the RustSec advisory database; yanked versions are a warning.
- **Licences.** Every package must offer at least one licence from the list in `deny.toml` (MIT, Apache-2.0, BSD-2-Clause,
  BSD-3-Clause, BSL-1.0, CC0-1.0, ISC, MPL-2.0, Unicode-3.0, Zlib). The list was computed from the licence field of each
  package in `Cargo.lock` as it stood when `deny.toml` was written (627 packages: 604 from crates.io, 23 from this
  repository's own paths, among them `third_party/`). Two packages carry a copyleft licence as one choice among
  several (`self_cell`: Apache-2.0 or GPL-2.0-only; `r-efi`: MIT, Apache-2.0 or LGPL-2.1-or-later), so those licences
  are not allowed. MPL-2.0 is allowed because seven packages (among them `resvg`, `usvg`, `im`) carry it and nothing
  else; it is file-level copyleft, which matters only to someone who changes those packages' files.
- **Bans.** Two versions of one package are reported as a warning, not a failure. See "Duplicate versions" below.
- **Sources.** Packages must come from crates.io or from a path in this repository. Git dependencies are refused.

### Duplicate versions

`Cargo.lock` has 60 packages in two or more versions. `thiserror` 1.0.69 is the one that was reported by name; it is
wanted by the window and graphics stack (calloop, naga, wgpu-core, wgpu-hal, smithay-client-toolkit, gpu-allocator,
hassle-rs and the android-activity, jni and ndk packages) and by the bridge of the Android app (`crates/ca-phone-jni`,
through `jni` 0.21.1), and `deny.toml` lists it (and `thiserror-impl`) under `skip` with that reason. The app's library
is looked at by itself: `scripts/phone-tree.sh` fails when a package of the computer's own is in it. The others are of the same kinds and are left as
warnings, not hidden one by one: the window stack pinned to older releases (`wgpu` 22, `winit` through `floem-winit`,
`smithay-client-toolkit` 0.18 and 0.20, `calloop`, `wayland-protocols`, `ttf-parser` in four versions, `fontdb`,
`rustybuzz`, `png`, `zune-*`, `objc2`, `ndk`), the Windows API crates (`windows-sys` in six versions, `windows-targets`
and the `windows_*` packages), and ordinary major steps (`rand` 0.9 and 0.10, `getrandom`, `hashbrown`, `syn`,
`bitflags`, `base64`, `rustix`, `linux-raw-sys`). They go as `floem` moves to newer releases; none is a finding by
itself. Whether `cargo-deny` agrees with this list is only known from the job's first run.

### The Android app

`android/` is built by the runner's own Gradle and Android SDK (there is no Gradle wrapper in the repository: its jar is a file
nobody can read). In the app are, beside our own code:

- the Rust packages of the engine (`crates/ca-phone`, `crates/ca-phone-jni`), from the same `Cargo.lock` and under the same checks
  as the program's. The bridge to Java asks for `jni` 0.21.1, a version that was in `Cargo.lock` before through the window's
  packages. `scripts/phone-tree.sh` fails when a package of the computer's own is among them;
- the page's npm packages, as in the IDE's page;
- one Java library, `com.google.zxing:core` 3.5.4 (Apache-2.0), which reads the pairing code from the camera's picture. Its licence is
  shown in the app. `android.yml` fails when the app has any other library, or this one in another version.

The Android plugin for Gradle and JUnit take part in the build and the tests and are not in the app. Gradle fetches these from Google's
and Maven Central's repositories and its own plugin portal, by their versions; their hashes are not kept in the repository. Dependabot is told to look for newer ones (below); it has not run yet, so whether it finds the plugin, which is named in `settings.gradle`, is not known.

### Dependabot

`.github/dependabot.yml` groups each ecosystem (cargo, the web page's npm, the extension's npm, GitHub Actions, the Android
app's Gradle) into one pull request, each on a weekday of its own, with one open at a time, so that a week does not open
five or more at once. Security updates are opened by GitHub apart from this schedule, but not for Gradle: GitHub finds
those only in a list of dependencies sent to it, and none is sent. A newer version of the app's library or of the Android
plugin is not taken by itself: `android.yml` names the one with its version and `scripts/android-gradle.sh` the Gradle the
other wants, so its check may be red until somebody has looked at it.

### Status of this check

`deny.toml` was written and validated as TOML, but `cargo-deny` is not in the project's build image and could not run
where it was written or where the workflow was changed (the YAML was parsed, nothing more). The CI job is its first real run, so the job is set to `continue-on-error: true`: a finding is
shown but does not fail the build. After the first green run, remove that line in `ci.yml`. Expect the first run to
need small corrections (an advisory to review, a licence spelling such as `MPL-2.0+` in a package's metadata that the
tool reads differently from this file).

### Other checks that already exist

- `Cargo.lock` is committed, and CI and the release build with `--locked`, so the versions built are the versions in
  the file.
- `web/package-lock.json` is committed and the web page is built with `npm ci`. The VS Code extension has no packages of
  its own.
- Crates copied into `third_party/` to carry a small fix each have a folder README that says what was changed and why.
- Release downloads are checked by the installers against `SHA256SUMS` (see below).

## How a release is built

A tag `vX.Y.Z` starts `.github/workflows/release.yml` (steps in `docs/releasing.md`):

1. Each target is built on a GitHub-hosted runner with `cargo build --release --locked`, with the toolchain named in
   `rust-toolchain.toml`.
2. The program's tests run in the same job, but a failing test is shown and does not stop the package from being built.
   CI on the same commit is the gate, not the release job.
3. The Android app is built unsigned, for arm64 alone, in a job that has no secret. The release job signs it with the app's key, from
   a secret of the `release` environment, and takes it among the files only when it is no debug build, has the app's id and the tag's
   version, and every signature on it is by the certificate in `keys/android-cert.pem` (`scripts/android-sign.sh`). There is no other
   key to fall back on: without the secret there is no APK, and without the APK the release stays a draft.
4. The release job checks that `Cargo.toml` and the extension's `package.json` carry the tag's version, collects the
   packages and the VS Code extension packages (the program in one is the archive's own file, not a second build:
   `scripts/vsix-all.sh`), and writes `SHA256SUMS` over them, the APK and the two installers.
5. When `keys/release-keys.pem` holds a public key, `SHA256SUMS` is signed with the matching private key kept in a
   repository secret (read through the protected `release` environment), and the signature is checked against the
   public key before upload. The installers check that signature.
6. The files are uploaded to the GitHub release.

## Updates by themselves (`update.auto`)

A program that replaces itself with nobody looking is worth attacking, so:

- From GitHub or an Arena's mirror it is installed without a click only when `SHA256SUMS.sig` is a signature by the
  release key inside the running program over the exact `SHA256SUMS`, and the archive has the SHA-256 written there. With no
  key in the program it is fetched and checked against `SHA256SUMS`, nothing of it is run, and it waits for a click, at
  which the list is read anew.
- From an Arena that serves builds: only when they are signed and the Arena's signing CA is kept beside the program.
- Only a version newer than the one running and the one on the disk, and no pre-release. So a release that was signed
  once cannot be used to bring back an older one.
- The new program is started with `--version`, first where it was unpacked, then in its place; if it does not say its
  version, the one before is put back.
- Only where the program and its folder are yours alone: in a folder that other users of the computer can write,
  any of them could put a link or a program of theirs where the update's files go, and nothing is installed by itself.
- `tar` (`/usr/bin/tar`, `/bin/tar`) and, on Windows, PowerShell (under `%SystemRoot%`) are started from the system's
  own folders, not as whichever program of that name comes first on the search path; only where they are in none of
  these places are they started by name.
- By package managers: their own command for this one package, with their own checks. Commands are fixed lists of
  words, never a line of shell put together from what was downloaded; the one that needs root goes through the
  system's own dialog (`pkexec`), from a click only.
- The .deb brings `/etc/apt/apt.conf.d/51code-arena`, which lets `unattended-upgrades` take Code Arena's own repository
  where the administrator has turned that on. It is a conffile, it names this repository alone (origin, label, suite and
  site must all match), and the package has no script that is run as root. It does mean that, there, whoever holds the
  key of the package repositories can bring a new version to the system with nobody clicking.

## What is not done yet

- **No signing key is published.** `keys/release-keys.pem` is empty, so releases are currently not signed. The checksums
  protect against a damaged download, not against someone who can replace both the archive and `SHA256SUMS`. For that
  reason a Code Arena without the key never installs a release from GitHub without a click (see below). How the owner
  makes the key is in `docs/releasing.md`.
- **The Android app has no key yet.** `keys/android-cert.pem` is empty, and until the owner has made the key (`docs/releasing.md`) no
  release from 2.13.0 on can be published.
- **What builds the Android app is not checked by hash.** Gradle and the SDK are the runner's own, and what Gradle fetches is taken
  by its version.
- **No SBOM.** No software bill of materials is generated or attached to releases.
- **No build provenance attestations.** Releases carry no attestation that links an archive to the commit and workflow
  that built it.
- **Actions are pinned by version tag, not by commit.** A moved tag would change what runs. Dependabot asks for
  newer versions of them (above); pinning by commit hash is not set up.
- **The release does not wait for tests.** See step 2 above.
- **Windows and macOS packages are not signed** with Authenticode or an Apple developer identity.
- **No reproducibility claim.** Two builds of the same tag have not been compared byte for byte.
- **The advisory check covers Rust packages only.** The npm packages of `web/` are not audited by this job.

## Reporting a problem

No security contact is published yet. Until `SECURITY.md` exists, open a GitHub issue that says only that you have a
security report, without details, and a maintainer will arrange a private channel.

## Advisories accepted for now

The first run of `cargo deny` that read the advisory database (cargo-deny 0.18.9) found nine things. Four were
fixed by updating: `serde_json` to 1.0.157 (three advisories) and `rusqlite` to 0.41.1, which brings the fixed SQLite
(`libsqlite3-sys` 0.39.1). The rest have no safe upgrade and are listed in `deny.toml` with a reason each:

- `bincode` 1.3.3 (unmaintained): only the code index's own cache file uses it.
- `chrono` (flagged unmaintained, no flaw reported): dates and times in five crates.
- `im` 15.1.0 (unmaintained; an aliasing flaw in `OrdSet`, which is not used) and `sized-chunks` 0.6.5 (a panic-safety
  flaw in the structures `im::Vector` is built on): the native IDE needs `im::Vector` because floem's lists do.

None of them is a flaw this program is known to reach. Each is to be removed from `deny.toml` when its package is
replaced. The job is not yet blocking: it is made blocking after one run that passes.
