import { defineConfig } from "vite";
import solid from "vite-plugin-solid";

// `vite build --mode vscode --outDir dist-vscode`: the page for VS Code's webview, with relative asset paths
// (the webview serves them from its own origin) and no Coder mode.
export default defineConfig(({ mode }) => ({
  plugins: [solid()],
  base: mode === "vscode" ? "./" : "/",
  build: {
    target: "es2022",
    outDir: mode === "vscode" ? "dist-vscode" : "dist",
    emptyOutDir: true,
    // One file each for the page's code and its styles: the binary serves them.
    modulePreload: { polyfill: false },
    assetsInlineLimit: 0,
    // Monaco, in its own chunk loaded with Coder mode, served from this machine.
    chunkSizeWarningLimit: 4000,
  },
}));
