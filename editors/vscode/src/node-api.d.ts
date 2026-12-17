// The few Node pieces the extension uses (no @types/node on disk).
declare var process: { platform: string; arch: string; env: Record<string, string | undefined>; execPath: string };
declare var Buffer: { byteLength(s: string, enc: string): number };
declare function setTimeout(fn: () => void, ms: number): unknown;
declare function clearTimeout(h: unknown): void;
declare namespace NodeJS { }

declare module "node:child_process" {
  interface Readable {
    setEncoding(enc: string): void;
    on(ev: "data", cb: (chunk: string) => void): void;
  }
  interface Writable {
    write(s: string): boolean;
    end(): void;
    on(ev: "error", cb: (e: Error) => void): void;
  }
  interface ChildProcess {
    stdin: Writable | null;
    stdout: Readable | null;
    stderr: Readable | null;
    on(ev: "close", cb: (code: number | null, signal: string | null) => void): void;
    on(ev: "error", cb: (e: Error) => void): void;
    kill(sig?: string): boolean;
  }
  export function spawn(cmd: string, args: string[], opts: { cwd?: string; stdio?: string[]; windowsHide?: boolean }): ChildProcess;
  export function execFile(
    cmd: string,
    args: string[],
    opts: { timeout?: number; windowsHide?: boolean },
    cb: (err: (Error & { code?: unknown }) | null, stdout: string, stderr: string) => void,
  ): unknown;
}
declare module "node:fs" {
  export function existsSync(p: string): boolean;
  export function chmodSync(p: string, mode: number): void;
  export function accessSync(p: string, mode?: number): void;
  export const constants: { X_OK: number };
  export function readFileSync(p: string, enc: "utf8"): string;
}
declare module "node:path" {
  export function join(...parts: string[]): string;
}
