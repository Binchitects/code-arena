# Windows installer (MSI)

`code-arena-VERSION-win-x64.msi` is an optional asset of a release, for IT teams that deploy with Group Policy, Intune or
`msiexec`. The zip, `install.ps1`, winget, Scoop and Chocolatey remain the ways for everyone else. It holds
`code-arena.exe`, `code-arena-ide.exe` (when the build has it) and the licence. There is no arm64 MSI yet.

**Status: written and tested for its shape on Linux, never built or run on Windows.** "What is verified" below says exactly
what. Use it on a test machine first, with the checklist at the end.

## What it does

| | |
|---|---|
| Where | per machine (default): `C:\Program Files\Code Arena`; per user: `%LOCALAPPDATA%\Programs\Code Arena` |
| Scope | asked on the install's page; silent: `ALLUSERS=1` (machine) or `ALLUSERS=2 MSIINSTALLPERUSER=1` (this user) |
| PATH | the install folder is added, to the system's PATH (machine) or the user's (user); taken out on uninstall |
| Start menu | a "Code Arena" shortcut (the window, `code-arena-ide.exe`) |
| Explorer | "Open in Code Arena" on folders: the feature `Associations`, **off** unless asked for |
| Upgrade | a newer MSI replaces the installed one in place (same UpgradeCode, `MajorUpgrade`); an older one is refused |
| Uninstall | Settings, Apps, or `msiexec /x`; removes files, PATH entry, shortcut and the Explorer items |
| Restart | never asked for (`REBOOT=ReallySuppress`, Restart Manager off) |

The MSI's version is the release's `x.y.z` followed by `.0` (`2.15.0` is `2.15.0.0`); a pre-release's suffix is left off.
`scripts/build-msi.sh --version 2.15.0` prints it. The UpgradeCode is `229c3a96-615b-4f81-be0f-a9c6ee057e17` and must
never change (`scripts/msi-test.sh` pins it).

## Silent installs

```
msiexec /i code-arena-2.15.0-win-x64.msi /qn /norestart ALLUSERS=1
msiexec /i code-arena-2.15.0-win-x64.msi /qn /norestart ALLUSERS=2 MSIINSTALLPERUSER=1
msiexec /i code-arena-2.15.0-win-x64.msi /qn /norestart ALLUSERS=1 ADDLOCAL=Program,Path,StartMenu,Associations
msiexec /i code-arena-2.15.0-win-x64.msi /qn /norestart ALLUSERS=1 ADDLOCAL=Program
msiexec /x code-arena-2.15.0-win-x64.msi /qn /norestart
```

- Features (`ADDLOCAL`, comma-separated): `Program` (required), `Path`, `StartMenu`, `Associations` (off unless listed).
  Without `ADDLOCAL` the first three are installed. The parent `Main` may be named too.
- A folder of your own: `APPLICATIONFOLDER="D:\Tools\Code Arena"`.
- A log: `/l*v code-arena-msi.log`.
- Upgrade: run the newer MSI the same way; no uninstall first. Keep the scope the same as the first install: a machine
  install is not upgraded by a per-user one.

## What to know

- `code-arena update` replaces its own program, which it cannot in `Program Files` without administrator rights. For a
  machine install, update with the next MSI. (The program does not yet know it was installed by an MSI, so it does not
  say so in its own messages.)
- `code-arena install` and the MSI both offer shortcuts and Explorer items; use one of them, not both. `code-arena
  uninstall` before removing the MSI takes away what `code-arena install` added.
- The MSI is signed with Authenticode only when the repository has the secrets `CODE_ARENA_WINDOWS_CERT` (a code
  signing `.pfx`, base64) and `CODE_ARENA_WINDOWS_CERT_PASSWORD`. **Today it has none: the MSI is unsigned**, and
  SmartScreen warns on a download. The zip's programs are unsigned as well ([supply-chain.md](supply-chain.md)). The MSI
  is in `SHA256SUMS`, which is signed with the release key, like every other file.
- The MSI is optional for a release: the job `msi` in `release.yml` may fail or not run, and the release still becomes
  public, as `scripts/release-complete.sh` does not list it. An MSI missing from a release means that job failed: look at
  the run.

## What is verified, and what is not

Verified (`sh scripts/msi-test.sh`, Linux, in CI): `Package.wxs` is well-formed XML; has the pinned UpgradeCode,
`MajorUpgrade`, a per-user/per-machine scope, a PATH entry for each scope, a shortcut, a feature for Explorer's items that
is off by default, and no dangling component references; the MSI's version is derived from `Cargo.toml`; `release.yml`'s
job `msi` exists, is `continue-on-error`, runs on Windows and is waited for but never required; `release-complete.sh`
asks for exactly the files it asked for before, none of them the MSI.

**Not verified** (no Windows here): that `wix build` accepts the source (the WiX v4 names, the `WixUI_Advanced` dialogs
and their `APPLICATIONFOLDER` convention, `HKMU`, the scope conditions on the PATH components); that the workflow's steps
run (WiX's install, the extension, signtool's path on the runner, the Git Bash quoting of `//f`); that the MSI installs,
upgrades or uninstalls; the scope switch in the dialog; the PATH entry; the shortcut; the Explorer items; signing.
The first release with the job may well fail at `wix build`: it costs nothing (it is optional); fix it from the log.

## Manual verification checklist (a Windows 11 VM, a snapshot before each step)

Build it: `scripts/build-msi.sh VERSION code-arena-VERSION-win-x64.zip` with `wix` installed, or take the release's asset.

1. `signtool verify /pa file.msi` (only if signed); `Get-FileHash` equals the line in `SHA256SUMS`.
2. Double-click, elevated: the page offers "Just for me / For all users"; choose all users; the custom page offers the
   four features, `Associations` unticked. Finish. No restart asked.
3. `C:\Program Files\Code Arena` holds `code-arena.exe`, `code-arena-ide.exe`, `LICENSE`. A new terminal: `code-arena
   --version` works; `echo $env:Path` (system) ends with the folder. Start menu has "Code Arena" and it opens the window.
   Settings, Apps lists Code Arena, with the publisher and the icon. Right-click a folder: no "Open in Code Arena".
4. Install the same MSI again with `ADDLOCAL=...,Associations` (`/qn`): the folder menu now offers the item, and it
   opens that folder.
5. Upgrade: install the next release's MSI over it, `/qn`: one entry in Apps, the new version, the same folder, PATH has
   the folder once. An older MSI over a newer: refused with the message.
6. Running: start the window, then upgrade: no restart asked, and the new version is in place afterwards (note whether
   the window was closed or the files replaced at the next start).
7. Uninstall from Apps, then `msiexec /x`: the folder is gone, the PATH entry is gone, no shortcut, no Explorer item,
   `HKLM\Software\Binchitects` and `HKCU\...` empty. The user's `%APPDATA%\code-arena` is left.
8. Per user: as a standard user (no elevation), or `/qn ALLUSERS=2 MSIINSTALLPERUSER=1`: the folder is in
   `%LOCALAPPDATA%\Programs`, PATH of the user only, no UAC prompt, and the uninstall is clean too.
9. `msiexec /i ... /qn /l*v log.txt` as SYSTEM (`psexec -s`): exit code 0 (or 3010 is a bug: no restart is expected).
10. Coexistence: install the zip with `install.ps1` first, then the MSI: note what the PATH holds and which one runs.
