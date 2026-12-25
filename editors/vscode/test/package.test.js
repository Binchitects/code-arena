"use strict";
// The manifest, the icons and the welcome content, checked as data: what the editor reads before any code runs.
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const root = path.join(__dirname, "..");
const pkg = JSON.parse(fs.readFileSync(path.join(root, "package.json"), "utf8"));
const c = pkg.contributes;
const read = (p) => fs.readFileSync(path.join(root, p), "utf8");
const { fakeVscode, deps } = require("./fake-host-vscode.js");
const { createExtension } = require("../out/controller.js");

test("the commands: a category, a short title, a codicon, and each one is registered by the extension", async () => {
  const f = fakeVscode({ startOnOpen: false });
  const e = createExtension(f.vs, { extensionUri: f.vs.Uri.file("/ext"), extensionPath: "/ext", subscriptions: [] }, deps());
  try {
    for (const cmd of c.commands) {
      assert.equal(cmd.category, "Code Arena", cmd.command);
      assert.ok(cmd.title.length <= 26 && !cmd.title.startsWith("Code Arena"), `${cmd.command}: ${cmd.title}`);
      assert.match(cmd.icon, /^\$\([a-z-]+\)$/, cmd.command);
      assert.equal(typeof f.cmds[cmd.command], "function", `${cmd.command} is registered`);
      assert.ok(pkg.activationEvents.includes(`onCommand:${cmd.command}`), `${cmd.command} activates`);
    }
  } finally { await e.stop(); }
});

test("menus and keybindings name only commands that exist; the focus key does not clash with a known built-in", () => {
  const ids = new Set(c.commands.map((x) => x.command));
  for (const [menu, items] of Object.entries(c.menus)) for (const m of items) assert.ok(ids.has(m.command), `${menu}: ${m.command}`);
  assert.ok(c.menus["view/title"].some((m) => m.command === "codeArena.restart" && /^navigation/.test(m.group)), "Restart is a button on the view");
  assert.ok(c.menus["view/title"].some((m) => m.command === "codeArena.showLog" && !/^navigation/.test(m.group)), "Show Log is in the ... menu");
  assert.ok(c.menus["editor/context"].some((m) => m.command === "codeArena.addSelection"), "editor context entries kept");
  const k = c.keybindings;
  assert.equal(k.length, 1);
  assert.equal(k[0].command, "codeArena.openChat");
  assert.equal(k[0].key, "ctrl+alt+/");
  assert.equal(k[0].mac, "cmd+alt+/");
  assert.ok(k[0].when);
  assert.ok(!["ctrl+/", "ctrl+shift+/", "ctrl+k", "cmd+/", "ctrl+alt+i"].includes(k[0].key));
});

test("views: the chat shows unless there is a problem, the empty tree view carries the welcome content", () => {
  const [chat, problem] = c.views.codeArena;
  assert.equal(chat.type, "webview");
  assert.equal(chat.when, "!codeArena.problem");
  assert.equal(problem.when, "codeArena.problem");
  assert.ok(!problem.type, "a tree view: welcome content only shows in an empty tree view");
  for (const v of [chat, problem]) { assert.ok(fs.existsSync(path.join(root, v.icon)), v.icon); assert.ok(pkg.activationEvents.includes(`onView:${v.id}`)); }
  assert.equal(c.viewsContainers.activitybar[0].icon, "resources/icon.svg");
});

