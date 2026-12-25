// Fixtures for the fake VS Code host (host.js): the lines the driver would send, as the page reads them (stream.ts,
// calls.ts, ask.ts, panels/model.ts). A scene is `{ lines: [...], act(h) }`: its lines are sent after the page says
// `hello`, and `act` may then click or type in the page (h.click, h.type, h.wait). Plain data: no secrets, no real paths.
(function () {
  const MODELS = ["arena-large", "arena-max", "hosted-pro", "local-coder-32b", "local-small", "hosted-fast"];
  const INFO = MODELS.map((id) => ({
    id,
    thinking: id !== "local-small",
    description: id === "local-coder-32b" ? "Runs on this computer" : id === "arena-max" ? "The most capable" : "",
    loaded: id === "local-coder-32b",
    levels: id === "local-small" ? [] : [{ level: "low", label: "Low" }, { level: "medium", label: "Medium" }, { level: "high", label: "High" }],
  }));
  const state = (over) => ({
    type: "state", model: "arena-large", mode: "ask", folder: "/home/dev/shop-api", session: "s1", root: "/home/dev/shop-api",
    branch: "feature/cart-totals", terminals: false, edition: "arena", version: "2.2.0", running: false, thinking: "medium",
    models: MODELS, model_info: INFO, thinking_levels: ["low", "medium", "high"], context: { used: 48200, size: 200000, compact_at: 90 },
    messages: [], rating: { can: true, arena: true }, workbench_mode: "workflow", ...over,
  });

  const DIFF = "--- a/src/cart.rs\n+++ b/src/cart.rs\n@@ -41,7 +41,9 @@\n     pub fn total(&self) -> Money {\n-        self.items.iter().map(|i| i.price).sum()\n+        let sub: Money = self.items.iter().map(|i| i.price * i.qty).sum();\n+        sub - self.discount()\n     }";
  const call = (id, name, subject, extra) => ({ id, name, subject, arguments: { path: subject }, done: true, ok: true, ms: 420, ...extra });
  const ANSWER1 =
    "The cart total ignores quantities and discounts. I found the cause in `Cart::total`, which sums each line's unit price once.\n\n" +
    "Here is the fix, with a test that pins it:\n\n```rust\nimpl Cart {\n    pub fn total(&self) -> Money {\n        let sub: Money = self.items.iter().map(|i| i.price * i.qty).sum();\n        sub - self.discount()\n    }\n}\n```\n\n" +
    "What changed:\n\n- quantities are multiplied in\n- the discount is taken off once, after the sum\n- rounding stays in `Money`\n\n" +
    "| Case | Before | After |\n|---|---|---|\n| 2 x 9.99 | 9.99 | 19.98 |\n| 3 x 5.00, 10% off | 5.00 | 13.50 |\n\n" +
    "Run `cargo test cart` to see it pass. **Note:** the checkout page still reads the old field; that is the next change.";
  const messages = [
    { role: "user", text: "The cart total looks wrong when I add two of the same item. Can you find out why and fix it?", q: 1, turn: 1, tools: [] },
    {
      role: "assistant", text: "", turn: 1, q: 1, tools: ["grep", "read_file", "read_file"],
      tool_calls: [
        call("c1", "grep", "fn total", { text: "src/cart.rs:41:    pub fn total(&self) -> Money {\nsrc/order.rs:88:    fn total(&self) -> Money {" }),
        call("c2", "read_file", "src/cart.rs", { text: "pub struct Cart { items: Vec<Line>, … }" }),
        call("c3", "read_file", "src/money.rs"),
      ],
    },
    {
      role: "assistant", text: ANSWER1, turn: 1, q: 1, tools: ["edit_file", "run_shell"], ended: "ok",
      usage: { model: "arena-large", prompt: 18400, cached: 12100, completion: 1320, ms: 24800, tools_ms: 6200, tok_s: 52.4 },
      tool_calls: [
        call("c4", "edit_file", "src/cart.rs", { text: "Edited src/cart.rs", diff: { path: "src/cart.rs", added: 2, removed: 1, created: false, text: DIFF } }),
        call("c5", "run_shell", "cargo test cart", { arguments: { command: "cargo test cart" }, ms: 12400, text: "running 3 tests\ntest cart::total_counts_quantity ... ok\ntest cart::total_takes_discount ... ok\ntest cart::empty_cart_is_zero ... ok\n\ntest result: ok. 3 passed; 0 failed" }),
      ],
    },
    { role: "user", text: "Now run the whole suite and tell me if anything else broke.", q: 2, turn: 2, tools: [] },
    {
      role: "assistant", text: "One test fails, and it is not from this change: `order::rounds_half_up` expects the old rounding. I left it alone.", turn: 2, q: 2, ended: "ok", tools: ["run_shell"],
      usage: { model: "arena-large", prompt: 21000, cached: 18000, completion: 210, ms: 41000, tok_s: 47.1 },
      tool_calls: [call("c6", "run_shell", "cargo test", { ok: false, arguments: { command: "cargo test" }, ms: 38200, text: "Exit code 101\nrunning 41 tests\n…\ntest order::rounds_half_up ... FAILED\n\nfailures:\n    order::rounds_half_up\n\ntest result: FAILED. 40 passed; 1 failed" })],
    },
  ];

  const plan = { title: "Fix cart totals", review: "approved", steps: [
    { number: 1, title: "Find where the total is summed", status: "done" },
    { number: 2, title: "Multiply by quantity and take the discount", status: "done" },
    { number: 3, title: "Update the checkout page to read the new field", status: "doing" },
    { number: 4, title: "Add a regression test for mixed carts", status: "todo" },
  ] };
  const tasks = (over) => ({ type: "tasks", plan, goal: null, next: [], plan_left: null, checklist: null, waiting: 0, jobs: [], ...over });

  const library = { type: "library", key: "slash",
    builtins: [{ name: "help", description: "What the chat can do" }, { name: "compact", description: "Make room: summarise the thread" }, { name: "model", description: "Choose the model" }, { name: "goal", description: "Work toward a goal over several turns", hint: "TEXT" }, { name: "plan", description: "Make a plan and wait for a review" }, { name: "memory", description: "What Code Arena remembers" }],
    commands: [{ name: "review", description: "Review the changes on this branch", source: "project" }, { name: "release", description: "Cut a release", source: "user" }],
    skills: [{ name: "tdd", description: "Write the failing test first", source: "plugin" }, { name: "migrate", description: "Plan a safe schema migration", source: "project" }] };

  const settingsEntries = [
    ["chat.toolCalls", "enum", ["collapsed", "expanded", "hidden"], "collapsed", "How the chat shows the calls of a turn.", "Chat", "user"],
    ["chat.autoScroll", "bool", null, true, "Keep the chat at its end while the answer is written.", "Chat", "user"],
    ["agent.maxSteps", "integer", null, 60, "The most steps one turn may take before it stops.", "Agent", "user"],
    ["agent.mode", "enum", ["ask", "auto-edit", "plan", "yolo"], "ask", "What runs without asking.", "Agent", "user"],
    ["models.default", "string", null, "arena-large", "The model a new chat starts with.", "Models", "user"],
    ["sandbox.allowNetwork", "bool", null, false, "Let sandboxed commands reach the network.", "Sandbox", "project"],
    ["skills.paths", "string_list", null, ["~/skills", ".arena/skills"], "Folders searched for skills.", "Skills", "project"],
    ["memory.autoRemember", "bool", null, true, "Offer to remember what you tell it more than once.", "Memory", "user"],
  ].map(([key, kind, en, value, description, section, scope], i) => ({ key, kind, enum: en, min: kind === "integer" ? 1 : null, max: kind === "integer" ? 500 : null, default: value, description, section, scope, env: null, value: i === 2 ? 80 : value, source: i === 2 ? "user" : "default", written: i === 2 ? { user: 80 } : {}, in: i === 2 ? ["user"] : [], locked: i === 5 ? "your organization" : null }));

  const panelData = {
    settings_schema: { type: "settings_schema", entries: settingsEntries, problems: [], files: { user: "~/.arena/settings.json", project: ".arena/settings.json" } },
    skills: { type: "skills", can_arena: true, builtin: true, groups: [
      { id: "project", title: "This project", skills: [{ name: "migrate", description: "Plan a safe schema migration, with a rollback.", origin: ".arena/skills/migrate/SKILL.md", open: { project: "migrate" } }, { name: "release-notes", description: "Write the notes from the merged changes.", origin: ".arena/skills/release-notes/SKILL.md", open: { project: "release-notes" } }] },
      { id: "plugin", title: "From plugins", skills: [{ name: "tdd", description: "Write the failing test first, then the code.", origin: "plugin rust-kit", open: null }] },
      { id: "builtin", title: "Built in", skills: [{ name: "review", description: "Review a diff for bugs and unclear code.", origin: "built in", open: null }, { name: "explain", description: "Explain how a part of the code works.", origin: "built in", open: null }] },
    ] },
    memory: { type: "memory", online: true, signed_in: true, denied: false, project: "shop-api", notebook: "~/.arena/memory/shop-api.md", items: [
      { n: 1, text: "Money is always integer cents; never use f64 for prices.", kind: "rule", where: "project", pinned: true, own: true },
      { n: 2, text: "Tests run with `cargo test`; the integration tests need the dev database up.", kind: "fact", where: "project", pinned: false, own: true },
      { n: 3, text: "Prefers short answers with the diff first.", kind: "preference", where: "user", pinned: false, own: true },
    ] },
    hooks: { type: "hooks", trusted: false, digest: "9f2c", items: [{ event: "before_tool", command: "scripts/guard.sh", from: "project" }, { event: "turn_end", command: "notify-send 'Code Arena' done", from: "user" }], waiting: [{ event: "before_tool", command: "scripts/guard.sh", from: "project" }] },
    plugins: { type: "plugins", items: [
      { name: "rust-kit", version: "1.4.0", description: "Cargo helpers, clippy fixes and a test-first skill.", on: true, yours: false, project: true, servers: [{ name: "rust-analyzer", run: "rust-analyzer" }], skills: 2, commands: 3, agents: 0, hooks: 1 },
      { name: "db-tools", version: "0.9.2", description: "Inspect and migrate the dev database.", on: false, yours: true, project: false, servers: [], skills: 1, commands: 2, agents: 1, hooks: 0 },
    ] },
    account: { type: "account", signed_in: true, name: "Dana Reyes", user: "dana", host: "arena.example.test", url: "https://arena.example.test", admin: false, problem: "" },
    providers: { type: "providers", allowed: true, items: [
      { name: "local-server", kind: "chat-api", url: "http://127.0.0.1:8080/v1", key: "none", models: ["local-coder-32b", "local-small"], more: 0 },
      { name: "team-gateway", kind: "chat-api", url: "https://gw.example.test/v1", key: "here", models: ["hosted-pro", "hosted-fast", "arena-max"], more: 4 },
    ], known: [{ name: "Model Hub", kind: "chat-api", url: "https://modelhub.example.test/api/v1", key_env: "MODEL_HUB_API_KEY", about: "Many models behind one key" }] },
    servers: { type: "servers", items: [
      { name: "rust-analyzer", title: "Rust Analyzer", url: "stdio", state: "connected", tools: 9, error: null, next_try: null, protocol: "2025-06-18" },
      { name: "docs", title: "Project docs", url: "https://docs.example.test/mcp", state: "failed", tools: 0, error: "Connection refused (os error 111)", next_try: 30, protocol: null },
    ] },
    permissions: { type: "permissions", rules: [{ rule: "run_shell(cargo test*)", allow: true }, { rule: "run_shell(rm -rf*)", allow: false }, { rule: "edit_file(src/**)", allow: true }] },
    output_styles: { type: "output_styles", current: "concise", items: [{ name: "concise", description: "Short answers, the change first", from: "built in" }, { name: "explain", description: "Teach as it goes", from: "built in" }] },
    sandbox: { type: "sandbox", on: true, text: ["Commands run in a sandbox with write access to this folder only.", "The network is off."] },
  };

  const metrics = { type: "metrics", key: "web:session", cost_known: true, tool_calls: 14,
    total: { turns: 6, ms: 188000, work_ms: 150000, wait_ms: 38000, tools_ms: 52000, prompt: 96000, cached: 71000, completion: 7400, cost: 0.42, tok_s: 49, tok_s_median: 48, tok_s_p95: 61, first_token_ms: 820, think_ms: 21000, thinking_percent: 14 },
    turns: [31, 44, 52, 47, 58, 50].map((t, i) => ({ at: i, ms: 20000 + i * 4000, model_ms: 14000, tools_ms: 5000, wait_ms: 1000, tok_s: t, model: "arena-large" })),
    sessions: [{ id: "s1", day: "2026-12-22", turns: 6, ms: 188000, cost: 0.42, prompt: 96000, completion: 7400 }],
    tools: [{ tool: "run_shell", ms: 31000, calls: 5 }, { tool: "read_file", ms: 1200, calls: 6 }, { tool: "edit_file", ms: 900, calls: 3 }] };

  const ASK = { type: "ask", id: 7, tool: "run_shell", title: "Run a command", subject: "cargo test --workspace", always: "Allows `cargo test` for the rest of this session.", timeless: false, background: false,
    risk: { destructive: 0.04, outside: 0.02, network: 0.01 }, arguments: { command: "cargo test --workspace", cwd: "/home/dev/shop-api" } };
  const ASK_EDIT = { type: "ask", id: 9, tool: "edit_file", title: "Allow edit_file to change this file?", subject: "src/cart.rs", always: "Always for this session: no more questions about file edits.", timeless: false, background: false,
    arguments: { path: "src/cart.rs", tag: "k7fd", edits: [{ at: "12-14", old_string: "…", new_string: "…" }, { at: "20+", old_string: "", new_string: "…" }] },
    change: [
      { path: "src/cart.rs", at: "12-14", added: 2, removed: 2, created: false, more: 0, lines: [[" ", 12, 12, "    pub fn total(&self) -> u64 {"], ["-", 13, 0, "        self.items.iter().sum()"], ["-", 14, 0, "    }"], ["+", 0, 13, "        self.items.iter().map(|i| u64::from(i.price) * u64::from(i.count)).sum()"], ["+", 0, 14, "    } // checked"]] },
      { path: "src/cart.rs", at: "20+", added: 1, removed: 0, created: false, more: 3, lines: [["+", 0, 21, "    // an empty cart costs nothing"]] },
    ] };
  const ASK_RISKY = { type: "ask", id: 8, tool: "run_shell", title: "Run a command", subject: "rm -rf target ../old-build", timeless: true, background: false,
    risk: { destructive: 0.96, outside: 0.93, network: 0.03 }, arguments: { command: "rm -rf target ../old-build" } };

  const schedule = { name: "nightly-tests", prompt: "Run the whole suite and open a note for each failing test.", folder: "/home/dev/shop-api", every: 0, every_words: "", timing: "cron", at: null, cron: "0 2 * * *", cron_words: "every day at 02:00",
    mode: "plan", model: null, on: true, running: false, next: 1, next_words: "tonight at 02:00", last_words: "yesterday at 02:00", last_status: "ok", last_question: null, last_summary: "41 tests, 1 failed", next_times: [], triggers: [], actions: [],
    guard: null, only_if_changes: true, hours: null, retries: 1, retry_delay: 5, timeout: 30, overlap: "skip", catch_up: "once", dry_first: false, confirmed: true, held: false, notes: [], not_run: null };
  panelData.automation = { type: "automation", resident: true, schedule_2_1: true, schedules: [schedule, { ...schedule, name: "weekly-deps", prompt: "Check for outdated dependencies.", cron_words: "every Monday at 09:00", on: false, last_status: null, last_words: null }] };
  const open = (section) => ({ t: "panel", section });
  const S = {
    chat: { lines: [state({ messages }), { type: "settings", values: { "codeArena.chat.toolCalls": "collapsed" } }, tasks({ plan: null })] },
    calls: { lines: [state({ messages }), { type: "settings", values: { "codeArena.chat.toolCalls": "expanded" } }, tasks({ plan: null })] },
    empty: { lines: [state({ context: { used: 0, size: 200000 } })] },
    running: { lines: [
      state({ messages: messages.slice(0, 4), running: true, turn_started_at: Date.now() - 14000, now: Date.now() }),
      { type: "settings", values: { "codeArena.chat.toolCalls": "collapsed" } },
      tasks({ jobs: [{ id: 3, command: "cargo watch -x test", running: true, background: true }] }),
      { type: "reasoning", delta: "Looking at what else reads the cart's total before I change the checkout page." },
      { type: "tool_start", id: "r1", name: "grep", subject: "cart.total", arguments: { pattern: "cart.total" } },
      { type: "tool_end", id: "r1", name: "grep", subject: "cart.total", ok: true, ms: 310, text: "web/checkout.tsx:55: cart.total" },
      { type: "tool_start", id: "r2", name: "run_shell", subject: "cargo test checkout", arguments: { command: "cargo test checkout" } },
      { type: "text", delta: "The checkout page reads `cart.total` directly, so it picks the fix up with no change. " },
      { type: "text", delta: "I am running its tests now to be sure" },
    ] },
    edit: { lines: [state({ messages: messages.slice(0, 2), running: true }), { type: "tool_waiting", id: "w1", name: "edit_file", subject: "src/cart.rs", arguments: ASK_EDIT.arguments }, ASK_EDIT] },
    ask: { lines: [state({ messages: messages.slice(0, 2), running: true }), { type: "tool_waiting", id: "w1", name: "run_shell", subject: "cargo test --workspace", arguments: { command: "cargo test --workspace" } }, ASK] },
    risky: { lines: [state({ messages: messages.slice(0, 2), running: true }), { type: "tool_waiting", id: "w2", name: "run_shell", subject: "rm -rf target ../old-build", arguments: { command: "rm -rf target ../old-build" } }, ASK_RISKY] },
    plan: { lines: [state({ messages }), { type: "settings", values: { "codeArena.chat.toolCalls": "collapsed" } },
      tasks({ goal: { text: "Get the whole suite green", status: "running", turns: 2 }, waiting: 1, checklist: { name: "Release", done: 1, total: 3, items: [{ number: 1, text: "Tests pass", done: true }, { number: 2, text: "Changelog written", done: false }, { number: 3, text: "Version bumped", done: false }] }, jobs: [{ id: 3, command: "cargo watch -x test", running: true, background: true }] })],
      act: async (h) => { await h.click(".bar-line[aria-expanded]"); } },
    notices: { lines: [state({ messages: messages.slice(0, 3) }), { type: "notice", text: "The model changed to arena-max for the next turn." }, { type: "queued", text: "Also check the order module." },
      { type: "turn_end", ok: false, error: "The provider answered 529: overloaded. Tried again 3 times." }, { type: "notice", text: "Context is 91% full: compacting before the next turn." }] },
    menu: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click(".mm-button"); } },
    levels: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click(".mm-button"); } },
    slash: { lines: [state({ messages: messages.slice(0, 3) }), library], act: async (h) => { await h.type("textarea", "/"); } },
    moremodels: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click(".mm-button"); await h.clickText(".mm-row", "More models"); } },
    account: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click(".account-button"); } },
    signin: { lines: [state({ messages: messages.slice(0, 3) })], answers: { account: { type: "account", signed_in: false } }, act: async (h) => { await h.click(".account-button"); } },
    schedules: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click("button[title^='Schedules']"); } },
    more: { lines: [state({ messages: messages.slice(0, 3) })], act: async (h) => { await h.click(".pn-more > button"); } },
    context: { lines: [state({ messages: messages.slice(0, 3) }), { type: "context_detail", context: { used: 48200, size: 200000, compact_at: 90 }, kinds: [{ kind: "system", tokens: 6200 }, { kind: "tools", tokens: 9800 }, { kind: "messages", tokens: 24000 }, { kind: "results", tokens: 8200 }], biggest: [{ at: 4, role: "tool", tokens: 5200, start: "Exit code 101 running 41 tests" }, { at: 2, role: "assistant", tokens: 1800, start: "The cart total ignores quantities" }] }], act: async (h) => { await h.click("button.ring"); } },
    metrics: { lines: [state({ messages: messages.slice(0, 3) }), metrics], act: async (h) => { await h.click(".metrics-button"); } },
    goal: { lines: [state({ messages: messages.slice(0, 3) }), { type: "ui_action", open: "goal", text: "Get the whole suite green" }] },
    tasks: { lines: [state({ messages: messages.slice(0, 3) }), tasks({ goal: { text: "Get the whole suite green", status: "running", turns: 2 }, jobs: [{ id: 3, command: "cargo watch -x test", running: true, background: true }] }), { type: "ui_action", open: "tasks" }] },
    nofolder: { status: { state: "nofolder", text: "" }, lines: [] },
    nocli: { status: { state: "nocli", text: "The program was not found in PATH or at the chosen path." }, lines: [] },
    starting: { status: { state: "starting", text: "Starting Code Arena…" }, lines: [] },
    gate: { lines: [state({ messages: messages.slice(0, 3) }), { t: "gate", held: true, text: "No Arena project is chosen for this folder. Choose one to start." }] },
  };
  // An answer with every kind of block, the questions of the agent (waiting, and closed), and pictures over the box.
  const MARKDOWN =
    "# What I found\n\nThe total is wrong in **two places**, *not one*, and ~~the test~~ no test covers it. See [the guide](https://example.com/guide \"Guide\"), [src/cart.rs](src/cart.rs#L41) and https://example.com/a_b?c=1.\n\n" +
    "## Steps\n\n1. Read `Cart::total`\n   - it sums prices\n   - it leaves out:\n     - quantities\n     - discounts\n2. Change it:\n   ```rust:src/cart.rs\n   let sub: Money = self.items.iter().map(|i| i.price * i.qty).sum();\n   ```\n10. Run the tests again, all of them, since a line this long has to wrap to the next one under its own words\n\n" +
    "- [x] the sum\n- [ ] the checkout page\n\n### Before and after\n\n| Case | Before | After | Where it is read |\n|:--|--:|--:|:-:|\n| 2 x 9.99 | 9.99 | **19.98** | `checkout.tsx` |\n| 3 x 5.00, 10% off | 5.00 | 13.50 | `order.rs` |\n\n" +
    "> A quote of the issue,\n> over two lines.\n>\n> > And one inside it.\n\n> [!WARNING]\n> The old field is still read by the checkout page.\n\n> [!TIP] A title of its own\n> - run `cargo test cart`\n\n    an indented block\n      of code\n\n---\n\n<b>HTML</b> stays words, and ![a picture](https://example.com/p.png) is a link. As the notes say[^1], see [the docs][d].\n\n[^1]: Rounding is a change of its own.\n[d]: https://example.com/docs";
  const RTL = "## نتیجه\n\nجمع سبد خرید **اشتباه** بود و در `Cart::total` درست شد.\n\n- تعداد ضرب می‌شود\n- تخفیف یک بار کم می‌شود\n  1. اول\n\n> نقل قول\n\n| حالت | بعد |\n|---|---|\n| دو عدد | 19.98 |\n\nAnd a line in English.";
  const said = (text) => state({ messages: [messages[0], { role: "assistant", text, turn: 1, q: 1, tools: [], ended: "ok" }] });
  const QUESTION = { header: "Rounding", question: "How should a line's total be rounded?", multi: false, options: [{ label: "Half up", description: "As the old code did, and the invoices expect" }, { label: "Half to even", description: "Less drift over many lines" }, { label: "Not at all" }] };
  const CHECKS = { header: "Checks", question: "What should run before I commit?", multi: true, options: [{ label: "The cart's tests" }, { label: "The whole suite", description: "About a minute" }, { label: "The linter" }] };
  const asking = (questions) => [state({ messages: messages.slice(0, 2), running: true }), { type: "question", id: 1, questions }];
  S.markdown = { lines: [said(MARKDOWN)] };
  S.rtl = { lines: [said(RTL)] };
  S.question = { lines: asking([QUESTION]) };
  S.questions = { lines: asking([QUESTION, CHECKS]), act: async (h) => { await h.click(".question-option input"); await h.click("input[type=checkbox]"); await h.type(".question:nth-child(2) .question-own", "and the docs' links"); } };
  S.answered = { lines: [...asking([QUESTION, CHECKS]), { type: "question_closed", id: 1, answers: [{ picked: ["Half up"] }, { picked: ["The cart's tests", "The linter"], text: "and the docs' links" }] },
    { type: "question", id: 2, questions: [QUESTION] }, { type: "question_closed", id: 2, skipped: true }, { type: "question", id: 3, questions: [CHECKS] }, { type: "question_closed", id: 3, why: "the turn ended" }],
    act: async (h) => { await h.click(".ask-row"); } };
  S.pictures = { lines: [state({ attach: { arena: false, pictures: true, most_bytes: 5242880 }, model_info: INFO.map((m) => ({ ...m, vision: false })), messages: [{ ...messages[0], attachments: [{ id: "f0", name: "cart.png", size: 18200, kind: "image", thumb: "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='128' height='80'%3E%3Crect width='128' height='80' fill='%234a90d9'/%3E%3C/svg%3E" }] }, messages[2]] })],
    act: async (h) => {
      const d = new DataTransfer();
      for (const [name, w] of [["a-screenshot-with-a-long-name.png", 640], ["huge.png", 3000]]) {
        const c = document.createElement("canvas");
        [c.width, c.height] = [w, 400];
        const g = c.getContext("2d");
        const px = g.createImageData(w, 400);
        for (let i = 0; i < px.data.length; i++) px.data[i] = i % 4 === 3 ? 255 : (i * 2654435761) >>> (w > 640 ? 24 : 30);
        g.putImageData(px, 0, 0);
        d.items.add(new File([await new Promise((r) => c.toBlob(r))], name, { type: "image/png" }));
      }
      document.querySelector(".box").dispatchEvent(new DragEvent("drop", { dataTransfer: d, bubbles: true, cancelable: true }));
      await h.wait(600);
    } };
  // While it works: a message waiting for this answer in the thread, and the queue over the box; and a queue held.
  const waits = [
    { id: 1, text: "Also cover the empty cart", later: false },
    { id: 2, text: "Then write the changelog entry for this and name the tests that were added", later: true, after: true, quote: "integer cents" },
    { id: 3, text: "نام آزمون‌ها را هم بنویس", later: true, after: true },
    { id: 4, text: "/review the change", later: true, after: true },
    { id: 5, text: "Compare it with this drawing", later: true, after: true, attachments: [{ id: "f1", name: "cart.png", size: 18200 }] },
    { id: 6, text: "Commit it", later: true, after: true },
  ];
  S.queue = { lines: [state({ messages: messages.slice(0, 4), running: true, turn_started_at: Date.now() - 14000, now: Date.now(), queued: waits, while_working: "steer", queue: { says: "They run one after the other when this answer is over." } })],
    act: async (h) => { await h.type(".box textarea", "And another thing"); } };
  S.queueheld = { lines: [state({ messages: messages.slice(0, 4), queued: waits.slice(1).map((w) => ({ ...w, files_gone: w.id === 5, again: w.id === 2 })), while_working: "queue", queue: { held: "left", says: "Held: Code Arena ended before these were sent. Continue, or clear." } })] };
  S.trust = { lines: [state({ messages: messages.slice(0, 3) })] };
  for (const id of ["settings", "skills", "memory", "hooks", "plugins", "providers", "servers", "permissions"]) {
    S[id] = { lines: [state({ messages: messages.slice(0, 3) }), open(id)] };
  }
  window.__scenes = S;
  window.__panelData = panelData;
  window.__library = library;
  window.__metrics = metrics;
  window.__state = state;
  window.__messages = messages;
})();
