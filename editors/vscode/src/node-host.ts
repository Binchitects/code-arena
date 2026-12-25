// The Node pieces the host core takes by parameter: spawn, `--version`, where the program is on this machine.
import { execFile, spawn } from "node:child_process";
import { accessSync, chmodSync, closeSync, constants, existsSync, openSync, readSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { join, posix, win32 } from "node:path";
import { Child } from "./host";
import { Found, InsideGone, findProgram, programFits, programName } from "./program";
import { parseVersion } from "./protocol";

// No shell is used, so a program path with spaces (C:/Users/Ann Lee/.../code-arena.exe) needs no quoting, and
// windowsHide keeps a console window from flashing. kill() ends a Windows process by its handle (TerminateProcess);
// nothing here needs a POSIX signal.
export function nodeSpawn(cmd: string, args: string[], cwd: string): Child {
  const p = spawn(cmd, args, { cwd, stdio: ["pipe", "pipe", "pipe"], windowsHide: true });
  p.stdout?.setEncoding("utf8");
  p.stderr?.setEncoding("utf8");
  // A write to a process that already ended must not crash the extension host.
  p.stdin?.on("error", () => undefined);
  // "close", not "exit": by then the last lines of stdout (a refusal before the exit) have been delivered.
  return {
    write: (s) => void p.stdin?.write(s),
    end: () => p.stdin?.end(),
    onStdout: (cb) => p.stdout?.on("data", cb),
    onStderr: (cb) => p.stderr?.on("data", cb),
    onExit: (cb) => p.on("close", (code) => cb(code)),
    onError: (cb) => p.on("error", cb),
    kill: () => void p.kill(),
  };
}

export function nodeVersion(cli: string): Promise<string> {
  return new Promise((resolve, reject) => {
    execFile(cli, ["--version"], { timeout: 10000, windowsHide: true }, (err, stdout) => {
      if (err) return reject(err);
      const v = parseVersion(stdout);
      if (v === null) return reject(new Error("`--version` did not print a version"));
      resolve(v);
    });
  });
}

/** Whether `p` is a file (a folder called code-arena on PATH is not a program). */
export function isFile(p: string): boolean {
  try {
    return statSync(p).isFile();
  } catch {
    return false;
  }
}

/**
 * The program: the setting, else the one inside the extension (`inside` is its folder), else PATH, else the install
 * folders (see program.ts).
 */
export function nodeFindProgram(
  setting: string,
  platform: string = process.platform,
  env: Record<string, string | undefined> = process.env,
  inside?: string,
  arch: string = process.arch,
): Found | null {
  // One inside that is another system's is none: the search goes on as in the package without a program.
  // Joined as findProgram joins it (by the platform asked about), or the two would not be the same path.
  const own = inside ? (platform === "win32" ? win32 : posix).join(inside, programName(platform)) : null;
  const found = findProgram(setting, { platform, env, home: homedir(), inside }, (p) => isFile(p) && (p !== own || fits(p, platform, arch)));
  if (found?.how === "inside" && platform !== "win32") makeRunnable(found.path);
  return found;
}

/** A package unpacked by a tool that drops the files' modes leaves a program that cannot be started: it is put right. */
function makeRunnable(file: string): void {
  try {
    accessSync(file, constants.X_OK);
  } catch {
    try {
      chmodSync(file, 0o755);
    } catch {
      /* not ours to change: the start fails, and the view says "permission denied" */
    }
  }
}

/**
 * Why a package with a program inside (the file beside it says so) has none for this system: the program is there no
 * more, or it is another system's (VS Code installs any package from a file). Null: it has one, or never had.
 */
export function nodeInsideGone(inside: string, platform: string = process.platform, arch: string = process.arch): InsideGone | null {
  if (!isFile(join(inside, "installed-by"))) return null;
  const own = join(inside, programName(platform));
  if (isFile(own)) return fits(own, platform, arch) ? null : "foreign";
  return isFile(join(inside, programName(platform === "win32" ? "linux" : "win32"))) ? "foreign" : "lost";
}

/** Whether the file is a program of this system, by its first bytes; one that cannot be read is left to say so at its start. */
function fits(file: string, platform: string, arch: string): boolean {
  const head = new Uint8Array(20);
  try {
    const fd = openSync(file, "r");
    try {
      readSync(fd, head, 0, head.length, 0);
    } finally {
      closeSync(fd);
    }
  } catch {
    return true;
  }
  return programFits(head, platform, arch);
}

export const nodeExists = (path: string): boolean => existsSync(path);