test("welcome content: the problem states, plain words, buttons are command links to real commands", () => {
  const ids = new Set(c.commands.map((x) => x.command).concat(["workbench.action.files.openFolder"]));
  const problems = c.viewsWelcome.filter((w) => w.view === "codeArena.problem");
  const states = new Set(problems.map((w) => w.when.match(/^codeArena\.state == (\w+)/)[1]));
  assert.deepEqual([...states].sort(), ["crashed", "nocli", "nofolder", "refused", "silent"]);
  for (const w of problems) {
    assert.equal(w.view, "codeArena.problem");
    for (const m of w.contents.matchAll(/\]\(command:([^)]+)\)/g)) assert.ok(ids.has(m[1]), m[1]);
  }
  const of = (state, extra = "") => c.viewsWelcome.filter((w) => w.when.startsWith(`codeArena.state == ${state}`) && w.when.includes(extra)).map((w) => w.contents).join("\n");
  assert.match(of("nocli"), /^Code Arena is not installed on this computer\./);
  assert.ok(of("nocli").includes("Install Code Arena on the machine where your folder is, then open this view."));
  for (const b of ["Copy install command", "Open install page", "Choose program…", "Check again", "Show Log"]) assert.ok(of("nocli").includes(`[${b}]`), b);
  assert.ok(!of("nocli").includes("downloadProgram"));
  for (const s of ["silent", "crashed"]) for (const b of ["Restart", "Show Log"]) assert.ok(of(s).includes(`[${b}]`), `${s} ${b}`);
  assert.ok(of("nofolder").includes("[Open Folder](command:workbench.action.files.openFolder)"));
  assert.ok(of("refused", "needsUpdate").includes("[Copy install command]") && !/!codeArena\.needsUpdate/.test(of("refused", "&& codeArena.needsUpdate")));
  assert.ok(of("refused", "!codeArena.needsUpdate").includes("[Restart]"));
});

test("the walkthrough has 3 to 4 steps with completion events and existing markdown", () => {
  const [w] = c.walkthroughs;
  assert.ok(w.steps.length >= 3 && w.steps.length <= 4);
  const ids = new Set(c.commands.map((x) => x.command));
  for (const s of w.steps) {
    assert.ok(s.title && s.description && s.completionEvents.length, s.id);
    assert.ok(fs.existsSync(path.join(root, s.media.markdown)), s.media.markdown);
    for (const ev of s.completionEvents) if (ev.startsWith("onCommand:")) assert.ok(ids.has(ev.slice(10)) || ev.includes("workbench"), ev);
    for (const m of s.description.matchAll(/\]\(command:([^)]+)\)/g)) assert.ok(ids.has(m[1]) || m[1].startsWith("workbench."), m[1]);
  }
  const text = JSON.stringify(w).toLowerCase();
  for (const word of ["folder", "arena", "selection", "change"]) assert.ok(text.includes(word), word);
});

