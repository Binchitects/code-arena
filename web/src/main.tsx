import { createEffect, createRoot } from "solid-js";
import { render } from "solid-js/web";
import { App } from "./app";
import { connect, vscode } from "./stream";
import "./style.css";
import "./vscode.css";
import "./browser.css";
import { apply, current, hearLook } from "./theme-store";

if (vscode) {
  // In VS Code the colours are the editor's own (--vscode-* variables, mapped in vscode.css); no theme of ours.
  const root = document.documentElement;
  root.dataset.host = "vscode";
  const kind = () => {
    const c = document.body.classList;
    root.dataset.themeKind = c.contains("vscode-high-contrast-light") ? "hcLight" : c.contains("vscode-high-contrast") ? "hc" : c.contains("vscode-light") ? "light" : "dark";
  };
  kind();
  new MutationObserver(kind).observe(document.body, { attributes: true, attributeFilter: ["class"] });
} else {
  document.documentElement.dataset.host = "browser";
  // The theme first, so the page paints in it.
  apply(current());
  createRoot(() => createEffect(() => apply(current())));
  hearLook();
}

connect();
render(() => <App />, document.getElementById("root")!);
