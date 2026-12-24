// The Node pieces the host core takes by parameter: spawn, `--version`, where the program is on this machine.
import { execFile, spawn } from "node:child_process";
import { existsSync, statSync } from "node:fs";
import { homedir } from "node:os";
import { Child } from "./host";
import { Found, findProgram } from "./program";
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

/** The program on this machine: the setting, else PATH, else the install folders (see program.ts). Never the extension's own folder. */
export function nodeFindProgram(setting: string, platform: string = process.platform, env: Record<string, string | undefined> = process.env): Found | null {
  return findProgram(setting, { platform, env, home: homedir() }, isFile);
}

export const nodeExists = (path: string): boolean => existsSync(path);
