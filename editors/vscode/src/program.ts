// Where the program is, which version the extension needs, and what to tell a person who has none. Pure: the Node
// pieces (the environment, the file test) are passed in, so every case runs without VS Code and on any system.
//
// The extension is a view over the `code-arena` program on the machine where the folder is (this computer, or the SSH
// host, WSL or container: the extension runs there as a workspace extension). The package for a platform has that
// program inside, of the extension's own version; the universal package has none and uses the installed one.
import * as path from "node:path";

/** The oldest `code-arena` driver this extension works with: `ide --stdio --client vscode` first shipped in 1.8.0. */
export const MIN_DRIVER_VERSION = "1.8.0";
/** The first version that has `code-arena update`; an older program is brought up to date by the install command. */
export const FIRST_WITH_UPDATE = "1.8.0";

/** The two install commands, exactly as README.md documents them. */
export const INSTALL_COMMAND_UNIX = "curl -fsSL https://github.com/Binchitects/code-arena/releases/latest/download/install.sh | sh";
export const INSTALL_COMMAND_WINDOWS = "irm https://github.com/Binchitects/code-arena/releases/latest/download/install.ps1 | iex";
/** The Install section of the project's README. */
export const INSTALL_PAGE_URL = "https://github.com/Binchitects/code-arena#install";

// ---- versions ----

interface Parsed {
  core: number[];
  pre: boolean;
}

