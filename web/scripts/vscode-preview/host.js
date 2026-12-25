// A fake VS Code webview host, to look at the chat page (web/, built with `vite build --mode vscode`) without VS Code.
// README: `cd web && npx vite build --mode vscode --outDir dist-vscode && node scripts/vscode-preview/build.mjs`, serve
// dist-vscode with any static server, open /preview.html?theme=2026-dark&scene=chat. Options: theme (2026-dark,
// 2026-light, dark_modern, light_modern, hc_black, hc_light), scene (see scenes.js: chat, markdown, rtl, question,
// questions, answered, pictures, calls, running, empty, ask, edit,
// risky, plan, notices, queue, queueheld, menu, moremodels, slash, more, context, metrics, goal, tasks, account, signin, schedules, trust,
// starting, nofolder, nocli, gate, settings, skills, memory, hooks, plugins, providers, servers, permissions), tokens=1 (also define the --vscode-cornerRadius-*,
// strokeThickness and shadow size tokens the editor has; off by default: a webview is not promised them).
// shoot.sh (same folder) takes screenshots of scenes and themes with a headless Chrome.
// It defines acquireVsCodeApi before the page's script, the body class and the --vscode-* variables of a theme, VS Code's
// own default webview stylesheet, and answers the page's requests with the fixtures of scenes.js. Developer tool only.
(function () {
  const q = new URLSearchParams(location.search);
  const themeName = q.get("theme") || "2026-dark";
  const sceneName = q.get("scene") || "chat";
  const KINDS = { "2026-dark": "dark", "2026-light": "light", dark_modern: "dark", light_modern: "light", hc_black: "hc", hc_light: "hcLight" };
  const kind = KINDS[themeName] || "dark";
  const theme = (window.__themes || {})[themeName] || { colors: {} };

  // The built-in default colours of VS Code for keys the theme files leave out (they are in the editor's code, not in
  // the theme JSON). Approximations of the editor's own defaults, enough for the page's controls.
  const DEFAULTS = {
    dark: { foreground: "#cccccc", descriptionForeground: "#ccccccb3", errorForeground: "#f48771", focusBorder: "#007fd4", "widget.shadow": "#0000005c", "toolbar.hoverBackground": "#5a5d5e50",
      "list.hoverBackground": "#2a2d2e", "list.activeSelectionBackground": "#04395e", "list.activeSelectionForeground": "#ffffff", "list.inactiveSelectionBackground": "#37373d", "list.focusOutline": "#007fd4",
      "editor.selectionBackground": "#264f78", "editorWidget.background": "#252526", "editorWidget.foreground": "#cccccc", "editorWidget.border": "#454545", "editorSuggestWidget.background": "#252526", "editorSuggestWidget.border": "#454545",
      "menu.selectionForeground": "#ffffff", "scrollbarSlider.background": "#79797966", "scrollbarSlider.hoverBackground": "#646464b3", "scrollbarSlider.activeBackground": "#bfbfbf66", "testing.iconPassed": "#73c991", "editorWarning.foreground": "#cca700",
      "terminal.background": "#1e1e1e", "quickInputList.focusBackground": "#04395e", "quickInputList.focusForeground": "#ffffff", "menu.separatorBackground": "#606060", "badge.background": "#4d4d4d", "badge.foreground": "#ffffff", "editor.background": "#1e1e1e", "editor.foreground": "#d4d4d4" },
    light: { foreground: "#616161", descriptionForeground: "#717171", errorForeground: "#a1260d", focusBorder: "#0090f1", "widget.shadow": "#0000002e", "toolbar.hoverBackground": "#b8b8b850",
      "list.hoverBackground": "#e8e8e8", "list.activeSelectionBackground": "#0060c0", "list.activeSelectionForeground": "#ffffff", "list.inactiveSelectionBackground": "#e4e6f1", "list.focusOutline": "#0090f1",
      "editor.selectionBackground": "#add6ff", "editorWidget.background": "#f3f3f3", "editorWidget.foreground": "#616161", "editorWidget.border": "#c8c8c8", "editorSuggestWidget.background": "#f3f3f3", "editorSuggestWidget.border": "#c8c8c8",
      "menu.selectionForeground": "#ffffff", "menu.background": "#ffffff", "menu.foreground": "#616161", "menu.separatorBackground": "#d4d4d4", "scrollbarSlider.background": "#64646466", "scrollbarSlider.hoverBackground": "#646464b3", "scrollbarSlider.activeBackground": "#00000099",
      "testing.iconPassed": "#73c991", "editorWarning.foreground": "#bf8803", "terminal.background": "#ffffff", "quickInputList.focusBackground": "#0060c0", "quickInputList.focusForeground": "#ffffff", "badge.background": "#c4c4c4", "badge.foreground": "#333333", "editor.background": "#ffffff", "editor.foreground": "#000000" },
    hc: { foreground: "#ffffff", descriptionForeground: "#ffffffb3", errorForeground: "#f48771", focusBorder: "#f38518", contrastBorder: "#6fc3df", contrastActiveBorder: "#f38518", "widget.border": "#6fc3df", "panel.border": "#6fc3df", "widget.shadow": "#0000", "toolbar.hoverBackground": "#00000000",
      "sideBar.background": "#000000", "activityBar.background": "#000000", "activityBar.foreground": "#ffffff", "titleBar.activeBackground": "#000000", "titleBar.activeForeground": "#ffffff", "statusBar.background": "#000000", "statusBar.foreground": "#ffffff", "tab.inactiveBackground": "#000000", "tab.activeBackground": "#000000",
      "textLink.foreground": "#3794ff", "textLink.activeForeground": "#3794ff", "textCodeBlock.background": "#0a0a0a66", "button.foreground": "#ffffff", "button.border": "#6fc3df", "button.background": "#000000", "button.secondaryBackground": "#000000", "button.secondaryForeground": "#ffffff",
      "input.background": "#000000", "input.foreground": "#ffffff", "input.border": "#6fc3df", "input.placeholderForeground": "#ffffffb3", "dropdown.background": "#000000", "dropdown.foreground": "#ffffff", "dropdown.border": "#6fc3df",
      "editorWidget.background": "#0c141f", "editorWidget.foreground": "#ffffff", "editorWidget.border": "#6fc3df", "menu.background": "#000000", "menu.foreground": "#ffffff", "menu.border": "#6fc3df", "menu.selectionForeground": "#ffffff", "menu.separatorBackground": "#6fc3df",
      "list.hoverBackground": "#ffffff1a", "list.activeSelectionBackground": "#ffffff1a", "list.activeSelectionForeground": "#ffffff", "list.inactiveSelectionBackground": "#ffffff1a", "badge.background": "#000000", "badge.foreground": "#ffffff", "editor.selectionBackground": "#ffffff",
      "scrollbarSlider.background": "#6fc3df33", "scrollbarSlider.hoverBackground": "#6fc3df4d", "scrollbarSlider.activeBackground": "#6fc3df4d", "testing.iconPassed": "#73c991", "editorWarning.foreground": "#ffff00", "terminal.background": "#000000",
      "quickInput.background": "#0c141f", "quickInput.foreground": "#ffffff", "quickInputList.focusBackground": "#ffffff1a", "quickInputList.focusForeground": "#ffffff", "editorSuggestWidget.background": "#0c141f", "editorSuggestWidget.border": "#6fc3df", "editor.background": "#000000", "editor.foreground": "#ffffff" },
    hcLight: { foreground: "#292929", descriptionForeground: "#292929b3", errorForeground: "#b5200d", focusBorder: "#0f4a85", contrastBorder: "#0f4a85", contrastActiveBorder: "#0f4a85", "widget.border": "#0f4a85", "panel.border": "#0f4a85", "widget.shadow": "#0000", "toolbar.hoverBackground": "#00000000",
      "sideBar.background": "#ffffff", "activityBar.background": "#ffffff", "activityBar.foreground": "#292929", "titleBar.activeBackground": "#ffffff", "titleBar.activeForeground": "#292929", "statusBar.background": "#ffffff", "statusBar.foreground": "#292929", "tab.inactiveBackground": "#ffffff", "tab.activeBackground": "#ffffff",
      "textLink.foreground": "#0f4a85", "textLink.activeForeground": "#0f4a85", "textCodeBlock.background": "#dcdcdc66", "button.foreground": "#ffffff", "button.border": "#0f4a85", "button.background": "#0f4a85", "button.secondaryBackground": "#ffffff", "button.secondaryForeground": "#292929",
      "input.background": "#ffffff", "input.foreground": "#292929", "input.border": "#0f4a85", "input.placeholderForeground": "#292929b3", "dropdown.background": "#ffffff", "dropdown.foreground": "#292929", "dropdown.border": "#0f4a85",
      "editorWidget.background": "#ffffff", "editorWidget.foreground": "#292929", "editorWidget.border": "#0f4a85", "menu.background": "#ffffff", "menu.foreground": "#292929", "menu.border": "#0f4a85", "menu.selectionForeground": "#292929", "menu.separatorBackground": "#0f4a85",
      "list.hoverBackground": "#0f4a8518", "list.activeSelectionBackground": "#0f4a8518", "list.activeSelectionForeground": "#292929", "list.inactiveSelectionBackground": "#0f4a8518", "badge.background": "#ffffff", "badge.foreground": "#292929", "editor.selectionBackground": "#0f4a85",
      "scrollbarSlider.background": "#0f4a8533", "scrollbarSlider.hoverBackground": "#0f4a854d", "scrollbarSlider.activeBackground": "#0f4a854d", "testing.iconPassed": "#007100", "editorWarning.foreground": "#895503", "terminal.background": "#ffffff",
      "quickInput.background": "#ffffff", "quickInput.foreground": "#292929", "quickInputList.focusBackground": "#0f4a8518", "quickInputList.focusForeground": "#292929", "editorSuggestWidget.background": "#ffffff", "editorSuggestWidget.border": "#0f4a85", "editor.background": "#ffffff", "editor.foreground": "#292929" },
  };

  const colors = { ...DEFAULTS[kind], ...theme.colors };
  const root = document.documentElement;
  const set = (k, v) => root.style.setProperty("--vscode-" + k.replace(/\./g, "-"), v);
  for (const [k, v] of Object.entries(colors)) set(k, v);
  set("font-family", "'Segoe UI', system-ui, sans-serif");
  set("font-size", "13px");
  set("font-weight", "normal");
  set("editor-font-family", "'Droid Sans Mono', 'monospace', monospace");
  set("editor-font-size", "13px");
  set("editor-font-weight", "normal");
  if (q.get("tokens") === "1") {
    const tok = { "cornerRadius-xSmall": "2px", "cornerRadius-small": "4px", "cornerRadius-medium": "6px", "cornerRadius-large": "8px", "cornerRadius-xLarge": "12px", "cornerRadius-circle": "9999px", strokeThickness: "1px",
      "shadow-sm": "0 0 4px rgba(0,0,0,.08)", "shadow-md": "0 0 6px rgba(0,0,0,.08)", "shadow-lg": "0 0 12px rgba(0,0,0,.14)", "shadow-xl": "0 0 20px rgba(0,0,0,.15)" };
    for (const [k, v] of Object.entries(tok)) root.style.setProperty("--vscode-" + k, v);
  }

  // VS Code's default stylesheet of a webview (what a page gets before its own CSS), as it is in the editor.
  const base = document.createElement("style");
  base.textContent = `
    html { scrollbar-color: var(--vscode-scrollbarSlider-background) var(--vscode-editor-background); }
    body { background-color: transparent; color: var(--vscode-editor-foreground); font-family: var(--vscode-font-family); font-weight: var(--vscode-font-weight); font-size: var(--vscode-font-size); margin: 0; padding: 0 20px; }
    img, video { max-width: 100%; max-height: 100%; }
    a, a code { color: var(--vscode-textLink-foreground); }
    a:hover { color: var(--vscode-textLink-activeForeground); }
    a:focus, input:focus, select:focus, textarea:focus { outline: 1px solid -webkit-focus-ring-color; outline-offset: -1px; }
    code { color: var(--vscode-textPreformat-foreground); background-color: var(--vscode-textPreformat-background); padding: 1px 3px; border-radius: 4px; }
    pre code { padding: 0; }
    blockquote { background: var(--vscode-textBlockQuote-background); border-color: var(--vscode-textBlockQuote-border); }
    kbd { background-color: var(--vscode-keybindingLabel-background); color: var(--vscode-keybindingLabel-foreground); border-style: solid; border-width: 1px; border-radius: 3px; border-color: var(--vscode-keybindingLabel-border); border-bottom-color: var(--vscode-keybindingLabel-bottomBorder); box-shadow: inset 0 -1px 0 var(--vscode-widget-shadow); vertical-align: middle; padding: 1px 3px; }
    ::-webkit-scrollbar { width: 10px; height: 10px; }
    ::-webkit-scrollbar-corner { background-color: var(--vscode-editor-background); }
    ::-webkit-scrollbar-thumb { background-color: var(--vscode-scrollbarSlider-background); }
    ::-webkit-scrollbar-thumb:hover { background-color: var(--vscode-scrollbarSlider-hoverBackground); }
    ::-webkit-scrollbar-thumb:active { background-color: var(--vscode-scrollbarSlider-activeBackground); }
    ::highlight(find-highlight-0) { background-color: var(--vscode-editor-findMatchHighlightBackground); }
    body { min-height: 100vh; }
    #vscode-preview-view { position: fixed; inset: 0; background: var(--vscode-sideBar-background, var(--vscode-editor-background)); z-index: -1; }
  `;
  // A real webview's body class follows the theme kind; the sidebar view sits on the side bar's colour.
  const cls = { dark: "vscode-dark", light: "vscode-light", hc: "vscode-high-contrast", hcLight: "vscode-high-contrast-light" }[kind];
  document.addEventListener("DOMContentLoaded", () => {
    document.body.classList.add(cls);
    if (kind === "hcLight") document.body.classList.add("vscode-high-contrast");
    const back = document.createElement("div");
    back.id = "vscode-preview-view";
    document.body.prepend(back);
  });
  // First in the head, as in a real webview: the page's own CSS comes after it.
  document.head.prepend(base);
  // A webview's chat in the editor area sits on the editor's colour; ?area=editor
  if (q.get("area") === "editor") base.textContent += "#vscode-preview-view{background:var(--vscode-editor-background)}";

  // ----------------------------------------------------------------------------------------------------------------
  const out = [];
  window.__out = out;
  let state;
  const scene = (window.__scenes || {})[sceneName] || { lines: [] };
  const toPage = (m) => window.postMessage(m, "*");
  const line = (m) => toPage(m.t ? m : { t: "in", line: JSON.stringify(m) });
  const D = window.__panelData || {};
  const ANSWERS = {
    settings_schema: D.settings_schema, skills: D.skills, memory: D.memory, hooks: D.hooks, plugins: D.plugins, account: D.account, providers: D.providers, servers: D.servers,
    permissions: D.permissions, automation: D.automation, output_styles: D.output_styles, sandbox: D.sandbox, library: window.__library, metrics: window.__metrics,
  };
  function handle(m) {
    out.push(m);
    if (m.t === "ready") {
      const s = scene.status || { state: "ready", text: "" };
      toPage({ t: "status", state: s.state, text: s.text });
      return;
    }
    if (m.t !== "out") return;
    const v = JSON.parse(m.line);
    if (v.type === "hello") {
      // The driver says its state first; then the scene's lines, then the person's actions.
      const first = (scene.lines || []).find((x) => x.type === "state") || window.__state({});
      line(first);
      setTimeout(async () => {
        for (const x of scene.lines || []) if (x !== first) { line(x); await new Promise((r) => setTimeout(r, 15)); }
        if (scene.act) { await new Promise((r) => setTimeout(r, 150)); await scene.act(helpers); }
        window.__ready = true;
      }, 40);
    } else if (ANSWERS[v.type]) {
      let a = (scene.answers || {})[v.type] || ANSWERS[v.type];
      // The trust dialog opens by itself when hooks wait for a yes: only in the scenes that look at it.
      if (v.type === "hooks" && sceneName !== "hooks" && sceneName !== "trust") a = { ...a, trusted: true, waiting: [] };
      setTimeout(() => line(v.key ? { ...a, key: v.key } : a), 5);
    } else if (v.type === "attach") {
      // The second picture stays on its way, to look at both.
      const n = out.filter((x) => x.t === "out" && x.line.includes('"attach"')).length;
      setTimeout(() => line(n > 1 ? { type: "attach_progress", key: v.key, name: v.name, pct: 40 } : { type: "attached_file", key: v.key, id: "f1", name: v.name, size: 18200, kind: "image" }), 5);
    } else if (v.type === "context") {
      const c = (scene.lines || []).find((x) => x.type === "context_detail");
      if (c) setTimeout(() => line(c), 5);
    }
  }
  window.acquireVsCodeApi = function () {
    return { postMessage: handle, getState: () => state, setState: (s) => (state = s) };
  };
  const wait = (ms) => new Promise((r) => setTimeout(r, ms));
  const helpers = {
    wait,
    async click(sel) { const e = document.querySelector(sel); if (e) e.click(); await wait(120); },
    async clickText(sel, text) { const e = [...document.querySelectorAll(sel)].find((x) => x.textContent.includes(text)); if (e) e.click(); await wait(120); },
    async type(sel, text) {
      const e = document.querySelector(sel);
      if (!e) return;
      e.focus();
      e.value = text;
      e.setSelectionRange(text.length, text.length);
      e.dispatchEvent(new Event("input", { bubbles: true }));
      await wait(120);
    },
  };
  window.__host = { kind, themeName, sceneName, helpers };
})();
