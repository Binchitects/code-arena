// The few Node pieces the client uses, to check its types in this repository, which has no @types/node on disk. Do not
// copy this file: your project's own @types/node is what the client is meant for.
declare var process: { platform: string; env: Record<string, string | undefined> };
declare function setTimeout(fn: () => void, ms: number): { unref(): void };
declare function clearTimeout(timer: ReturnType<typeof setTimeout> | undefined): void;
interface AbortSignal {
  readonly aborted: boolean;
  addEventListener(event: "abort", heard: () => void, options?: { once?: boolean }): void;
  removeEventListener(event: "abort", heard: () => void): void;
}

declare module "node:child_process" {
  interface Readable {
    setEncoding(encoding: "utf8"): this;
    on(event: "data", heard: (part: string) => void): this;
    destroy(): void;
  }
  interface Writable {
    on(event: "error", heard: (e: Error) => void): this;
    end(text: string, encoding: "utf8"): void;
  }
  export interface ChildProcess {
    readonly pid?: number;
    readonly spawnfile: string;
    readonly stdin: Writable | null;
    readonly stdout: Readable | null;
    readonly stderr: Readable | null;
    on(event: "error", heard: (e: Error) => void): this;
    once(event: "exit" | "close", heard: (code: number | null, signal: string | null) => void): this;
    kill(signal: "SIGTERM" | "SIGKILL"): boolean;
  }
  export function spawn(
    program: string,
    args: readonly string[],
    options: {
      env: Record<string, string | undefined>;
      shell: false;
      stdio: ["pipe", "pipe", "pipe"];
      windowsHide: boolean;
    },
  ): ChildProcess;
}
declare module "node:fs" {
  export const constants: { X_OK: number };
  export function accessSync(path: string, mode: number): void;
  export function statSync(path: string): { isFile(): boolean };
}
declare module "node:path" {
  export const delimiter: string;
  export function isAbsolute(path: string): boolean;
  export function join(...parts: string[]): string;
  export function resolve(path: string): string;
}
