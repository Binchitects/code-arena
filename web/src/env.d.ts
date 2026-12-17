/// <reference types="vite/client" />

// Monaco's languages, registered by importing them (no types of their own).
declare module "monaco-editor/basic-languages/monaco.contribution";

// Present only in VS Code's webview: the page's way to the extension host.
declare function acquireVsCodeApi(): { postMessage(message: unknown): void; getState(): unknown; setState(state: unknown): void };
