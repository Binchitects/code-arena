import * as vscode from "vscode";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { Extension, activateSafely } from "./controller";
import { besideOld } from "./old-extension";
import { nodeExists, nodeFindProgram, nodeProgramLost, nodeSpawn, nodeVersion } from "./node-host";

let ext: Extension | null = null;

/** Never throws: a failure to start is written to the "Code Arena" log and shown once (see activateSafely). */
export function activate(ctx: vscode.ExtensionContext): void {
  try {
    const inside = join(ctx.extensionPath, "bin");
    const start = (): Extension | null =>
      activateSafely(vscode, ctx, {
        spawn: nodeSpawn,
        getVersion: nodeVersion,
        findProgram: (s) => nodeFindProgram(s, process.platform, process.env, inside),
        programLost: () => nodeProgramLost(inside),
        readFile: (p) => readFileSync(p, "utf8"),
        exists: nodeExists,
        platform: process.platform,
      });
    besideOld(vscode, ctx, start, (e) => {
      ext = e;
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