test("settings: ordered, scoped, described, one group named Code Arena; every key the code reads exists", () => {
  const cfg = c.configuration;
  assert.equal(cfg.title, "Code Arena");
  const keys = Object.keys(cfg.properties);
  const orders = keys.map((k) => cfg.properties[k].order);
  assert.deepEqual(orders, [...orders].sort((a, b) => a - b));
  assert.equal(new Set(orders).size, orders.length);
  for (const k of keys) {
    const p = cfg.properties[k];
    assert.ok(k.startsWith("codeArena."));
    assert.ok(p.markdownDescription && p.scope && p.default !== undefined, k);
  }
  assert.equal(cfg.properties["codeArena.cliPath"].scope, "machine", "a workspace must not choose the program that runs");
  assert.equal(cfg.properties["codeArena.registerMcpServers"].scope, "machine");
  const sb = cfg.properties["codeArena.statusBar"];
  assert.deepEqual(sb.enum, ["always", "problems", "never"]);
  assert.equal(sb.enumDescriptions.length, 3);
  assert.equal(sb.default, "problems");
  assert.ok(/\]\(https:\/\//.test(cfg.properties["codeArena.cliPath"].markdownDescription), "a link in a description");
  const src = ["controller", "ui-state"].map((n) => fs.readFileSync(path.join(root, "src", n + ".ts"), "utf8")).join("\n");
  for (const m of src.matchAll(/(?:getConfiguration\("codeArena"\)\s*\.\s*get<[a-z]+>|c\.get<[a-z]+>)\("(\w+)"\)/g)) assert.ok(keys.includes("codeArena." + m[1]), m[1]);
  for (const m of src.matchAll(/affectsConfiguration\("(codeArena\.\w+)"\)/g)) assert.ok(keys.includes(m[1]), m[1]);
});

test("marketplace facts: honest categories, links, preview, banner, icon, no qna", () => {
  assert.deepEqual(pkg.categories, ["AI", "Chat"]);
  assert.ok(pkg.preview && pkg.qna === false && pkg.license === "MIT");
  for (const k of ["homepage", "repository", "bugs", "keywords", "galleryBanner", "displayName"]) assert.ok(pkg[k], k);
  assert.ok(pkg.description.split(/\. /).length <= 2 && pkg.description.length < 200);
  assert.ok(fs.existsSync(path.join(root, pkg.icon)));
  assert.ok(fs.existsSync(path.join(root, "CHANGELOG.md")) && /^## \[?1\.8\.1/m.test(read("CHANGELOG.md")));
});

test("the activity bar and view icons: 24x24, filled or stroked with currentColor only, no gradient, no raster, padded", () => {
  for (const f of ["resources/icon.svg", "resources/chat.svg"]) {
    const s = read(f);
    assert.match(s, /viewBox="0 0 24 24"/, f);
    assert.match(s, /width="24" height="24"/, f);
    assert.ok(!/gradient|<image|<filter|<style|opacity|#[0-9a-f]{3,8}\b|rgb\(|url\(/i.test(s), f);
    assert.ok(/currentColor/.test(s), f);
    const nums = [...s.matchAll(/(?:stroke-width=")([\d.]+)/g)].map((m) => Number(m[1]));
    assert.ok(nums.every((n) => n >= 1.75), `${f}: stroke readable at 24px`);
    assert.ok(s.length < 1200, "no tiny detail: a handful of paths");
  }
});

test("the extension icon is a square PNG of at least 128 px with transparent padding", () => {
  const b = fs.readFileSync(path.join(root, pkg.icon));
  assert.equal(b.slice(1, 4).toString(), "PNG");
  const w = b.readUInt32BE(16), h = b.readUInt32BE(20);
  assert.equal(w, h);
  assert.ok(w >= 128 && w <= 512, `${w}`);
  assert.equal(b[25], 6, "RGBA");
});

test("no AI assistant is named in the extension's public text", () => {
  const files = ["package.json", "README.md", "CHANGELOG.md", ...fs.readdirSync(path.join(root, "resources/walkthrough")).map((f) => "resources/walkthrough/" + f)];
  for (const f of files) assert.ok(!/claude|copilot|chatgpt|openai|anthropic|gemini|codex/i.test(read(f)), f);
});

test("the Projects, Sessions and Tools views: native tree views after the chat, shown only when the program is ready", () => {
  const ids = c.views.codeArena.map((v) => v.id);
  assert.deepEqual(ids, ["codeArena.chat", "codeArena.problem", "codeArena.projects", "codeArena.sessions", "codeArena.tools"]);
  for (const v of c.views.codeArena.slice(2)) {
    assert.ok(!v.type, `${v.id} is a tree view`);
    assert.equal(v.when, "codeArena.state == ready");
    assert.ok(pkg.activationEvents.includes(`onView:${v.id}`), v.id);
  }
});

test("the views' commands: buttons on the view titles, inline buttons on the items, no palette entry for what needs an item", () => {
  const ids = new Set(c.commands.map((x) => x.command));
  for (const id of ["chooseProject", "setProject", "newProject", "refreshProjects", "newSession", "resumeSession", "searchSessions", "refreshSessions", "importLegacy", "refreshTools", "chooseMode", "enableTool", "disableTool", "retryServer", "enablePlugin", "disablePlugin"]) assert.ok(ids.has(`codeArena.${id}`), id);
  const titles = c.menus["view/title"].filter((m) => /codeArena\.(projects|sessions|tools)$/.test(m.when));
  for (const view of ["projects", "sessions", "tools"]) assert.ok(titles.some((m) => m.when === `view == codeArena.${view}` && /^navigation/.test(m.group)), `${view} has a button`);
  const palette = new Map(c.menus.commandPalette.map((m) => [m.command, m.when]));
  for (const id of ["setProject", "resumeSession", "enableTool", "disableTool", "retryServer", "enablePlugin", "disablePlugin"]) assert.equal(palette.get(`codeArena.${id}`), "false", `${id} needs an item`);
  for (const id of ["chooseProject", "newSession", "chooseMode", "searchSessions", "importLegacy"]) assert.equal(palette.get(`codeArena.${id}`), "codeArena.state == ready", id);
  for (const m of c.menus["view/item/context"]) {
    assert.match(m.when, /^view == codeArena\.(projects|sessions|tools) && viewItem =~ \//);
    assert.match(m.group, /^inline@/);
  }
  assert.ok(!c.commands.some((x) => /rename|delete/i.test(x.command)), "the driver has no rename or delete of a session");
});

test("the views' welcome content: the project one has the Choose Project button, the others say when the driver does not send a list", () => {
  const ids = new Set(c.commands.map((x) => x.command).concat(["workbench.action.files.openFolder"]));
  const of = (view) => c.viewsWelcome.filter((w) => w.view === `codeArena.${view}`);
  const [held] = of("projects");
  assert.equal(held.when, "codeArena.projectHeld");
  assert.ok(held.contents.includes("[Choose Project](command:codeArena.chooseProject)"));
  for (const view of ["sessions", "tools"]) assert.deepEqual(of(view).map((w) => w.when), [`codeArena.${view}State == loading`, `codeArena.${view}State == silent`]);
  for (const w of c.viewsWelcome) for (const m of w.contents.matchAll(/\]\(command:([^)]+)\)/g)) assert.ok(ids.has(m[1]), m[1]);
});

test("every context key a `when` reads that the views set is set by the code", () => {
  const src = read("src/views.ts");
  const keys = new Set();
  const all = JSON.stringify([c.views, c.menus, c.viewsWelcome]);
  for (const m of all.matchAll(/codeArena\.(\w+)(?= (?:==|=~)|\b)/g)) if (/^(projectHeld|\w+State)$/.test(m[1]) && m[1] !== "state") keys.add(m[1]);
  assert.ok(keys.has("projectHeld") && keys.has("sessionsState") && keys.has("toolsState"));
  for (const k of keys) assert.ok(src.includes(`codeArena.${k}`) || (k.endsWith("State") && src.includes("`codeArena.${a}State`")), k);
});

test("the page's buttons and commands can show the Sessions and Projects views, which the manifest declares", () => {
  const { PAGE_COMMANDS } = require("../out/ui-state.js");
  const views = new Set(c.views.codeArena.map((v) => v.id));
  for (const [name, view] of [["showSessions", "codeArena.sessions"], ["showProjects", "codeArena.projects"]]) {
    assert.equal(PAGE_COMMANDS[name], `${view}.focus`, name);
    assert.ok(views.has(view), view);
  }
});

test("the views share the side bar by initialSize, the editor's word for it, with the chat first", () => {
  const views = pkg.contributes.views.codeArena;
  const by = Object.fromEntries(views.map((v) => [v.id, v.initialSize]));
  assert.ok(by["codeArena.chat"] > by["codeArena.projects"] + by["codeArena.sessions"] + by["codeArena.tools"]);
  assert.ok(views.every((v) => !("size" in v)));
});

test("a program that cannot run, one that is gone and one of another system each have their own words in the view, never two at once", () => {
  const c = require("../package.json").contributes;
  const of = (part) => c.viewsWelcome.filter((w) => w.view === "codeArena.problem" && w.when.startsWith("codeArena.state == nocli") && w.when.includes(part));
  const [plain, foreign, lost] = [of("!codeArena.notInstalled"), of("codeArena.insideGone == foreign"), of("codeArena.insideGone == lost")];
  assert.deepEqual([plain.length, foreign.length, lost.length], [1, 1, 1]);
  assert.ok(plain[0].when.includes("!codeArena.insideGone"), "the plain words are not shown beside the others");
  assert.match(foreign[0].contents, /^This package of the Code Arena extension is made for another system.*\n.*package for this system/);
  assert.match(lost[0].contents, /no longer there.*\nReinstall the Code Arena extension\./);
  for (const w of [foreign[0], lost[0]]) for (const b of ["Choose program…", "Check again", "Show Log"]) assert.ok(w.contents.includes(`[${b}]`), b);
  // The install command's view is for the package without a program alone.
  for (const w of c.viewsWelcome.filter((x) => x.when.includes("codeArena.notInstalled") && !x.when.includes("!codeArena.notInstalled"))) assert.ok(!w.when.includes("insideGone"));
});
