// What runs inside the real editor (`run.js` starts it): the commands through the editor's API, and what is on the
// screen (the workbench and the chat page) over the browser's debugging port. Each check is written down; the first that
// fails ends its case, as what follows leans on it.
"use strict";
const vscode = require("vscode");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const { REAL_CASE, REAL_RESULT, REAL_CDP, REAL_REQUESTS, REAL_PICTURES, REAL_INSIDE, REAL_LOG } = process.env;
const ID = "binchitects.binchitects-code-arena";
const OLD = "binchitects.code-arena";
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, f, ms = 30_000) {
  const t = Date.now();
  let last;
  for (;;) {
    try { last = await f(); if (last) return last; } catch (e) { last = e; }
    if (Date.now() - t > ms) throw new Error(`no ${what} in ${ms / 1000} s${last instanceof Error ? ` (${last.message})` : ""}`);
    await sleep(100);
  }
}

// ---- the screen ----

const open = new Map();
/** A connection to one page, with the errors it says. */
async function connect(t) {
  if (open.has(t.id)) return open.get(t.id);
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error("no connection")); });
  let n = 0;
  const waits = new Map();
  const c = { errors: [], send: (method, params = {}) => new Promise((ok, no) => { waits.set(++n, [ok, no]); ws.send(JSON.stringify({ id: n, method, params })); }) };
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) { const [ok, no] = waits.get(m.id); waits.delete(m.id); if (m.error) no(new Error(m.error.message)); else ok(m.result); }
    else if (m.method === "Runtime.exceptionThrown") c.errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
    else if (m.method === "Log.entryAdded" && m.params.entry.level === "error") c.errors.push(`${m.params.entry.text} ${m.params.entry.url ?? ""}`);
  };
  ws.onclose = () => open.delete(t.id);
  await c.send("Runtime.enable");
  await c.send("Log.enable");
  c.eval = async (code) => {
    const r = await c.send("Runtime.evaluate", { expression: code, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  open.set(t.id, c);
  return c;
}
const targets = async () => (await fetch(`http://127.0.0.1:${REAL_CDP}/json/list`)).json();
const workbench = async () => connect((await targets()).find((t) => t.type === "page" && t.url.includes("workbench")));
/** The chat page: the frame in the webview's own frame that holds our document. */
const FRAME = 'document.getElementById("active-frame").contentDocument';
const chat = (ms = 30_000) =>
  until("chat page", async () => {
    for (const t of (await targets()).filter((x) => x.url.startsWith("vscode-webview://"))) {
      const c = await connect(t);
      if (await c.eval(`!!${FRAME}?.querySelector("textarea, .state-panel")`).catch(() => false)) return c;
    }
    return null;
  });
const chatText = async () => (await chat()).eval(`${FRAME}.body.innerText`);
const screen = async () => (await workbench()).eval("document.body.innerText");
/** Presses the last button of the chat page that says `label`. */
const press = (label) =>
  until(`button ${label}`, async () => (await chat()).eval(`(() => { const b = [...${FRAME}.querySelectorAll("button")].filter((x) => x.textContent.trim() === ${JSON.stringify(label)} && !x.disabled).pop(); b?.click(); return !!b; })()`));
async function picture(name) {
  const { data } = await (await workbench()).send("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(path.join(REAL_PICTURES, `${name}.png`), Buffer.from(data, "base64"));
}
/** Asks in the chat's box, as a person types. */
async function ask(words) {
  const c = await chat();
  await c.eval(`(() => { const t = ${FRAME}.querySelector("textarea"); t.focus(); t.value = ${JSON.stringify(words)}; t.dispatchEvent(new Event("input", { bubbles: true })); t.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })); })()`);
}
const requests = () => (fs.existsSync(REAL_REQUESTS) ? fs.readFileSync(REAL_REQUESTS, "utf8").trim().split("\n").filter(Boolean).map((l) => JSON.parse(l)) : []);
const asked = (re) => requests().filter((m) => { const last = m[m.length - 1]; return last?.role === "user" && re.test(typeof last.content === "string" ? last.content : JSON.stringify(last.content)); });

// ---- the checks ----

/** What was found before the window was loaded anew, by the case that does that. */
const BEFORE = `${REAL_RESULT}.before`;
const again = fs.existsSync(BEFORE);
const results = again ? JSON.parse(fs.readFileSync(BEFORE, "utf8")) : [];
/** The programs the extensions of this window run: the processes this one, the extension host, started for a chat. */
const drivers = () => fs.readdirSync("/proc").filter((p) => /^\d+$/.test(p)).flatMap((p) => {
  try {
    const ppid = Number(fs.readFileSync(`/proc/${p}/stat`, "utf8").split(") ").pop().split(" ")[1]);
    return ppid === process.pid && fs.readFileSync(`/proc/${p}/cmdline`, "utf8").includes("--stdio\0--client\0vscode") ? [fs.readlinkSync(`/proc/${p}/exe`)] : [];
  } catch { return []; }
});
const check = async (name, f) => {
  try { await f(); results.push({ name, ok: true }); } catch (e) {
    results.push({ name, ok: false, detail: String(e?.message ?? e).slice(0, 1500) });
    await picture(`failed-${REAL_CASE}`).catch(() => undefined);
    results[results.length - 1].detail += await chatText().then((t) => `\n--- the chat page:\n${t.slice(-1200)}`, () => "");
    throw e;
  }
};
const run = (id, ...a) => vscode.commands.executeCommand(`codeArena.${id}`, ...a);
const folder = () => vscode.workspace.workspaceFolders[0].uri;
const file = (...p) => vscode.Uri.joinPath(folder(), ...p);
const disk = (...p) => fs.readFileSync(file(...p).fsPath, "utf8");
const show = async (uri, line = 0) => { const at = new vscode.Position(line, 0); return vscode.window.showTextDocument(await vscode.workspace.openTextDocument(uri), { selection: new vscode.Range(at, at), preview: false }); };

const cases = {
  async folder() {
    const ext = vscode.extensions.getExtension(ID);
    await check("the packaged extension activates, and registers each of its commands", async () => {
      assert.ok(ext, "it is installed");
      await run("openChat");
      await until("activation", () => ext.isActive);
      const all = new Set(await vscode.commands.getCommands(true));
      assert.deepEqual(ext.packageJSON.contributes.commands.map((c) => c.command).filter((c) => !all.has(c)), []);
    });
    await check("the chat page loads under the editor's rules, and the program gets ready", async () => {
      const c = await chat();
      await until("connection", () => c.eval(`!!${FRAME}.querySelector('[aria-label="Connected"], textarea:not([disabled])')`));
      await until("the Sessions view", async () => /SESSIONS/i.test(await screen()));
      assert.deepEqual(c.errors, []);
      const [mine, all] = await until("the views' heights", async () => {
        const h = await (await workbench()).eval(`[...document.querySelectorAll(".sidebar .pane")].map((p) => p.offsetHeight)`);
        return h.length === 4 && [h[0], h.reduce((x, y) => x + y)];
      });
      assert.ok(mine > all / 2, `the chat has most of the side bar: ${mine} of ${all}`);
    });
    if (REAL_INSIDE) await check("the program that runs is the one in the package, though its mode had been lost and the project's settings name another", async () => {
      assert.match(fs.readFileSync(file(".vscode/settings.json").fsPath, "utf8"), /codeArena\.cliPath/);
      assert.equal(vscode.workspace.getConfiguration("codeArena").get("cliPath"), "");
      assert.deepEqual(drivers(), [path.join(ext.extensionPath, "bin", "code-arena")]);
      assert.ok(ext.extensionPath.startsWith(REAL_INSIDE + path.sep), ext.extensionPath);
    });
    await check("a message is answered", async () => {
      await ask("What is the answer?");
      await until("answer", async () => /forty-two/.test(await chatText()));
      assert.deepEqual((await chat()).errors, []);
    });
    await check("the chat in the dark, the light and the high contrast theme", async () => {
      const c = await chat();
      const seen = new Set();
      for (const [name, theme] of [["light", "Default Light Modern"], ["contrast", "Default High Contrast"], ["dark", "Default Dark Modern"]]) {
        await vscode.workspace.getConfiguration("workbench").update("colorTheme", theme, vscode.ConfigurationTarget.Global);
        await sleep(800);
        seen.add(await c.eval(`getComputedStyle(${FRAME}.body).getPropertyValue("--vscode-foreground") + getComputedStyle(${FRAME}.body).color`));
        await picture(`chat-${name}`);
      }
      assert.equal(seen.size, 3, "the page takes each theme's colours");
    });
    await check("with the chat hidden a question shows in the status bar and as a message, and goes once it is answered", async () => {
      await show(file("note.txt"));
      // Out of sight before it is asked: the question may come at once, and a chat in sight needs no message.
      await vscode.commands.executeCommand("workbench.view.explorer");
      await until("the chat out of sight", async () => !/^Chat$/m.test(await screen()));
      await ask("Change the note.");
      await until("needs you", async () => /Code Arena: needs you/.test(await screen()));
      await until("message", async () => /Code Arena asks: .*note\.txt/.test(await screen()));
      await picture("needs-you");
      assert.match(disk("note.txt"), /^one/, "nothing is changed before the answer");
      await run("openChat");
      await until("badge", async () => (await workbench()).eval(`!![...document.querySelectorAll(".activitybar .badge")].find((b) => b.offsetParent && b.textContent.trim() === "1")`));
      await sleep(700); // the card has come in
      await picture("question");
      await press("Allow");
      await until("the change on the disk", () => /^uno/.test(disk("note.txt")));
      await until("the sign gone", async () => !/needs you/.test(await screen()));
    });
    await check("in a folder inside a repository a change opens as a diff of the right file, both sides right", async () => {
      await press("Open in editor");
      const tab = await until("diff", () => vscode.window.tabGroups.activeTabGroup.activeTab?.input instanceof vscode.TabInputTextDiff && vscode.window.tabGroups.activeTabGroup.activeTab);
      await sleep(300);
      assert.equal(tab.input.modified.fsPath, file("note.txt").fsPath);
      assert.equal((await vscode.workspace.openTextDocument(tab.input.original)).getText(), "one\ntwo\n");
      assert.equal((await vscode.workspace.openTextDocument(tab.input.modified)).getText(), "uno\ntwo\n");
      await picture("diff");
    });
    await check("the last answer's edits open in one editor", async () => {
      await run("showChanges");
      await until("the editor of them", () => /Edits of the last answer/.test(vscode.window.tabGroups.activeTabGroup.activeTab?.label ?? ""));
      await until("the file in it", async () => /note\.txt/.test(await screen()));
      await vscode.commands.executeCommand("workbench.action.closeAllEditors");
    });
    const confirm = () => until("the dialog's Revert", async () => (await workbench()).eval(`(() => { const b = [...document.querySelectorAll(".monaco-dialog-box .monaco-button")].find((x) => x.textContent.trim() === "Revert"); b?.click(); return !!b; })()`));
    await check("Revert leaves a file with unsaved text alone, and puts it back once there is none", async () => {
      const ed = await show(file("note.txt"));
      await ed.edit((b) => b.insert(new vscode.Position(0, 0), "mine "));
      await press("Revert");
      await confirm();
      await until("the words", async () => /note\.txt has unsaved changes in the editor, so it was not reverted/.test(await screen()));
      assert.equal(disk("note.txt"), "uno\ntwo\n");
      await vscode.commands.executeCommand("workbench.action.files.revert");
      await press("Revert");
      await confirm();
      await until("the text before", () => disk("note.txt") === "one\ntwo\n");
    });
    const mine = vscode.languages.createDiagnosticCollection("suite");
    await check("a problem has both quick fixes, and Fix changes the file through the chat", async () => {
      const uri = file("src", "sum.js");
      await show(uri, 1);
      const range = new vscode.Range(1, 2, 1, 15);
      const d = new vscode.Diagnostic(range, "The result is no sum", vscode.DiagnosticSeverity.Error);
      d.source = "suite";
      mine.set(uri, [d]);
      const acts = await until("quick fixes", async () => {
        const got = (await vscode.commands.executeCommand("vscode.executeCodeActionProvider", uri, range)).filter((a) => /Code Arena/.test(a.title));
        return got.length >= 2 && got;
      });
      assert.deepEqual(acts.map((a) => a.title), ["Fix with Code Arena", "Explain with Code Arena"]);
      await sleep(600); // the program is told the problems of the active file too
      await vscode.commands.executeCommand(acts[0].command.command, ...acts[0].command.arguments);
      await press("Allow");
      await until("the fix", () => /a \+ b/.test(disk("src", "sum.js")));
      const [m] = asked(/^Fix the problems in/);
      const said = typeof m[m.length - 1].content === "string" ? m[m.length - 1].content : JSON.stringify(m[m.length - 1].content);
      assert.equal(said.match(/The result is no sum/g).length, 1, `the problem is said once:\n${said}`);
      assert.equal(said.match(/return a - b/g).length, 1, `the lines are said once:\n${said}`);
      mine.clear();
      await until("the end of the answer", async () => (await chat()).eval(`/^Ask Code Arena/.test(${FRAME}.querySelector("textarea").placeholder)`));
    });
    await check("Explain asks about the selection, and says to change nothing", async () => {
      const ed = await show(file("src", "sum.js"));
      ed.selection = new vscode.Selection(0, 0, 2, 1);
      await sleep(500);
      await run("explain");
      const m = await until("the question", () => asked(/^Explain lines 1 to 3 of src\/sum\.js/)[0]);
      const said = JSON.stringify(m[m.length - 1].content);
      assert.match(said, /change no file/);
      assert.equal(said.match(/return a \+ b/g).length, 1, said);
      await until("answer", async () => ((await chatText()).match(/forty-two/g) ?? []).length >= 2);
      assert.doesNotMatch(await screen(), /Queued: |Sent into the answer/, "it was asked on its own, not into the answer before");
    });
    await check("while an answer is written Enter sends into it and Ctrl+Enter queues, with the keys as the editor passes them on", async () => {
      const c = await chat();
      const said = (sel) => c.eval(`[...${FRAME}.querySelectorAll(${JSON.stringify(sel)})].map((x) => x.textContent)`);
      const key = async (words, modifiers) => {
        await c.eval(`${FRAME}.querySelector(".box textarea").focus()`);
        const w = await workbench();
        await w.send("Input.insertText", { text: words });
        await until("the words in the box", () => c.eval(`${FRAME}.querySelector(".box textarea").value === ${JSON.stringify(words)}`));
        const enter = { key: "Enter", code: "Enter", modifiers, windowsVirtualKeyCode: 13 };
        await w.send("Input.dispatchKeyEvent", { type: "keyDown", text: "\r", ...enter });
        await w.send("Input.dispatchKeyEvent", { type: "keyUp", ...enter });
        await until("the box empty", () => c.eval(`${FRAME}.querySelector(".box textarea").value === ""`));
      };
      await ask("Take your time.");
      await until("both ways", async () => (await said(".ways button")).length === 2);
      await key("After that, this.", 2);
      await until("the queue", async () => /^After that, this\.$/.test((await said(".q-list .q-text")).join()));
      await key("Mind this too.", 0);
      await until("it waits for the answer", async () => /Mind this too\./.test((await said(".user")).pop()));
      assert.equal((await said(".q-list li")).length, 1, "it is not in the queue");
      await vscode.commands.executeCommand("notifications.clearAll");
      await picture("queue");
      assert.equal(asked(/^After that, this/).length, 0);
      fs.writeFileSync(path.join(path.dirname(REAL_REQUESTS), "go"), "");
      await until("the queued one asked", () => asked(/^After that, this/).length === 1);
      const [m] = asked(/^After that, this/);
      assert.match(JSON.stringify(m.slice(0, -1)), /Mind this too\./, "after what was sent into the run");
      await until("the end", async () => (await said(".ways button")).length === 0 && (await said(".q-list li")).length === 0);
      assert.deepEqual(c.errors, []);
    });
    await check("Review Changes puts its finding in the Problems list; Dismiss takes it out", async () => {
      fs.writeFileSync(file("src", "sum.js").fsPath, "export function sum(a, b) {\n  return a - b;\n}\n");
      void run("reviewChanges");
      await until("the choices", async () => /Uncommitted changes[\s\S]*Security review/.test(await screen()));
      await vscode.commands.executeCommand("workbench.action.acceptSelectedQuickOpenItem");
      const uri = file("src", "sum.js");
      const found = () => vscode.languages.getDiagnostics(uri).filter((d) => d.source === "Code Arena review");
      const [d] = await until("the finding", () => found().length && found(), 60_000);
      assert.equal(d.range.start.line, 1);
      assert.match(d.message, /^The sum subtracts/);
      await until("the words", async () => /1 finding in the changes/.test(await screen()));
      await show(uri, 1);
      await vscode.commands.executeCommand("workbench.actions.view.problems");
      await vscode.commands.executeCommand("notifications.clearAll");
      await sleep(1200);
      await picture("review");
      const acts = (await vscode.commands.executeCommand("vscode.executeCodeActionProvider", uri, d.range)).filter((a) => a.command?.command.startsWith("codeArena."));
      assert.deepEqual(acts.map((a) => a.title), ["Fix with Code Arena", "Dismiss this finding"]);
      await vscode.commands.executeCommand(acts[1].command.command, ...acts[1].command.arguments);
      await until("no finding", () => found().length === 0);
    });
    await check("Restart brings the chat back, with no error in the page", async () => {
      await run("restart");
      await run("openChat");
      await until("the empty chat of the new program", async () => /Ask about this project/.test(await chatText()));
      await sleep(300);
      await ask("And again?");
      await until("answer", async () => asked(/^And again/).length === 1);
      assert.deepEqual((await chat()).errors, []);
    });
    await check("an edit in place opens as a compare with its buttons; Accept is one edit, which is not saved and which Undo takes back", async () => {
      const uri = file("note.txt");
      await vscode.commands.executeCommand("workbench.action.closeAllEditors");
      const doc = (await show(uri, 1)).document;
      const button = (label) => `[...document.querySelectorAll(".editor-actions .action-label")].find((x) => x.offsetParent && x.getAttribute("aria-label")?.startsWith(${JSON.stringify(label)}))`;
      const proposed = () => vscode.window.tabGroups.activeTabGroup.activeTab?.input?.modified?.scheme === "code-arena-proposal";
      const propose = async () => {
        void run("editSelection");
        await until("the box", async () => /What to do with line 2 of note\.txt/.test(await screen()));
        await (await workbench()).eval(`(() => { const i = document.querySelector(".quick-input-widget input[type=text], .quick-input-widget .input"); i.value = "Say it in French."; i.dispatchEvent(new Event("input", { bubbles: true })); })()`);
        await vscode.commands.executeCommand("workbench.action.acceptSelectedQuickOpenItem");
        await until("the compare", proposed);
        for (const label of ["Accept Proposed Edit", "Reject Proposed Edit", "Change the Words"]) await until(label, async () => (await workbench()).eval(`!!${button(label)}`));
      };
      const pressTitle = async (label) => (await workbench()).eval(`${button(label)}.click()`);
      await propose();
      // The boxes alone: what they said stays in the page, unseen, for screen readers.
      await until("the end of the message that it is asked for", async () => (await workbench()).eval(`![...document.querySelectorAll(".notification-toast")].some((x) => /Code Arena edits line/.test(x.innerText))`));
      await picture("edit-in-place");
      const { original, modified } = vscode.window.tabGroups.activeTabGroup.activeTab.input;
      assert.equal(original.fsPath, uri.fsPath);
      assert.equal((await vscode.workspace.openTextDocument(modified)).getText(), "one\ndeux\n");
      assert.equal(doc.isDirty, false, "nothing is changed before the answer");
      await pressTitle("Reject Proposed Edit");
      await until("the compare closed", () => !vscode.window.tabGroups.all.some((g) => g.tabs.some((t) => t.input?.modified?.scheme === "code-arena-proposal")));
      assert.equal(doc.getText(), "one\ntwo\n");
      await show(uri, 1);
      await propose();
      await pressTitle("Accept Proposed Edit");
      await until("the new line", () => doc.getText() === "one\ndeux\n");
      await until("the file in front", () => vscode.window.tabGroups.activeTabGroup.activeTab?.input?.uri?.fsPath === uri.fsPath);
      assert.equal(doc.isDirty, true);
      assert.equal(disk("note.txt"), "one\ntwo\n", "it is not saved");
      assert.equal(await (await workbench()).eval(`!!${button("Accept Proposed Edit")}`), false, "the buttons are the proposal's alone");
      await vscode.commands.executeCommand("undo");
      await until("the old line", () => doc.getText() === "one\ntwo\n");
      await doc.save();
    });
  },
  async nofolder() {
    await check("with no folder the view says to open one", async () => {
      await vscode.commands.executeCommand("workbench.view.extension.codeArena");
      await until("the words", async () => /Code Arena works in a folder\. Open one to start\./.test(await screen()));
      await picture("no-folder");
    });
  },
  async noprogram() {
    await check("with no program the view says so, and how to install it", async () => {
      await vscode.commands.executeCommand("workbench.view.extension.codeArena");
      await until("the words", async () => /Copy install command|cannot be run/.test(await screen()));
      await picture("no-program");
    });
  },
  async foreign() {
    // The search goes on past a program that is another system's. A machine that has a Code Arena in a folder the
    // package managers use (/usr/bin, which no PATH of the run hides) gets that one; any other gets the words.
    await check("a package made for another system starts nothing of its own: the view says so, or the Code Arena installed here is used", async () => {
      await vscode.commands.executeCommand("workbench.view.extension.codeArena");
      await until("the words, or a program", async () => drivers().length > 0 || /made for another system, so the program inside it cannot run here/.test(await screen()));
      const said = await screen();
      for (const d of drivers()) assert.ok(!d.startsWith(REAL_INSIDE + path.sep), d);
      if (drivers().length === 0) {
        assert.match(said, /Install the extension's package for this system/);
        assert.doesNotMatch(said, /virus scanner|not installed on this computer/);
      }
      await picture("foreign");
    });
  },
  async two() {
    const folderOf = (id) => vscode.extensions.getExtension(id)?.extensionPath;
    const button = (label) => until(`the button ${label}`, async () => (await workbench()).eval(`(() => { const b = [...document.querySelectorAll(".notification-toast .monaco-button")].find((x) => x.offsetParent && x.textContent.trim() === ${JSON.stringify(label)}); b?.click(); return !!b; })()`));
    if (!again) {
      // The editor itself notes in its log that both packages name the same views, commands and settings; the first
      // one's stand. What must not be is a command that the extension host refuses, or a second program.
      await check("beside the old extension the new one waits: one program runs, no command is refused, and it is said", async () => {
        await run("openChat");
        await until("both awake", () => vscode.extensions.getExtension(ID).isActive && vscode.extensions.getExtension(OLD).isActive);
        await until("the old one's chat", async () => (await chat()).eval(`!!${FRAME}.querySelector("textarea:not([disabled])")`));
        await until("the words", async () => /old Code Arena extension \(binchitects\.code-arena [\d.]+\) is still installed/.test(await screen()));
        await until("the button that stays", async () => /Code Arena: two extensions/.test(await screen()));
        assert.equal(drivers().length, 1);
        assert.doesNotMatch(fs.readFileSync(REAL_LOG, "utf8"), /codeArena\.\w+' already exists|already registered/);
        await picture("two");
      });
      await check("the old one's chat goes on working meanwhile", async () => {
        await ask("What is the answer?");
        await until("answer", async () => /forty-two/.test(await chatText()));
      });
      await check("its button takes the old one out, and asks for the window to be loaded anew", async () => {
        await button("Remove the Old Extension");
        await until("the words", async () => /The old Code Arena extension is removed\. Reload the window/.test(await screen()));
        await picture("two-removed");
      });
      await check("asked again before the window is loaded anew, it offers that once more and says nothing of a failure", async () => {
        // The messages in sight, by their own elements: the screen's text keeps a closed one's words for screen readers.
        const toasts = async () => (await workbench()).eval(`[...document.querySelectorAll(".notification-toast")].filter((x) => x.offsetParent).map((x) => x.innerText).join("\\n")`);
        await vscode.commands.executeCommand("notifications.clearAll");
        await until("the first offer gone", async () => (await toasts()) === "");
        await until("the button's new words", async () => /Code Arena: reload the window/.test(await screen()));
        await vscode.commands.executeCommand("codeArena.removeOldExtension");
        await until("the offer again", async () => /The old Code Arena extension is removed\. Reload the window/.test(await toasts()));
        assert.doesNotMatch(await toasts(), /did not remove/);
        await picture("two-asked-again");
      });
      results.push({ name: "the window comes back after Reload Window", ok: false, detail: "it did not" });
      fs.writeFileSync(BEFORE, JSON.stringify(results));
      await button("Reload Window");
      return "goes on after the reload";
    }
    results[results.length - 1] = { name: "the window comes back after Reload Window", ok: true };
    await check("then the new one alone is there and works, with the sessions of before", async () => {
      assert.equal(folderOf(OLD), undefined);
      await run("openChat");
      await until("the chat", async () => (await chat()).eval(`!!${FRAME}.querySelector("textarea:not([disabled])")`));
      await until("its program", () => drivers().length === 1);
      if (REAL_INSIDE) assert.deepEqual(drivers(), [path.join(folderOf(ID), "bin", "code-arena")]);
      assert.doesNotMatch(await screen(), /two extensions/);
      await until("the session of before", async () => /What is the answer/.test(await screen()));
      await picture("two-after");
    });
  },
};

exports.activate = () => {
  void (async () => {
    try { if (await cases[REAL_CASE]()) return; } catch (e) {
      if (results.every((r) => r.ok)) results.push({ name: "the case", ok: false, detail: String(e?.stack ?? e) });
    }
    fs.writeFileSync(`${REAL_RESULT}.part`, JSON.stringify(results));
    fs.renameSync(`${REAL_RESULT}.part`, REAL_RESULT);
    await vscode.commands.executeCommand("workbench.action.quit");
  })();
};
