import * as vscode from "vscode";
import { accessSync, chmodSync, constants, readFileSync } from "node:fs";
import { Extension, createExtension } from "./controller";
import { nodeSpawn, nodeVersion, resolveCli } from "./node-host";

let ext: Extension | null = null;

export function activate(ctx: vscode.ExtensionContext): void {
  ext = createExtension(vscode, ctx, {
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
}

export function deactivate(): Promise<void> {
  return ext ? ext.stop() : Promise.resolve();
}
