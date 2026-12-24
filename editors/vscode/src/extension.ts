import * as vscode from "vscode";
import { readFileSync } from "node:fs";
import { Extension, activateSafely } from "./controller";
import { nodeExists, nodeFindProgram, nodeSpawn, nodeVersion } from "./node-host";

let ext: Extension | null = null;

/** Never throws: a failure to start is written to the "Code Arena" log and shown once (see activateSafely). */
export function activate(ctx: vscode.ExtensionContext): void {
  try {
    ext = activateSafely(vscode, ctx, {
      spawn: nodeSpawn,
      getVersion: nodeVersion,
      findProgram: (s) => nodeFindProgram(s),
      readFile: (p) => readFileSync(p, "utf8"),
      exists: nodeExists,
      platform: process.platform,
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