function parse(v: string): Parsed | null {
  const m = /^v?(\d+)\.(\d+)\.(\d+)(?:\.\d+)*(-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/.exec(v.trim());
  if (!m) return null;
  return { core: [Number(m[1]), Number(m[2]), Number(m[3])], pre: m[4] !== undefined };
}

/** Negative, zero or positive as `a` is older than, the same as or newer than `b`; null when either is not a version. */
export function compareVersions(a: string, b: string): number | null {
  const x = parse(a);
  const y = parse(b);
  if (!x || !y) return null;
  for (let i = 0; i < 3; i++) if (x.core[i] !== y.core[i]) return x.core[i] < y.core[i] ? -1 : 1;
  if (x.pre !== y.pre) return x.pre ? -1 : 1;
  return 0;
}

/** Whether `found` is older than the oldest driver the extension works with (an unreadable version is not judged). */
export function isTooOld(found: string, min: string = MIN_DRIVER_VERSION): boolean {
  const c = compareVersions(found, min);
  return c !== null && c < 0;
}

// ---- where the extension runs ----

export type HostKind = "local" | "ssh" | "wsl" | "container" | "remote";

/** The kind of machine the extension runs on, from `vscode.env.remoteName` (undefined on this computer). */
export function hostKindOf(remoteName: string | undefined): HostKind {
  if (remoteName === undefined || remoteName === "") return "local";
  if (remoteName === "ssh-remote") return "ssh";
  if (remoteName === "wsl") return "wsl";
  if (remoteName === "dev-container" || remoteName === "attached-container") return "container";
  return "remote";
}

/** How a sentence names that machine: "Code Arena is not installed <where>". */
export const WHERE: Record<HostKind, string> = {
  local: "on this computer",
  ssh: "on the SSH host",
  wsl: "in WSL",
  container: "in the container",
  remote: "on the remote machine",
};

export type InstallOs = "unix" | "windows";
export const installOs = (platform: string): InstallOs => (platform === "win32" ? "windows" : "unix");
export const installCommand = (platform: string): string => (platform === "win32" ? INSTALL_COMMAND_WINDOWS : INSTALL_COMMAND_UNIX);

export const INSTALL_SENTENCE = "Install Code Arena on the machine where your folder is, then open this view.";

/** What the nocli state says, and the data the welcome view and the buttons use. */
export interface NoProgramView {
  kind: HostKind;
  os: InstallOs;
  command: string;
  /** "Code Arena is not installed on this computer." (or the SSH host, WSL, the container). */
  headline: string;
  /** The whole text of the state: the headline and the sentence every place says. */
  text: string;
}

export function noProgramView(platform: string, remoteName: string | undefined): NoProgramView {
  const kind = hostKindOf(remoteName);
  const headline = `Code Arena is not installed ${WHERE[kind]}.`;
  return { kind, os: installOs(platform), command: installCommand(platform), headline, text: `${headline} ${INSTALL_SENTENCE}` };
}

// ---- the version contract ----

/** What is said when the program that came with the extension is gone, and there is no other. */
export const LOST_TEXT = "The program that came with this extension is no longer there; a virus scanner may have taken it. Reinstall the Code Arena extension.";

/** What is said when the package installed here is another system's (a Windows one on Linux, say), and there is no other program. */
export const FOREIGN_TEXT =
  "This package of the Code Arena extension is made for another system, so the program inside it cannot run here. Install the extension's package for this system (the Extensions view picks it; of a release's files it is the one named for this system), or install Code Arena on this machine.";

/** What became of the program inside, where there is none to run: it is gone, or it is another system's. */
export type InsideGone = "lost" | "foreign";

/**
 * Whether a program's file, by its first bytes, is one this system starts. A package is installed from a file whatever
 * system it is for, and Linux hands a file it cannot start to the shell, which reads it as a script: so the program
 * inside is looked at before it is used. Linux is held to its processor; macOS and Windows start the other processor's
 * programs where they translate them, and say so themselves where they do not.
 */
export function programFits(head: Uint8Array, platform: string, arch: string): boolean {
  const at = (i: number, n: number): number => {
    let v = 0;
    for (let k = n - 1; k >= 0; k--) v = v * 256 + (head[i + k] ?? 0);
    return v;
  };
  if (platform === "win32") return at(0, 2) === 0x5a4d; // MZ
  if (platform === "darwin") return at(0, 4) === 0xfeedfacf;
  const machine = arch === "x64" ? 62 : arch === "arm64" ? 183 : -1;
  return at(0, 4) === 0x464c457f && head[4] === 2 && at(18, 2) === machine;
}

/** How the program inside the extension is brought up to date. */
export const INSIDE_HINT = "It comes with this extension, and VS Code updates the two together: update Code Arena in the Extensions view.";

/** How to bring Code Arena up to date on this machine: the real command of the program, and the install command. */
export function updateHint(platform: string, found: string | null, how?: FoundHow): string {
  if (how === "inside") return INSIDE_HINT;
  const cmd = installCommand(platform);
  const selfUpdates = found !== null && (compareVersions(found, FIRST_WITH_UPDATE) ?? -1) >= 0;
  return selfUpdates
    ? `Update it: run \`code-arena update\`, or run the install command again (${cmd}). If a package manager installed it (apt, dnf, brew, winget, scoop, choco), update it with that.`
    : `Update it: run the install command again (${cmd}). It replaces the installed version.`;
}

/** The words for a program older than the extension needs: the version found, the version needed, the update command. */
export function tooOldText(found: string, platform: string, remoteName: string | undefined, min: string = MIN_DRIVER_VERSION, how?: FoundHow): string {
  const where = WHERE[hostKindOf(remoteName)];
  return `Code Arena ${found} is installed ${where}, but this extension needs ${min} or newer. ${updateHint(platform, found, how)}`;
}

/** Whether updating the program fixes a protocol mismatch: only when the program's protocol is the older one. */
export const protocolNeedsProgramUpdate = (found: { protocol: number }, wanted: number): boolean => found.protocol < wanted;

/**
 * The words for a program that speaks another protocol than this extension does. A program on an older protocol is
 * updated; one on a newer protocol is the newer side, and it is the extension that needs updating.
 */
export function protocolText(
  found: { version?: string; protocol: number },
  wanted: number,
  platform: string,
  remoteName: string | undefined,
  how?: FoundHow,
): string {
  const where = WHERE[hostKindOf(remoteName)];
  const v = found.version ? `Code Arena ${found.version}` : "The Code Arena program";
  const said = `${v} installed ${where} speaks editor protocol ${found.protocol}, but this extension speaks ${wanted}.`;
  if (!protocolNeedsProgramUpdate(found, wanted)) return `${said} This extension is the older side: update the Code Arena extension in VS Code (Extensions view).`;
  return `${said} ${updateHint(platform, found.version ?? null, how)}`;
}

/** Whether a refusal the program itself wrote is about a mismatch (its words name the protocol or the version). */
export const isMismatchRefusal = (text: string): boolean => /protocol|version/i.test(text);

// ---- finding the program ----

export interface FindEnv {
  platform: string;
  /** The extension host's environment (PATH, CODE_ARENA_INSTALL_DIR, LOCALAPPDATA). */
  env: Record<string, string | undefined>;
  home: string;
  /** The folder in the extension that holds its program, where the package has one. */
  inside?: string;
}

export type FoundHow = "setting" | "inside" | "path" | "folder";
/** The program's file name. */
export const programName = (platform: string): string => (platform === "win32" ? "code-arena.exe" : "code-arena");
export interface Found {
  path: string;
  how: FoundHow;
}

const lookup = (env: Record<string, string | undefined>, name: string, win: boolean): string => {
  if (!win) return env[name] ?? "";
  const k = Object.keys(env).find((x) => x.toLowerCase() === name.toLowerCase());
  return k === undefined ? "" : (env[k] ?? "");
};

/** The folders install.sh, install.ps1, cargo and the package managers put it in, for a VS Code that has no shell PATH. */
export function installFolders(e: FindEnv): string[] {
  const win = e.platform === "win32";
  const p = win ? path.win32 : path.posix;
  const dirs: string[] = [];
  const own = lookup(e.env, "CODE_ARENA_INSTALL_DIR", win).trim();
  if (own !== "") dirs.push(own);
  if (win) {
    const local = lookup(e.env, "LOCALAPPDATA", win).trim();
    if (local !== "") dirs.push(p.join(local, "Programs", "code-arena"));
  }
  if (e.home !== "") dirs.push(p.join(e.home, ".code-arena", "bin"), p.join(e.home, ".local", "bin"), p.join(e.home, ".cargo", "bin"));
  if (win) {
    // winget (portable links), Scoop and Chocolatey shims, and a machine-wide install under Program Files.
    for (const k of ["ProgramFiles", "ProgramW6432"]) {
      const pf = lookup(e.env, k, win).trim();
      if (pf !== "") dirs.push(p.join(pf, "code-arena"), p.join(pf, "Code Arena"), p.join(pf, "WinGet", "Links"));
    }
    const local = lookup(e.env, "LOCALAPPDATA", win).trim();
    if (local !== "") dirs.push(p.join(local, "Microsoft", "WinGet", "Links"));
    const scoop = lookup(e.env, "SCOOP", win).trim();
    if (scoop !== "") dirs.push(p.join(scoop, "shims"));
    if (e.home !== "") dirs.push(p.join(e.home, "scoop", "shims"));
    const scoopGlobal = lookup(e.env, "SCOOP_GLOBAL", win).trim();
    if (scoopGlobal !== "") dirs.push(p.join(scoopGlobal, "shims"));
    const choco = lookup(e.env, "ChocolateyInstall", win).trim();
    if (choco !== "") dirs.push(p.join(choco, "bin"));
    const data = lookup(e.env, "ProgramData", win).trim();
    if (data !== "") dirs.push(p.join(data, "chocolatey", "bin"), p.join(data, "scoop", "shims"));
  } else {
    // Packages: apt, dnf and pacman (/usr/bin), a manual install (/usr/local/bin), Homebrew (Apple silicon, Intel
    // macOS, Linux), Nix (the user's profile, the default profile, NixOS).
    dirs.push("/usr/local/bin", "/opt/homebrew/bin", "/home/linuxbrew/.linuxbrew/bin", "/usr/bin");
    if (e.home !== "") dirs.push(p.join(e.home, ".nix-profile", "bin"));
    dirs.push("/nix/var/nix/profiles/default/bin", "/run/current-system/sw/bin");
  }
  return dirs;
}

/**
 * The program to run: the setting when it is set (taken as it is: a wrong one is reported, not passed over), else the
 * one inside the extension, which fits it and is updated with it, else the first `code-arena` (`code-arena.exe` on Windows) on PATH, else in the install folders. A relative or empty PATH
 * entry is skipped (the folder open in the editor must never supply the program).
 */
export function findProgram(setting: string, e: FindEnv, isFile: (p: string) => boolean): Found | null {
  const s = setting.trim();
  if (s !== "") return { path: s, how: "setting" };
  const win = e.platform === "win32";
  const p = win ? path.win32 : path.posix;
  const exe = programName(e.platform);
  const onPath = lookup(e.env, "PATH", win)
    .split(win ? ";" : ":")
    .map((d) => (win ? d.trim().replace(/^"(.*)"$/, "$1") : d))
    .filter((d) => d !== "" && p.isAbsolute(d));
  const seen = new Set<string>();
  const inside: [string, FoundHow][] = e.inside ? [[e.inside, "inside"]] : [];
  const tries: [string, FoundHow][] = [...inside, ...onPath.map((d): [string, FoundHow] => [d, "path"]), ...installFolders(e).map((d): [string, FoundHow] => [d, "folder"])];
  for (const [dir, how] of tries) {
    const f = p.join(dir, exe);
    if (seen.has(f)) continue;
    seen.add(f);
    let ok = false;
    try {
      ok = isFile(f);
    } catch {
      ok = false;
    }
    if (ok) return { path: f, how };
  }
  return null;
}
