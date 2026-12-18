import * as vscode from "vscode";
import { accessSync, chmodSync, constants, readFileSync } from "node:fs";
import { Extension, activateSafely } from "./controller";
import { nodeSpawn, nodeVersion, resolveCli } from "./node-host";

let ext: Extension | null = null;

/** Never throws: a failure to start is written to the "Code Arena" log and shown once (see activateSafely). */
export function activate(ctx: vscode.ExtensionContext): void {
  try {
    ext = activateSafely(vscode, ctx, {
      spawn: nodeSpawn,
      getVersion: nodeVersion,
      resolveCli: (s, p, plat, arch) => resolveCli(s, p, plat, arch),
      readFile: (p) => readFileSync(p, "utf8"),
      chmodExec: (p) => chmodSync(p, 0o755),
      isExecutable: (p) => {
        try {
          accessSync(p, constants.X_OK);
          return true;
        } catch {
          return false;
        }
      },
      platform: process.platform,
      arch: process.arch,
    });
  } catch {
    ext = null;
  }
}

export function deactivate(): Promise<void> {
  const e = ext;
  ext = null;
  return e ? e.stop().catch(() => undefined) : Promise.resolve();
}
