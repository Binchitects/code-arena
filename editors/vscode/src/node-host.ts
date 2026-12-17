// The Node pieces the host core takes by parameter: spawn, `--version`, where the bundled program is.
import { execFile, spawn } from "node:child_process";
import { existsSync } from "node:fs";
import { join } from "node:path";
import { Child } from "./host";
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

/** `cliPath` when set, else the bundled program (bin/<platform>-<arch>/ first, then bin/); null when none exists. */
export function resolveCli(
  setting: string,
  extensionPath: string,
  platform: string,
  arch: string,
  exists: (p: string) => boolean = existsSync,
): string | null {
  const s = setting.trim();
  if (s !== "") return s;
  const exe = platform === "win32" ? "code-arena.exe" : "code-arena";
  for (const p of [join(extensionPath, "bin", `${platform}-${arch}`, exe), join(extensionPath, "bin", exe)]) {
    if (exists(p)) return p;
  }
  return null;
}
