import { type Plugin, defineConfig } from "vite";
import solid from "vite-plugin-solid";

/** The sheets only the page in a browser wears: the editor's build of the chat has none of them. */
const BROWSER_SHEETS = /\/(?:browser|scene)\.css$/;

const withoutBrowserSheets: Plugin = {
  name: "without-browser-sheets",
  enforce: "pre",
  resolveId: (id) => (BROWSER_SHEETS.test(id) ? "\0no-sheet" : undefined),
  load: (id) => (id === "\0no-sheet" ? "" : undefined),
};

/** Where each build goes: the program's page, the extension's chat, the Android app's screens. */
const OUT: Record<string, string> = { vscode: "dist-vscode", android: "../android/app/src/main/assets/page" };

// `vite build --mode vscode --outDir dist-vscode`: the page for VS Code's webview, with relative asset paths
// (the webview serves them from its own origin) and no Coder mode.
// `vite build --mode android`: the Android app's screens, from their own way in (phone.html), into the app's files.
export default defineConfig(({ mode }) => ({
  plugins: mode in OUT ? [solid(), withoutBrowserSheets] : [solid()],
  base: mode === "vscode" ? "./" : "/",
  build: {
    target: "es2022",
    outDir: OUT[mode] ?? "dist",
    rollupOptions: mode === "android" ? { input: "phone.html" } : {},
    emptyOutDir: true,
    // One file each for the page's code and its styles: the binary serves them.
    modulePreload: { polyfill: false },
    assetsInlineLimit: 0,
    // Monaco, in its own chunk loaded with Coder mode, served from this machine.
    chunkSizeWarningLimit: 4000,
  },
}));
