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
  export const constants: { X_OK: number };
  export function accessSync(path: string, mode: number): void;
  export function chmodSync(path: string, mode: number): void;
  export function openSync(path: string, flags: string): number;
  export function readSync(fd: number, into: Uint8Array, offset: number, length: number, position: number): number;
  export function closeSync(fd: number): void;
  export function existsSync(path: string): boolean;
  export function statSync(p: string): { isFile(): boolean };
  export function readFileSync(p: string, enc: "utf8"): string;
}
declare module "node:os" {
  export function homedir(): string;
}
declare module "node:path" {
  interface PathApi {
    join(...parts: string[]): string;
    isAbsolute(p: string): boolean;
  }
  export const win32: PathApi;
  export const posix: PathApi;
  export function join(...parts: string[]): string;
}
