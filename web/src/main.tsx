import { createEffect, createRoot } from "solid-js";
import { render } from "solid-js/web";
import { App } from "./app";
import { connect, listen, send, vscode } from "./stream";
import "./style.css";
import "./vscode.css";
import "./browser.css";
import { apply, current, setChoice, setCustom } from "./theme-store";
import type { Theme } from "./themes";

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
  listen((m) => {
    if (m.type === "state") {
      setChoice(m.theme ?? "");
      send({ type: "themes" });
    } else if (m.type === "theme") setChoice(m.theme ?? "");
    else if (m.type === "themes") setCustom((m.items ?? []) as Theme[]);
  });
}

connect();
render(() => <App />, document.getElementById("root")!);
