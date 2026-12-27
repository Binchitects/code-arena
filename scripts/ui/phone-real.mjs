// The Android app's page over the app's own engine, with a real computer beside it (`code-arena phone serve`, on
// 127.0.0.1): every screen, by touches on the page, over real sessions, real files and real runs. Only the model is a
// stand-in (fake-model.py), and so is Arena. The shell's part (its code field, its sheets) is said by this script. No
// account, no model and no key of anybody's: a home of its own, deleted after. What only a phone has (the camera,
// Android's Back, the keyboard, the notices, the sheets as they are drawn) is not here.
//
//   cd web && npx vite build --mode android; cd ..
//   cargo build -p ca-cli; cargo build -p ca-phone --examples
//   node scripts/ui/phone-real.mjs [FOLDER for the pictures] [--only reads,works,asks,lent,flows]
//
// Five parts at the same time, each with a world of its own (phone-computer.mjs). A step that fails is named with what
// was said last each way, and the steps after it go on.
import { mkdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { ROOT } from "./phone-shell.mjs";
import { arena as standInArena, must, short, sleep, world } from "./phone-computer.mjs";

const args = process.argv.slice(2);
const only = args.includes("--only") ? args[args.indexOf("--only") + 1].split(",") : undefined;
const out = args[0] && !args[0].startsWith("--") ? args[0] : join(ROOT, "target/ui/phone-real");
mkdirSync(out, { recursive: true });

let failed = 0;

/** What a part's steps are done with: its world, its pictures by number, and `step`. */
async function part(name, settings, steps) {
  const say = (words) => console.log(`${name.padEnd(6)} ${words}`);
  let w;
  try {
    w = await world(settings);
    let shots = 0;
    const shot = (what) => w.page.shot(join(out, `${name}-${String(++shots).padStart(2, "0")}-${what}.png`));
    /** `need`: without it the rest of the part is worth nothing. */
    const step = async (words, what, need = false) => {
      const [page, told, shown] = [w.page.heard.length, w.engine.told.length, w.engine.shown.length];
      const began = Date.now();
      try {
        await what();
        say(`ok   ${words} (${((Date.now() - began) / 1000).toFixed(1)} s)`);
      } catch (e) {
        failed++;
        say(`FAIL ${words}: ${e.message}`);
        for (const [who, lines] of [["page to engine", w.page.heard.slice(page)], ["engine to page", w.engine.told.slice(told)], ["engine to shell", w.engine.shown.slice(shown)]]) {
          console.log(`  ${who}, the last of ${lines.length}:`);
          for (const m of lines.slice(-10)) console.log(`       ${short(m)}`);
        }
        await w.page.shot(join(out, `WRONG-${name}-${failed}.png`)).catch(() => {});
        if (need) throw e;
      }
    };
    await steps({ ...w, shot, step, say });
    await step("nothing went wrong in the page, and it held to the rules of what it may say", async () => {
      must(!w.page.said.length, w.page.said.join("; "));
      const said = new Set(w.page.heard.map((m) => m.type));
      must(![...said].some((t) => /allow|yes|approve/.test(t)), [...said].join(" "));
      say(`     the page said: ${[...said].join(" ")}`);
    });
  } catch (e) {
    // A step said it already; a world that did not come up says it here.
    if (!w) failed++;
    say(`the rest was not done: ${e.message}`);
  } finally {
    await w?.close();
  }
}

/** The first request of the long chat is there; its words are the chat's title too. */
const FIRST = "[...document.querySelectorAll('.ph-thread .user')].some((e) => e.innerText.includes('for the 1. time'))";
/** Nothing is under the screen: Android's Back would put the app behind, as the app asks the same of the web view. */
const LOWEST = "navigation.canGoBack === false";

const parts = {
  // Reading: the first start, pairing, the lists, a long chat, the search; the computer away, and Arena.
  reads: () => part("reads", {}, async ({ page, engine, code_arena, instance, has, press, writeIn, write, send, tab, row, chat, rests, at, pair, shot, step, say, ...w }) => {
    await code_arena("--mode", "yolo", "-p", "please edit the greeting");
    await code_arena("--mode", "yolo", "-p", "a mixed turn");
    await code_arena("--mode", "yolo", "-p", "یک پاسخ persian");
    for (let i = 1; i <= 14; i++) await code_arena("--mode", "yolo", ...(i > 1 ? ["-c"] : []), "-p", `hello there, for the ${i}. time`);
    // One in the mode where the person is asked: a phone may write there.
    await code_arena("--mode", "ask", "-p", "good morning, politely");
    await code_arena("phone", "on");
    const arena = await standInArena({ run: w.run });

    await step("the first start says what to do, and leads to the shell's screen", async () => {
      await has("Connect a computer");
      await shot("first-start");
      await press("Connect a computer");
      await engine.until((m) => m.type === "show_screen" && m.what === "pair", 0);
    });
    await step("a computer is paired: its sessions are the list, and Back there leaves the app", async () => {
      await pair();
      await has("Finished today");
      await has("a mixed turn");
      await shot("work");
      must(await page.evaluate(LOWEST), "something is under the first list");
      const app = engine.told.findLast((m) => m.type === "app_state" && m.computer.away === false);
      say(`     the computer serves: ${app.can.join(" ") || "nothing"}; the phone may: ${app.rights.join(" ")}`);
    }, true);
    await step("History has them by their day", async () => {
      await press("History");
      await has("Today");
      must((await at()) === "#history", await at());
      await shot("history");
    });
    await step("a chat is opened and read, its beginning by scrolling up", async () => {
      await chat("hello there");
      await page.until("document.querySelectorAll('.ph-item').length > 3");
      await has("for the 14. time");
      await shot("chat");
      for (let i = 0; i < 12 && !(await page.evaluate(FIRST)); i++) {
        for (let j = 0; j < 3; j++) await page.swipe([180, 200], [180, 640], 6);
        await sleep(300);
      }
      await page.until(FIRST);
      must(await page.evaluate("(() => { const t = document.querySelector('.ph-thread'); return t.scrollHeight - t.scrollTop - t.clientHeight > 1000; })()"), "the thread sprang back to its end");
      await shot("chat-up");
    });
    await step("Back goes one screen back at a time, to the list that is the lowest", async () => {
      await page.back();
      await page.until("location.hash === '#history'");
      await row("hello there");
      await page.until("document.querySelector('.ph-thread .ph-item')");
      await press("About this chat");
      await page.until("location.hash.startsWith('#about/')");
      await page.back();
      await page.until("location.hash.startsWith('#chat/')");
      await page.back();
      await page.until("location.hash === '#history'");
      await page.back();
      await page.until("['', '#work'].includes(location.hash)");
      await has("Finished today");
      must(await page.evaluate(LOWEST), "something is under the first list");
    });
    await step("a right-to-left chat stands from right to left", async () => {
      await chat("پاسخ");
      must((await page.evaluate("getComputedStyle(document.querySelector('.ph-thread .user [dir]')).direction")) === "rtl", "the request is not from right to left");
      await shot("persian");
    });
    await step("a word is found in a chat's text, and the hit opens there", async () => {
      await tab("Work");
      await page.tap(".ph-screen:not([hidden]) .ph-pill");
      await writeIn(".ph-screen:not([hidden]) .ph-search input", "3. time");
      await page.until("document.querySelector('.ph-hit')");
      await shot("search");
      await page.tap(".ph-hit");
      await has("for the 3. time");
      await shot("hit");
      await page.back();
      await page.until("location.hash === '#search'");
      must((await page.evaluate("document.querySelectorAll('.ph-hit').length")) > 0, "the hits are gone");
    });
    await step("the computer goes away: the top line says it, and what is kept is grey", async () => {
      await chat("politely");
      await tab("Work");
      process.kill(instance().pid);
      await page.until("document.querySelector('.ph-top')");
      await page.until("__shown().querySelector('.ph-grey')");
      say(`     the top line: ${await page.evaluate("document.querySelector('.ph-top').innerText.replace(/\\s+/g, ' ')")}`);
      await shot("away");
    });
    await step("a chat that was read is there without it, and takes words for later", async () => {
      await chat("politely");
      await has("What you write is kept here until");
      await write("And later this.");
      await shot("kept-chat");
    });
    await step("signed in to Arena, its chats are on the list", async () => {
      await tab("History");
      const from = engine.shown.length;
      engine.shell({ type: "shell_signin", url: arena.url, address: "127.0.0.1", user: "sara", budget: 10 }, "a password with a blank");
      const ca = await engine.until((m) => m.type === "show_ca" || (m.type === "show_signin" && m.state !== "working"), from);
      if (ca.type === "show_ca") engine.shell({ type: "shell_ca", sha256: ca.sha256, trust: true });
      await has("The basket's total");
      say(`     the top line: ${await page.evaluate("document.querySelector('.ph-top').innerText.replace(/\\s+/g, ' ')")}`);
      await shot("arena-list");
    });
    await step("a chat goes on through Arena", async () => {
      await chat("The basket's total");
      await has("It is taken off twice.");
      await send("Where is it taken off?");
      await page.until("document.querySelectorAll('.ph-thread .user').length === 2 && document.querySelectorAll('.ph-thread .assistant').length === 2 && __shown().querySelector('.ph-write textarea').value === ''");
      await rests();
      await shot("arena-chat");
    });
    await step("a new chat is begun through Arena", async () => {
      await tab("New");
      await has("goes through Arena");
      await writeIn(".ph-screen:not([hidden]) .ph-new textarea", "Give me five names for the summer sale.");
      await shot("new-arena");
      await press("Start the chat");
      await page.until("location.hash.startsWith('#chat/')");
      await page.until("document.querySelector('.ph-thread .assistant')");
      await has("Give me five names");
      await shot("new-arena-chat");
    });
    await step("Arena goes away too: words that are not sent stay, and nothing says they went", async () => {
      await rests();
      arena.kill();
      await write("And five for winter?");
      // It may be known to be away by now: then nothing is sent, and the box says so. Else Send is touched, and it is said then.
      const said = "[...document.querySelectorAll('.ph-says, .ph-again, .ph-queue')].some((e) => /away|not sent|cut off|waits/.test(e.innerText))";
      for (let i = 0; !(await page.evaluate(said)); i++) {
        must(i < 60, "nothing says that Arena is away");
        if (await page.evaluate("!!__shown().querySelector('.ph-ways .primary:not(:disabled)')")) await page.tap(".ph-screen:not([hidden]) .ph-ways .primary:not(:disabled)", 0).catch(() => {});
        await sleep(250);
      }
      await shot("arena-away");
      must((await page.evaluate("document.body.innerText + __shown().querySelector('.ph-write textarea')?.value")).includes("And five for winter?"), "the words are gone");
    });
    await step("the computer is back: its list is, and the words that waited are in their box and go", async () => {
      await code_arena("phone", "off");
      await code_arena("phone", "on");
      await tab("Work");
      if (await page.evaluate("[...document.querySelectorAll('.ph-top button')].some((b) => __named(b, 'Try now'))")) await press("Try now").catch(() => {});
      await page.until("!__shown().querySelector('.ph-grey')", 40_000);
      await chat("politely");
      await page.until("__shown().querySelector('.ph-write textarea')?.value === 'And later this.'");
      await shot("back");
      await press("Send");
      await page.until("[...document.querySelectorAll('.ph-thread .user')].some((e) => e.innerText.includes('And later this.'))");
      await rests();
    });
  }),

  // Work of the phone's own: a driver the computer starts for it. Send, the ways while it runs, what waits, Stop, what changed.
  works: () => part("works", {}, async ({ page, unfold, engine, code_arena, has, hasNot, press, write, send, writeIn, rests, begins, answer, pair, shot, step, say, work }) => {
    await code_arena("phone", "on");
    await step("paired with a computer where nothing was done yet", async () => {
      await pair();
      await has("Nothing runs and nothing waits");
      await shot("work-empty");
    }, true);
    await step("a new chat begins on the computer, and asks before it changes a file", async () => {
      await press("New");
      await has("shop");
      await writeIn(".ph-screen:not([hidden]) .ph-new textarea", "Please edit the greeting");
      await shot("new");
      await press("Start the chat");
      await page.until("location.hash.startsWith('#chat/')");
      await has("Open the question");
      await shot("question");
      must(readFileSync(join(work, "src/main.rs"), "utf8").includes('"hello"'), "the file is changed already");
    }, true);
    await step("the question's sheet has all of it, Allow comes a moment later, and one press lets the file be changed", async () => {
      const sheet = await answer(true);
      say(`     the sheet: ${short({ title: sheet.title, rows: sheet.rows, warning: sheet.warning })}`);
      await has("Done.");
      await rests();
      must(readFileSync(join(work, "src/main.rs"), "utf8").includes('"hello, world"'), "the file is not changed");
      await shot("allowed");
    });
    await step("the changed file is on its screens, line for line", async () => {
      await has("1 file changed");
      await page.tap(".ph-thread .ph-link-row");
      await page.until("location.hash.startsWith('#changes/')");
      await page.until("document.querySelector('.ph-files .ph-file')");
      await shot("changes");
      await page.tap(".ph-files .ph-file");
      await page.until("document.querySelector('.ph-diff .diff-line.in')");
      must((await page.evaluate("document.querySelector('.ph-diff .diff-line.in .text').innerText")).includes('"hello, world"'), "the new line is not there");
      await shot("change");
      await page.back();
      await page.until("location.hash.startsWith('#changes/')");
      await page.back();
      await page.until("location.hash.startsWith('#chat/')");
    });
    await step("words are sent in the same chat", async () => {
      await send("Good, and good morning");
      await page.until("[...document.querySelectorAll('.ph-thread .user')].some((e) => e.innerText.includes('good morning'))");
      await page.until("__shown().querySelector('.ph-write textarea').value === ''");
      await has("Tell me what to change next.");
      await rests();
      await shot("sent");
    });
    await step("Stop ends the turn that runs", async () => {
      await send("Count slowly");
      await has("Step 3 of 40 done.");
      await shot("running");
      await press("Stop");
      await rests();
      await hasNot("Step 40 of 40 done.");
      await shot("stopped");
    });
    await step("words written while it works wait in the queue, which says whose they are", async () => {
      await send("Again, count slowly");
      await has("Step 2 of 40 done.");
      for (const words of ["First good evening", "Then good night", "Then sleep well"]) {
        await write(words);
        if (words.startsWith("First")) await shot("two-ways");
        await press("Queue");
        await page.until("__shown().querySelector('.ph-box > .ph-write textarea').value === ''");
      }
      await has("3 messages wait");
      await unfold();
      await has("From Pixel 8");
      await shot("queue");
    });
    const waiting = "[...document.querySelectorAll('.ph-wait-words')].map((e) => e.innerText).join('|')";
    await step("what waits is moved, changed, removed and held", async () => {
      await press("Hold");
      await has("Continue");
      await page.tap(".ph-wait", 2);
      await press("Up");
      await page.until(`${waiting} === 'First good evening|Then sleep well|Then good night'`);
      await shot("queue-tools");
      await press("Change");
      await page.until("document.querySelector('.ph-queue textarea')");
      await page.tap(".ph-queue textarea");
      await page.evaluate("document.querySelector('.ph-queue textarea').select()");
      await page.type("Then rest well");
      await shot("queue-change");
      await press("Save");
      await page.until(`${waiting} === 'First good evening|Then rest well|Then good night'`);
      await page.tap(".ph-wait", 0);
      await press("Remove");
      await page.until(`${waiting} === 'Then rest well|Then good night'`);
      await has("2 messages wait");
    });
    await step("held, it waits at the turn's end too; Continue lets one after the other begin", async () => {
      await press("Stop");
      await rests();
      await has("2 messages wait");
      say(`     held, it says: ${await page.evaluate("document.querySelector('.ph-queue-words .muted')?.innerText")}`);
      await shot("queue-held");
      begins();
      await press("Continue");
      await page.until("!document.querySelector('.ph-queue')", 40_000);
      await rests(2);
      const said = await page.evaluate("[...document.querySelectorAll('.ph-thread .user')].map((e) => e.innerText)");
      must(said.at(-2)?.includes("Then rest well") && said.at(-1)?.includes("Then good night"), said.join(" | "));
      await shot("queue-done");
    });
    await step("Into this run: words are read by the turn that waits for a yes", async () => {
      await send("Please ask first");
      await has("Open the question");
      await write("And say good bye");
      await press("Into this run");
      await page.until("document.querySelector('.ph-thread .queued')");
      await shot("into-this-run");
      const from = engine.told.length;
      await answer(true);
      await rests();
      // One turn, not two: the words were read by the one that ran.
      const turns = engine.told.slice(from).filter((m) => m.type === "turn_end").length;
      must(turns === 1, `${turns} turns ended`);
      await shot("into-this-run-read");
    });
    await step("a waiting message goes into the run by its own button", async () => {
      await send("Please ask again");
      await has("Open the question");
      await send("Then good day", "Queue");
      await has("1 message waits");
      await unfold();
      await page.tap(".ph-wait");
      await page.tap(".ph-wait-tools button");
      await page.until("!document.querySelector('.ph-queue')");
      await answer(true);
      await rests();
    });
    await step("a no to a question lets nothing run", async () => {
      await send("Please ask once more");
      await has("Open the question");
      const n = engine.told.length;
      await answer(false);
      await rests();
      must(engine.told.slice(n).some((m) => m.type === "answered" && m.answer === "no"), "nothing says it was denied");
      await shot("denied");
    });
    await step("Remove all empties the queue", async () => {
      await send("Count slowly once more");
      await has("Step 2 of 40 done.");
      for (const words of ["Then one", "Then two"]) {
        await send(words, "Queue");
      }
      await has("2 messages wait");
      await unfold();
      await press("Remove all");
      await press("Really remove them all?");
      await page.until("!document.querySelector('.ph-queue')");
      await press("Stop");
      await rests();
    });
  }),

  // What the agent asks for and works through: its choices, a plan, sub-agents, jobs.
  asks: () => part("asks", {}, async ({ page, engine, code_arena, has, press, write, send, writeIn, rests, answer, pair, shot, step, say }) => {
    await code_arena("phone", "on");
    await step("paired", pair, true);
    await step("the agent's question is answered with its choices and with own words", async () => {
      await press("New");
      await has("shop");
      await writeIn(".ph-screen:not([hidden]) .ph-new textarea", "Say which one to take");
      await press("Start the chat");
      await page.until("document.querySelector('.ph-thread .question-option')", 40_000);
      await shot("choice");
      await page.tap(".ph-thread .question-option", 1);
      await page.tap(".ph-thread .question-option", 2);
      await writeIn(".ph-thread .question:last-of-type .question-own, .ph-thread .question:nth-of-type(2) .question-own", "And the search");
      await shot("choice-made");
      await press("Send answer");
      await page.until("document.querySelector('.ph-thread .answered')");
      await rests();
      await page.tap(".ph-thread .answered .ask-row");
      await has("Postgres");
      await has("And the search");
      await shot("choice-closed");
    }, true);
    await step("a question is skipped", async () => {
      await send("Again, which one");
      await press("Skip", 40_000);
      await rests();
    });
    // Whatever screen a step before this one was left on.
    const into = async () => {
      for (let i = 0; i < 4 && !(await page.evaluate("location.hash")).startsWith("#chat/"); i++) (await page.back(), await sleep(300));
    };
    await step("sub-agents are listed while they work, and one tells what it did", async () => {
      await send("Now delegate it");
      await press("About this chat");
      await has("Review the greeting", 40_000);
      await shot("about-agents");
      await page.tap(".ph-item-row .ph-item-words");
      await page.until("location.hash.startsWith('#task/')");
      await has("Survey the tests");
      await shot("agent");
      // As it ends, what it found is there without a touch.
      await has("prints a greeting and nothing else", 60_000);
      await shot("agent-done");
      const one = engine.told.findLast((m) => m.type === "agent_task");
      must(one && !engine.told.some((m) => m.type === "app_note" && m.of === "agent_task"), "the task was not answered in time");
      await page.back();
      await page.until("location.hash.startsWith('#about/')");
      await page.back();
      await page.until("location.hash.startsWith('#chat/')");
      await rests();
    });
    await step("a command that goes on in the background is a job, and is stopped from here", async () => {
      await into();
      await send("Please serve it");
      await has("Open the question");
      const sheet = await answer(true);
      say(`     the sheet: ${short({ title: sheet.title, rows: sheet.rows })}`);
      await rests();
      await press("About this chat");
      await has("sleep 1000");
      await shot("about-job");
      await press("Stop");
      await page.until("[...document.querySelectorAll('.ph-item-row')].some((e) => e.innerText.includes('sleep 1000') && e.innerText.includes('Stopped'))");
      await shot("about-job-stopped");
      await page.back();
      await page.until("location.hash.startsWith('#chat/')");
    });
    await step("About shows the plan the chat works through", async () => {
      // This model never does its plan's steps, so the turn goes on until it is stopped.
      await into();
      await send("Make a plan of it");
      await press("About this chat");
      await has("Plan: A friendlier greeting");
      await has("Asks before it changes a file or runs a command");
      await shot("about-plan");
      await page.back();
      await press("Stop");
      await rests();
    });
  }),

  // An editor on the computer lends its session: both sides see one chat.
  lent: () => part("lent", {}, async ({ page, unfold, engine, code_arena, has, hasNot, press, write, send, tab, row, rests, begins, answer, asks, sheet, ide, pair, shot, step, say }) => {
    await code_arena("phone", "on");
    await step("paired", pair, true);
    let editor;
    await step("the session an editor has open is on the list, and says so", async () => {
      editor = await ide();
      editor.say({ type: "send", text: "Good morning from the desk" });
      await editor.next((m) => m.type === "turn_end");
      await tab("History");
      await row("from the desk", 40_000);
      await has("Good morning from the desk");
      await rests(0);
      const r = engine.told.filter((m) => m.type === "phone_list").flatMap((m) => m.rows ?? []).findLast((r) => r.title?.includes("from the desk"));
      say(`     its row: ${short(r)}`);
      await shot("chat");
    }, true);
    await step("what is sent here is in the editor, and its answer in both", async () => {
      await send("Good evening from the phone");
      await editor.next((m) => m.type === "user" && m.text === "Good evening from the phone");
      await editor.next((m) => m.type === "turn_end");
      await rests();
    });
    await step("what the editor asks for shows here while it runs, and both queue: each row says whose it is", async () => {
      editor.say({ type: "send", text: "Count slowly at the desk" });
      await has("Step 2 of 40 done.");
      editor.say({ type: "send", text: "Desk words after it", when: "after" });
      await send("Phone words after it", "Queue");
      await has("2 messages wait");
      await unfold();
      await has("From Pixel 8");
      const rows = await page.evaluate("[...document.querySelectorAll('.ph-wait')].map((e) => e.innerText.replace(/\\n+/g, ' / '))");
      say(`     what waits: ${rows.join(" | ")}`);
      must(rows.length === 2 && rows.some((r) => r.startsWith("Desk words") && /From (?!Pixel)/.test(r)), rows.join(" | "));
      await shot("queue-of-both");
    });
    await step("a session that is switched to do everything without asking keeps what waits, and nothing is written into it", async () => {
      editor.say({ type: "mode", mode: "yolo" });
      await has("without asking");
      await has("message", 5000);
      await shot("yolo");
      must(await page.evaluate("!__shown().querySelector('.ph-write textarea')"), "there is a box to write in");
      await press("Stop");
      await page.until("!__shown().querySelector('.ph-stop')");
      // Held by the stop, and nothing here continues or clears it: the sentence says where that is done.
      await has("Continue it or clear it on");
      must(await page.evaluate("!document.querySelector('.ph-queue-head > button:not(.ph-queue-open), .ph-queue-foot button, .ph-wait-tools button')"), "a queue that is only told has buttons");
      await shot("yolo-stopped");
      begins();
      editor.say({ type: "mode", mode: "ask" });
      await hasNot("without asking");
      if (await page.evaluate("[...document.querySelectorAll('.ph-queue-head button')].some((b) => __named(b, 'Continue'))")) await press("Continue");
      await page.until("!document.querySelector('.ph-queue')", 40_000);
      await rests(2);
    });
    await step("a question answered at the computer closes here, its open sheet too", async () => {
      editor.all.length = 0;
      await send("Please ask first");
      const ask = await editor.next((m) => m.type === "ask");
      const from = engine.shown.length;
      await asks();
      const open = await sheet(from);
      editor.say({ type: "answer", id: ask.id, answer: "yes" });
      const end = await engine.until((m) => (m.type === "show_sheet" && m.sheet === open.sheet && m.state === "elsewhere") || (m.type === "show_sheet_end" && m.sheet === open.sheet), from);
      say(`     the sheet then: ${short({ ...end, rows: undefined })}`);
      engine.shell({ type: "shell_sheet", sheet: open.sheet, press: "close" });
      await rests();
      await shot("answered-there");
    });
    await step("a question allowed here goes on in the editor, which is told who said it", async () => {
      editor.all.length = 0;
      begins();
      editor.say({ type: "send", text: "Please ask again" });
      await answer(true);
      const said = await editor.next((m) => m.type === "answered");
      must(said.answer === "yes" && said.by === "Pixel 8", short(said));
      await rests();
    });
    await step("the editor is closed: the chat is still there, and goes on from here", async () => {
      editor.end();
      await tab("Work");
      await row("from the desk");
      await page.until("document.querySelector('.ph-thread .ph-item')");
      await send("Good night from the phone alone");
      await page.until("[...document.querySelectorAll('.ph-thread .user')].some((e) => e.innerText.includes('phone alone'))", 40_000);
      await rests();
      await shot("goes-on");
    });
  }),

  // What runs by itself: a schedule, its run, its question and its output; a background task.
  flows: () => part("flows", {}, async ({ page, engine, code_arena, has, press, writeIn, tab, row, answer, notes, pair, shot, step, say, work }) => {
    await code_arena("schedule", "add", "greeting", "--every", "2h", "--mode", "ask", "good morning every day");
    await code_arena("schedule", "add", "careful", "--every", "4h", "--mode", "ask", "please ask first");
    await code_arena("schedule", "add", "long", "--cron", "0 9 * * 1-5", "--mode", "ask", "count slowly");
    await code_arena("schedule", "off", "long");
    await code_arena("phone", "on");
    await step("paired", pair, true);
    const card = (name) => `[...document.querySelectorAll('.ph-flow')].find((e) => e.innerText.startsWith(${JSON.stringify(name)}))`;
    const press_in = async (name, words) => {
      await page.tapOn(`[...document.querySelectorAll('button')].find((b) => ${card(name)}?.contains(b) && !b.disabled && __named(b, ${JSON.stringify(words)}))`, 40_000);
    };
    await step("the schedules are listed, with when each runs next", async () => {
      await press("Schedules");
      await page.until("document.querySelectorAll('.ph-flow').length === 3");
      await shot("schedules");
    }, true);
    await step("Run now runs one, and what it wrote is read", async () => {
      await press_in("greeting", "Run now");
      await has("Last run:", 40_000);
      await shot("ran");
      const fold = `${card("greeting")}?.querySelector('.ph-fold')`;
      await page.until(`!!${fold}`);
      if (await page.evaluate(`${fold}.getAttribute('aria-expanded') === 'false'`)) await page.tapOn(fold);
      await page.until(`${fold}?.getAttribute('aria-expanded') === 'true'`);
      await press_in("greeting", "Output");
      await has("What I found", 40_000);
      await shot("output");
      await page.back();
      await page.until("location.hash === '#schedules'");
    });
    await step("a run that wants a yes says so, and is answered here", async () => {
      await press_in("careful", "Run now");
      await page.until(`${card("careful")}?.innerText.includes('Open the question')`, 40_000);
      await shot("waits");
      await tab("Work");
      await has("Needs you");
      await shot("needs-you");
      const sheet = await answer(true);
      say(`     the sheet: ${short({ title: sheet.title, rows: sheet.rows, warning: sheet.warning })}`);
      await page.until("!__shown().innerText.toLowerCase().includes('needs you')", 40_000);
      await shot("answered");
    });
    await step("one that runs is stopped", async () => {
      if ((await page.evaluate("location.hash")).startsWith("#chat")) await tab("Work");
      await press("Schedules");
      await notes();
      await press_in("long", "Run now");
      await has("long runs now.");
      await shot("runs");
      await notes();
      await press_in("long", "Stop");
      await page.until(`/stopped/i.test(${card("long")}?.innerText)`, 40_000);
      await shot("stopped");
    });
    await step("a background task is begun, asks for what it needs, and says what it did", async () => {
      await tab("New");
      await press("Background task");
      await has("shop");
      await page.tap(".ph-check input");
      await writeIn(".ph-screen:not([hidden]) .ph-new textarea", "Please edit the greeting");
      await shot("new-task");
      await press("Start the task");
      await page.until("location.hash !== '#new'");
      await shot("task-begun");
      await tab("Work");
      await page.until("[...document.querySelectorAll('.ph-row')].some((e) => e.checkVisibility() && e.innerText.includes('Please edit the greeting'))", 40_000);
      await shot("task-works");
      // It may change files, and asks before it does: nothing is changed unasked.
      await page.until("__shown().querySelector('.ph-row-ask')", 60_000);
      must(readFileSync(join(work, "src/main.rs"), "utf8").includes('"hello"'), "the file is changed already");
      const sheet = await answer(true);
      say(`     the sheet: ${short({ title: sheet.title, rows: sheet.rows })}`);
      await page.until("[...__shown().querySelectorAll('.ph-row')].some((e) => e.innerText.includes('Please edit the greeting') && e.dataset.state === 'done')", 60_000);
      await shot("task-done");
      await row("Please edit the greeting", undefined, "task");
      // All it was asked and did, though its session is not followed: not the row's line alone.
      await page.until("__shown().querySelector('.ph-thread .user')?.innerText.includes('Please edit the greeting') && __shown().querySelector('.ph-work')");
      await has("Done.");
      must(readFileSync(join(work, "src/main.rs"), "utf8").includes('"hello, world"'), "the file is not changed");
      await shot("task-report");
    });
  }),
};

const asked = Object.keys(parts).filter((name) => !only || only.includes(name));
await Promise.all(asked.map((name) => parts[name]()));
console.log(failed ? `not well: ${failed} failed; pictures in ${out}` : `all well; pictures in ${out}`);
process.exitCode = failed ? 1 : 0;
