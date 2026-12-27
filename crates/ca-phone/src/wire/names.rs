//! Every message there is, with its fields: between phone and computer, page and engine, shell and engine, the
//! person's own programs on the computer and the phone process, and a program that lends a session and that process.
//! `docs/phone-protocol.md` is written from these lists (`tests/protocol.rs`), so what is changed here is changed
//! there, and each message has its examples in `crates/ca-cli/tests/fixtures/phone/NAME.jsonl`.

use super::code;
use super::keys::{SIGNATURE, SPKI};
use super::limits::{BODY, CHANGE, ROWS, TEXT};

/// The longest id, name of a session, key of a message.
pub const ID: usize = 128;
/// A title, a name, a folder, one line of words.
const LINE: usize = 512;
const PATH: usize = 4096;
/// A sentence or a few.
const WORDS: usize = 4 * 1024;
/// A text of the agent's work that is cut for every face already (a call's result, a thread's message).
const RESULT: usize = 16 * 1024;
const MESSAGE: usize = 256 * 1024;

/// From whom to whom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    PhoneToComputer,
    ComputerToPhone,
    PageToEngine,
    EngineToPage,
    ShellToEngine,
    EngineToShell,
    /// `code-arena phone` and the window's dialog to the phone process, on 127.0.0.1 with its key.
    LocalToComputer,
    ComputerToLocal,
    /// A program with a session open (a window, the page's server) to the phone process, on 127.0.0.1 with its key.
    LenderToComputer,
    ComputerToLender,
}

impl Way {
    pub const ALL: [Way; 10] = [
        Way::PhoneToComputer,
        Way::ComputerToPhone,
        Way::PageToEngine,
        Way::EngineToPage,
        Way::ShellToEngine,
        Way::EngineToShell,
        Way::LocalToComputer,
        Way::ComputerToLocal,
        Way::LenderToComputer,
        Way::ComputerToLender,
    ];

    /// Its name in the example files.
    pub fn name(self) -> &'static str {
        match self {
            Way::PhoneToComputer => "phone>computer",
            Way::ComputerToPhone => "computer>phone",
            Way::PageToEngine => "page>engine",
            Way::EngineToPage => "engine>page",
            Way::ShellToEngine => "shell>engine",
            Way::EngineToShell => "engine>shell",
            Way::LocalToComputer => "local>computer",
            Way::ComputerToLocal => "computer>local",
            Way::LenderToComputer => "lender>computer",
            Way::ComputerToLender => "computer>lender",
        }
    }

    pub fn of(name: &str) -> Option<Way> {
        Way::ALL.into_iter().find(|w| w.name() == name)
    }
}

/// What a phone may do: each holds what the one before it holds. Given on the computer, message by message here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Right {
    /// Before the phone is known.
    Nobody,
    Look,
    Answer,
    Work,
}

impl Right {
    pub fn name(self) -> &'static str {
        match self {
            Right::Nobody => "",
            Right::Look => "look",
            Right::Answer => "answer",
            Right::Work => "work",
        }
    }

    /// The right a list of their names gives: the highest in it, as each holds those before it.
    pub fn of<'a>(names: impl IntoIterator<Item = &'a str>) -> Right {
        let of = |n: &str| [Right::Look, Right::Answer, Right::Work].into_iter().find(|r| r.name() == n);
        names.into_iter().filter_map(of).max().unwrap_or(Right::Nobody)
    }
}

/// The names of the rights, as a phone's list of them holds them.
pub const RIGHTS: &[&str] = &["look", "answer", "work"];

/// What a message is about, and so what stands at its head.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// No session: the phone process answers it.
    Line,
    /// A session, and the phone process answers it itself.
    Session,
    /// A session, and it goes on to (or comes from) that session's driver. Sent to a session that is not followed, it is
    /// refused.
    Driver,
}

/// What a field holds. Sizes are bytes of UTF-8.
#[derive(Debug, Clone, Copy)]
pub enum Kind {
    Text(usize),
    /// One of these words.
    Word(&'static [&'static str]),
    /// A whole number, 0 to 2^53. Times are milliseconds since 1970.
    Number,
    /// Any number.
    Amount,
    Yes,
    /// A whole number, or a text of at most [`ID`].
    Id,
    /// Bytes in base64 (the usual kind, with `=`), at least and at most so many before it.
    Bytes(usize, usize),
    List(&'static Kind, usize),
    Object(&'static [Field]),
    /// Any JSON of at most so many bytes.
    Json(usize),
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    /// It is always there. Null counts as not there.
    pub must: bool,
    /// What it is, where its name does not say it.
    pub note: &'static str,
}

#[derive(Debug)]
pub struct Message {
    pub name: &'static str,
    pub about: About,
    /// The least right a phone needs to say it, or to be told it.
    pub right: Right,
    pub what: &'static str,
    pub fields: &'static [Field],
}

const fn must(name: &'static str, kind: Kind) -> Field {
    Field { name, kind, must: true, note: "" }
}
const fn may(name: &'static str, kind: Kind) -> Field {
    Field { name, kind, must: false, note: "" }
}
const fn note(f: Field, note: &'static str) -> Field {
    Field { note, ..f }
}

const fn line(name: &'static str, right: Right, what: &'static str, fields: &'static [Field]) -> Message {
    Message { name, about: About::Line, right, what, fields }
}
const fn session(name: &'static str, right: Right, what: &'static str, fields: &'static [Field]) -> Message {
    Message { name, about: About::Session, right, what, fields }
}
const fn driver(name: &'static str, right: Right, what: &'static str, fields: &'static [Field]) -> Message {
    Message { name, about: About::Driver, right, what, fields }
}

use Kind::{Amount, Bytes, Id, Json, List, Number, Object, Text, Word, Yes};
use Right::{Answer, Look, Nobody, Work};

const N: Field = note(may("n", Number), "the sender's own number for it: the answer holds the same");
const SESSION: Field = must("session", Text(ID));
const ROW: Field = note(must("row", Text(ID)), "a row of the one list");
const IDS: Kind = List(&Text(ID), 1000);
const RIGHT_WORDS: Kind = List(&Word(RIGHTS), 3);
const EVERY_ADDRESS: Kind = List(&Text(64), code::ADDRESSES);

/// The kinds of work a row can be.
const ROW_KINDS: Kind = Word(&["chat", "task", "sub-agent", "loop", "schedule", "arena"]);
/// Where a row stands: `waiting` for the person, `working`, ended with something wrong (`failed`, `interrupted`),
/// `stopped`, `done` (work that ended), `idle` (a chat at rest).
const ROW_STATES: Kind = Word(&["waiting", "working", "failed", "interrupted", "stopped", "done", "idle"]);
/// Where a session is open.
const OPEN_IN: Kind = Word(&["window", "page", "editor", "terminal", "run", "phone", "elsewhere"]);

/// A row of the computer's list.
const LIST_ROW: &[Field] = &[
    note(must("id", Text(ID)), "a session's own id, or a job's (`task:…`, `schedule:…`)"),
    must("kind", ROW_KINDS),
    must("state", ROW_STATES),
    note(may("session", Text(ID)), "the session it is, or runs in; none: nothing to open"),
    must("title", Text(LINE)),
    may("folder", Text(PATH)),
    note(may("now", Text(LINE)), "what it does now, in a few words"),
    note(may("since", Number), "when its state began"),
    must("updated", Number),
    note(may("first", Text(LINE)), "the answer's first line, of one that ended"),
    note(
        may("files", Object(&[must("count", Number), must("added", Number), must("removed", Number)])),
        "what it changed",
    ),
    may("cost", Amount),
    may("cost_approx", Yes),
    note(may("chat", Text(ID)), "the Arena chat it is kept in step with: the two are one row"),
    note(may("upto", Text(ID)), "Arena's id of the last message of that chat the session has"),
    note(may("open", OPEN_IN), "where it is open now; none: nowhere"),
    note(must("follow", Yes), "it can be followed"),
    note(must("write", Yes), "words can be sent to it"),
    note(may("why", Text(LINE)), "why it cannot be followed or written in"),
    note(may("ask", Text(ID)), "the id of the question it waits with (`phone_question`)"),
];

/// A row of the one list, as the page has it.
const PAGE_ROW: &[Field] = &[
    note(
        ROW,
        "`s:SESSION` for a session of the computer, `c:CHAT` for a chat that is in Arena alone, `j:ID` for other work",
    ),
    note(may("was", Text(ID)), "its name until now: an Arena chat the computer has a session of since"),
    must("kind", ROW_KINDS),
    must("state", ROW_STATES),
    must("title", Text(LINE)),
    note(may("folder", Text(PATH)), "none: \"Arena\""),
    may("now", Text(LINE)),
    may("since", Number),
    must("updated", Number),
    may("first", Text(LINE)),
    may("files", Object(&[must("count", Number), must("added", Number), must("removed", Number)])),
    may("cost", Amount),
    may("cost_approx", Yes),
    may("open", OPEN_IN),
    note(must("way", WAYS), "how it is reached now: the computer, Arena, or the copy kept on this phone"),
    must("follow", Yes),
    must("write", Yes),
    may("why", Text(LINE)),
    may("ask", Text(ID)),
    note(may("seen", Yes), "it failed, and was looked at or is older than 7 days: not under Needs you"),
];

const WAYS: Kind = Word(&["computer", "arena", "kept"]);

/// A call that has not ended.
const CALL_BEGINS: &[Field] =
    &[may("id", Text(ID)), must("name", Text(LINE)), may("subject", Text(WORDS)), may("arguments", Json(128 * 1024))];
const CALL: &[Field] = &[
    may("id", Text(ID)),
    must("name", Text(LINE)),
    may("subject", Text(WORDS)),
    may("arguments", Json(128 * 1024)),
    may("ok", Yes),
    note(may("text", Text(RESULT)), "its result's start"),
    note(may("cut", Yes), "the result is longer"),
    may("ms", Number),
    may("status", Text(ID)),
    may("by", BY),
    may("diff", FILE_CHANGE),
    may("diffs", List(&FILE_CHANGE, 200)),
];
/// Who let a call run or refused it: a fixed word, and the words a person reads.
const BY: Kind = Object(&[must("word", Text(ID)), must("words", Text(LINE))]);
/// A file a call changed: its lines are not told here (`phone_change` gives them).
const FILE_CHANGE: Kind = Object(&[
    must("path", Text(PATH)),
    must("added", Number),
    must("removed", Number),
    may("created", Yes),
    note(may("from", Text(PATH)), "its name before"),
]);
const USAGE: Kind = Json(4 * 1024);

/// A message of a thread, as the faces read it (`state.messages`, `older`), without the thinking.
const THREAD: &[Field] = &[
    must("role", Word(&["user", "assistant", "tool", "mark"])),
    may("text", Text(MESSAGE)),
    note(may("typed", Text(MESSAGE)), "the words as typed, where the model read others"),
    may("turn", Number),
    note(may("q", Number), "the question's number"),
    note(may("note", Yes), "Code Arena's own words, not the person's"),
    may("within", Number),
    may("tool_calls", List(&Object(CALL), 1000)),
    may("usage", USAGE),
    note(may("ended", Text(ID)), "how its turn ended, on the turn's last message"),
    may("error", Text(WORDS)),
    note(may("arena", Text(ID)), "Arena's id of it"),
];
const PAGE_OF_THREAD: Kind = List(&Object(THREAD), 5000);
const CONTEXT: Kind = Object(&[
    must("used", Number),
    must("size", Number),
    may("compact_at", Number),
    note(may("model", Text(LINE)), "whose window it is: the model that answers, whichever is chosen meanwhile"),
]);
/// Where the chat compacts.
const COMPACT: Kind = Object(&[
    note(must("at", Number), "a share of the window, 0: only when a request would not fit"),
    note(may("tokens", Number), "that in tokens: a large window is let grow to so many only"),
]);
/// One message of a session's queue.
const QUEUED: &[Field] = &[
    must("id", Number),
    must("text", Text(TEXT)),
    note(may("later", Yes), "it waits for the turn's end; else the turn reads it at its next step"),
    note(may("after", Yes), "it is in the queue: it runs once the work is over"),
    note(may("again", Yes), "its turn had begun when the program ended"),
    note(may("files_gone", Yes), "files it was sent with are not there any more"),
    note(
        may("phone", Text(code::NAME)),
        "the name of the paired phone whose words these are; none: the computer's own",
    ),
];
/// `yolo`: words of a phone's stand first and the session is in that mode, where nothing of a phone's begins.
const HELD: Kind = Word(&["person", "stopped", "failed", "left", "refused", "yolo"]);
const WAITS_FOR: Kind = Word(&["goal", "plan", "models"]);
const QUEUE_HELD: Field = note(may("held", HELD), "nothing of it begins by itself, and why");
const QUEUE_WAITS: Field = may("waits", WAITS_FOR);
const QUEUE_SAYS: Field = note(may("says", Text(LINE)), "how it stands, in words");
/// How a session's queue stands.
const QUEUE: &[Field] = &[QUEUE_HELD, QUEUE_WAITS, QUEUE_SAYS];
const GOAL: Kind = Object(&[
    must("text", Text(16 * 1024)),
    must("status", Text(ID)),
    must("turns", Number),
    may("check", Object(&[must("kind", Text(ID)), must("text", Text(WORDS)), may("by", Text(LINE))])),
    may("said", Text(WORDS)),
    may("outcome", Text(WORDS)),
    may("cost", Amount),
    may("ms", Number),
]);
const PLAN: Kind = Object(&[
    must("title", Text(LINE)),
    must("steps", List(&Object(&[must("number", Number), must("title", Text(LINE)), must("status", Text(ID))]), 200)),
]);
const JOB: Kind = Object(&[
    must("id", Text(ID)),
    must("kind", Word(&["shell", "task", "debug", "sub-agent", "schedule", "arena", "loop"])),
    must("title", Text(LINE)),
    must("state", Word(&["running", "waiting", "completed", "failed", "interrupted", "stopped"])),
    may("scope", Object(&[may("mode", Text(ID)), may("folder", Text(PATH)), may("edits", Yes)])),
    may("started_ms", Number),
    may("ended_ms", Number),
    may("result", Text(WORDS)),
    note(may("ask", Text(ID)), "the id of the question it waits with"),
    may("elsewhere", Yes),
]);
const AGENT: &[Field] = &[
    must("id", Text(ID)),
    must("title", Text(LINE)),
    must("status", Word(&["working", "done", "failed", "stopped"])),
    may("assistant", Text(LINE)),
    may("now", Text(LINE)),
    may("began", Number),
    may("ms", Number),
    may("tokens", Number),
    may("calls", Number),
    may("model", Text(LINE)),
    may("edits", Yes),
    note(may("yours", Yes), "the person started it"),
    may("mode", Text(ID)),
];
const LOOP: Kind = Object(&[
    must("id", Number),
    may("every_words", Text(LINE)),
    must("prompt", Text(WORDS)),
    may("edits", Yes),
    may("runs", Number),
    may("skipped", Number),
    may("last", Text(ID)),
]);
const QUESTIONS: Kind = List(
    &Object(&[
        may("header", Text(LINE)),
        must("question", Text(WORDS)),
        must("options", List(&Object(&[must("label", Text(LINE)), may("description", Text(WORDS))]), 20)),
        may("multi", Yes),
    ]),
    20,
);
const PICKED: Kind = List(&Object(&[must("picked", List(&Text(LINE), 20)), may("text", Text(16 * 1024))]), 20);
const FLOW: Kind = Object(&[
    note(must("id", Text(ID)), "`schedule:NAME` or `arena:ID`"),
    must("kind", Word(&["schedule", "arena"])),
    must("name", Text(LINE)),
    may("folder", Text(PATH)),
    note(may("when", Text(LINE)), "how often, in words"),
    may("next", Number),
    note(must("on", Yes), "it runs by itself"),
    must("running", Yes),
    may(
        "runs",
        List(
            &Object(&[
                must("run", Text(ID)),
                must("state", Text(ID)),
                may("started", Number),
                may("ended", Number),
                note(may("session", Text(ID)), "to read what it said"),
                may("ask", Text(ID)),
            ]),
            20,
        ),
    ),
]);
const SAID: Field = may("said", Text(WORDS));
const ERROR: Field = note(may("error", Text(WORDS)), "why it could not be done, or read");
const KEY: Field = note(must("key", Text(ID)), "the phone's own name for these words: sent twice, they are taken once");
const TOLD_KEY: Field = may("key", Text(ID));

/// What a phone says to the computer.
pub const PHONE_TO_COMPUTER: &[Message] = &[
    line(
        "phone_hello",
        Nobody,
        "The first line. The numbers of this protocol the app knows, lowest and highest, and the app's version.",
        &[must("low", Number), must("high", Number), must("app", Text(32))],
    ),
    line(
        "phone_proof",
        Nobody,
        "A paired phone says who it is: `who(…)` signed with its key \"who\" (Signed bytes).",
        &[must("id", Text(32)), must("sign", Bytes(8, SIGNATURE))],
    ),
    line(
        "phone_pair",
        Nobody,
        "A phone that read a code: the code's secret, the phone's name, both its public keys, and `pair(…)` signed with \"who\".",
        &[
            must("secret", Bytes(16, 16)),
            must("name", Text(code::NAME)),
            note(must("who", Bytes(SPKI, SPKI)), "SPKI, DER"),
            note(must("yes", Bytes(SPKI, SPKI)), "SPKI, DER"),
            must("proof", Bytes(8, SIGNATURE)),
        ],
    ),
    line("alive", Look, "Said when nothing else was for 5 s. 15 s with nothing at all is a lost line.", &[]),
    line(
        "phone_list",
        Look,
        "The list: what works, waits or went wrong, then the sessions, newest first. With `after` the next page.",
        &[note(may("after", Text(ID)), "as the last answer gave it")],
    ),
    session(
        "phone_thread",
        Look,
        "A page of a session's thread: its last 10 turns, or the 10 before turn `before`.",
        &[may("before", Number)],
    ),
    line(
        "phone_find",
        Look,
        "The words looked for in titles, folders and the text of all sessions.",
        &[must("words", Text(LINE)), may("after", Text(ID))],
    ),
    line("phone_folders", Work, "The folders the person trusts, for a new chat or task.", &[]),
    line("phone_flows", Look, "The schedules and Arena agents, each with its last runs.", &[]),
    line("phone_flow_run", Work, "One of them run now.", &[must("id", Text(ID)), may("text", Text(TEXT))]),
    line("phone_flow_stop", Answer, "A schedule's run stopped.", &[must("id", Text(ID)), may("run", Text(ID))]),
    line(
        "phone_log",
        Look,
        "A schedule run's output, from byte `after` on.",
        &[must("id", Text(ID)), must("run", Text(ID)), may("after", Number)],
    ),
    session(
        "phone_follow",
        Look,
        "The session's own messages from now on, its `state` first. One session at a time: another ends the one before. It has an `n` always, so that the answer to one that was overtaken is told from the answer that counts.",
        &[],
    ),
    line(
        "phone_leave",
        Look,
        "No session is followed any more. Answered by `phone_leave` with the session's name, or by `phone_refused`, `not_followed`, when none was.",
        &[],
    ),
    line(
        "phone_new",
        Work,
        "A new chat or background task in a folder of `phone_folders`, in mode `ask`, begun with these words.",
        &[
            must("folder", Text(PATH)),
            must("kind", Word(&["chat", "task"])),
            must("text", Text(TEXT)),
            note(may("edits", Yes), "a task that may change files; else it only reads"),
            KEY,
        ],
    ),
    session(
        "phone_question",
        Look,
        "The question a row waits with, whole, though its session is not followed. Answered by `phone_ask`.",
        &[must("id", Text(ID))],
    ),
    line("phone_arena", Look, "How the Arena this computer uses is reached. Never its key.", &[]),
    driver(
        "phone_answer",
        Answer,
        "Yes (once, to that one call) or no. A yes needs `sign`: `yes(…)` signed with the key \"yes\" (Signed bytes). It has an `n` always: what settles it, and what refuses it, holds the same.",
        &[must("id", Text(ID)), must("answer", Word(&["yes", "no"])), may("sign", Bytes(8, SIGNATURE))],
    ),
    driver(
        "phone_send",
        Work,
        "Words for the session. While it works, `now` is read at its next step and `after` runs as a turn of its own once the work is over; at rest both begin a turn. Words that begin with `/` or `!` are refused, and so is a session in `yolo`.",
        &[must("text", Text(TEXT)), KEY, must("when", Word(&["now", "after"]))],
    ),
    driver(
        "phone_stop",
        Answer,
        "The running turn stopped, and no other: `turn` is its `turn_start.at`.",
        &[must("turn", Number)],
    ),
    driver(
        "question_answer",
        Answer,
        "The agent's own question answered: each `picked` holds labels of its options; or skipped.",
        &[must("id", Number), may("answers", PICKED), may("skipped", Yes)],
    ),
    driver("phone_changes", Look, "The files the session changed, by name with their counts.", &[]),
    driver(
        "phone_change",
        Look,
        "One of them, its lines.",
        &[must("path", Text(PATH)), note(may("from", Number), "the `next` of the answer before")],
    ),
    driver("jobs", Look, "The session's work beside its turns.", &[]),
    driver("job_stop", Answer, "One of it stopped.", &[must("id", Text(ID))]),
    driver("agent_tasks", Look, "The session's sub-agents and background tasks.", &[]),
    driver("agent_task", Look, "One of them, with what it did.", &[must("id", Text(ID))]),
    driver("agent_task_stop", Answer, "One of them stopped.", &[must("id", Text(ID))]),
    driver(
        "agent_task_new",
        Work,
        "A background task of the person's, beside the chat.",
        &[must("prompt", Text(TEXT)), may("title", Text(LINE)), may("edits", Yes), KEY],
    ),
    driver("goal_pause", Work, "The goal paused: its turns end with this one.", &[]),
    driver("goal_cancel", Work, "The goal given up.", &[]),
    driver("loops", Look, "The session's loops.", &[]),
    driver("loop_stop", Work, "One of them stopped.", &[must("id", Number)]),
    driver(
        "queue_edit",
        Work,
        "Other words in the place of a waiting message's; checked as `phone_send` is.",
        &[must("id", Number), must("text", Text(TEXT))],
    ),
    driver("queue_cancel", Work, "A waiting message taken back.", &[must("id", Number)]),
    driver(
        "queue_clear",
        Work,
        "Everything that waits taken back; with `only`, the queue alone.",
        &[may("only", Word(&["after"]))],
    ),
    driver(
        "queue_move",
        Work,
        "A message of the queue put before another; without `before`, last.",
        &[must("id", Number), may("before", Number)],
    ),
    driver(
        "queue_now",
        Work,
        "A message of the queue read by the running turn at its next step; at rest, its turn begins.",
        &[must("id", Number)],
    ),
    driver("queue_hold", Work, "Nothing of the queue begins by itself.", &[]),
    driver("queue_continue", Work, "The queue goes on.", &[]),
    driver(
        "in_front",
        Look,
        "Whether the person looks at this session now: one who does is not told by a notice too.",
        &[must("front", Yes)],
    ),
    driver("state", Look, "The session's `state` once more, after `behind`.", &[]),
];

const REFUSED_WHY: Kind = Word(&[
    "program_old",
    "app_old",
    "not_paired",
    "bad_proof",
    "code_old",
    "two_phones",
    "denied",
    "full",
    "off",
    "rights",
    "unknown",
    "wrong",
    "not_followed",
    "gone",
    "changed",
    "too_long",
    "read_only",
    "words",
    "not_there_yet",
    "failed",
]);

/// What the computer says to a phone.
pub const COMPUTER_TO_PHONE: &[Message] = &[
    line(
        "phone_challenge",
        Nobody,
        "The answer to `phone_hello`: the protocol's number from here on, and 32 random bytes made for this line. They are in every text signed on it.",
        &[must("phone", Number), must("nonce", Bytes(32, 32))],
    ),
    line(
        "phone_waits",
        Nobody,
        "The person is asked on the computer: about a new phone (both sides show the six digits), or about one not seen for 30 days.",
        &[
            must("why", Word(&["pair", "long_away"])),
            note(must("ends", Number), "how many milliseconds the computer waits"),
        ],
    ),
    line(
        "phone_welcome",
        Look,
        "The phone is in.",
        &[
            note(must("id", Text(32)), "the phone's id, as the computer keeps it"),
            note(must("name", Text(code::NAME)), "the computer's"),
            note(must("version", Text(32)), "Code Arena's there"),
            note(must("can", List(&Word(CAN), 32)), "what this computer serves (Abilities)"),
            must("rights", RIGHT_WORDS),
            note(must("addresses", EVERY_ADDRESS), "its present ones, tried first the next time"),
            must("port", Number),
            note(must("now", Number), "its clock"),
        ],
    ),
    line(
        "phone_refused",
        Nobody,
        "Not done, and why. Before the welcome the line ends after it. About a `phone_answer` it always holds that one's `session` and `n`.",
        &[
            note(may("of", Text(ID)), "the message it is about"),
            note(may("session", Text(ID)), "as that message had it"),
            note(may("id", Id), "as that message had it"),
            TOLD_KEY,
            must("why", REFUSED_WHY),
            note(may("text", Text(WORDS)), "the computer's words, for a `why` the app does not know"),
        ],
    ),
    line(
        "phone_bye",
        Look,
        "The computer ends the line. `removed`: the phone is not paired any more. `off`: phones were switched off there. `newer`: a newer program takes over, dial again. `full`: the line was too slow for what must reach it.",
        &[must("why", Word(&["removed", "off", "newer", "full"]))],
    ),
    line("phone_rights", Look, "The person changed what this phone may do.", &[must("rights", RIGHT_WORDS)]),
    line("alive", Look, "As the phone's.", &[]),
    line(
        "phone_list",
        Look,
        "Rows of the list. `part`: `first` (the list anew), `next` (the page asked for with `after`), `change` (rows that changed, said by itself while the phone is connected).",
        &[
            must("part", Word(&["first", "next", "change"])),
            must("rows", List(&Object(LIST_ROW), ROWS)),
            note(may("gone", IDS), "rows that are no more, with `change`"),
            note(may("after", Text(ID)), "there is more: asked for with it"),
            note(must("at", Number), "the computer's clock"),
        ],
    ),
    session(
        "phone_thread",
        Look,
        "The page asked for.",
        &[
            may("title", Text(LINE)),
            may("folder", Text(PATH)),
            may("mode", Text(ID)),
            note(must("messages", PAGE_OF_THREAD), "at most 10 turns, no thinking"),
            note(must("earlier", Number), "how many turns come before them"),
            note(may("first_turn", Number), "the `before` of the next page"),
            may("chat", Text(ID)),
            may("upto", Text(ID)),
            ERROR,
        ],
    ),
    line(
        "phone_find",
        Look,
        "The hits, best first.",
        &[
            must("words", Text(LINE)),
            must(
                "hits",
                List(
                    &Object(&[
                        SESSION,
                        must("title", Text(LINE)),
                        may("folder", Text(PATH)),
                        note(may("turn", Number), "`phone_thread` with `before` one more opens there"),
                        must("text", Text(LINE)),
                        may("at", Number),
                    ]),
                    ROWS,
                ),
            ),
            may("after", Text(ID)),
            ERROR,
        ],
    ),
    line(
        "phone_folders",
        Work,
        "The folders, the last used first.",
        &[must(
            "folders",
            List(
                &Object(&[
                    must("path", Text(PATH)),
                    must("name", Text(LINE)),
                    may("model", Text(LINE)),
                    may("used", Number),
                ]),
                200,
            ),
        )],
    ),
    line("phone_flows", Look, "The schedules and Arena agents.", &[must("flows", List(&FLOW, 500)), ERROR]),
    line("phone_flow_run", Work, "It runs, or why not.", &[must("id", Text(ID)), may("run", Text(ID)), ERROR]),
    line("phone_flow_stop", Answer, "It was stopped, or why not.", &[must("id", Text(ID)), SAID, ERROR]),
    line(
        "phone_log",
        Look,
        "The output from `after` on, its last 64 KB at most.",
        &[
            must("id", Text(ID)),
            must("run", Text(ID)),
            may("text", Text(64 * 1024)),
            note(may("at", Number), "the next `after`"),
            note(may("cut", Yes), "what came before the text was left out"),
            may("ended", Yes),
            ERROR,
        ],
    ),
    session(
        "phone_follow",
        Look,
        "The session is followed: its `state` comes next, then what happens in it. With `error` it is not: it could not be opened, or another `phone_follow` or a `phone_leave` came before this answer.",
        &[must("write", Yes), note(may("why", Text(LINE)), "why it cannot be written in"), ERROR],
    ),
    session(
        "phone_leave",
        Look,
        "The session is not followed any more: the answer to the phone's own, with its `n`; or without one, and `why`: it was closed, or is open where it cannot be followed.",
        &[may("why", Text(LINE))],
    ),
    line(
        "phone_new",
        Work,
        "The new chat's or task's session, or why there is none.",
        &[KEY, may("session", Text(ID)), ERROR],
    ),
    line(
        "phone_arena",
        Look,
        "The Arena this computer uses; empty: it uses none.",
        &[
            note(may("url", Text(LINE)), "`https://DOMAIN`"),
            note(may("gateway", Text(LINE)), "`https://gateway.DOMAIN`"),
            note(may("address", Text(64)), "the network address the names are at, when they are this computer's own"),
            note(may("ca", Text(64 * 1024)), "the one CA it trusts beside the system's, PEM"),
            may("name", Text(LINE)),
            ERROR,
        ],
    ),
    driver(
        "phone_ask",
        Look,
        "A call waits for a yes. `body` is one string of JSON, whole (The question). `cut`: it was longer than 256 KB and is not whole: it can be denied here and allowed on the computer alone. So can one whose string says `computer_only`, which goes with `cut` for an app that does not know that word.",
        &[
            note(must("id", Text(ID)), "`turn:7`, `job:ID:3`, `run:NAME:ID:1`"),
            must("body", Text(BODY)),
            may("cut", Yes),
        ],
    ),
    driver(
        "answered",
        Look,
        "A question is settled, here or elsewhere. On the line whose `phone_answer` settled it, and on no other, it holds that answer's `n`: by it alone the app knows its own.",
        &[
            must("id", Text(ID)),
            note(must("answer", Text(ID)), "`yes`, `no`, `always`, `mode`"),
            note(
                may("by", Text(LINE)),
                "the name of the phone it was answered on: to be read, as two phones may have one name",
            ),
            may("why", Text(LINE)),
        ],
    ),
    driver(
        "state",
        Look,
        "The session as it is, with the last page of its thread.",
        &[
            may("title", Text(LINE)),
            may("folder", Text(PATH)),
            may("model", Text(LINE)),
            must("mode", Text(ID)),
            may("branch", Text(LINE)),
            must("running", Yes),
            note(may("turn_started_at", Number), "the running turn's `turn_start.at`"),
            may("now", Number),
            may("context", CONTEXT),
            may("compact", COMPACT),
            must("messages", PAGE_OF_THREAD),
            may("earlier", Number),
            may("first_turn", Number),
            note(may("queued", List(&Object(QUEUED), ROWS)), "with the right `work` alone"),
            note(may("queue", Object(QUEUE)), "with the right `work` alone"),
            note(may("while_working", Word(&["steer", "queue"])), "which way a plain Send goes while it works"),
        ],
    ),
    driver(
        "status",
        Look,
        "The same without the thread: what changed since.",
        &[
            may("model", Text(LINE)),
            may("mode", Text(ID)),
            may("branch", Text(LINE)),
            may("running", Yes),
            may("context", CONTEXT),
            may("compact", COMPACT),
            may("while_working", Word(&["steer", "queue"])),
        ],
    ),
    driver(
        "tasks",
        Look,
        "What it works through: its plan, its goal, the goals after it.",
        &[
            may("plan", PLAN),
            may("goal", GOAL),
            may("next", List(&GOAL, 50)),
            may("waiting", Number),
            note(may("interrupted", Yes), "its last turn was cut off"),
        ],
    ),
    driver(
        "user",
        Look,
        "The person's words (or a note of Code Arena's) begin a turn.",
        &[
            must("text", Text(TEXT)),
            may("q", Number),
            note(TOLD_KEY, "as `phone_send` had it: the words are taken"),
            note(may("late", Yes), "they were sent while the turn before ran"),
            note(may("queued", List(&Number, ROWS)), "the waiting messages it is made of"),
            may("note", Yes),
            may("carried", Yes),
            may("within", Number),
        ],
    ),
    driver(
        "turn_start",
        Look,
        "A turn began; `at` is its name for `phone_stop`.",
        &[must("at", Number), may("now", Number)],
    ),
    driver("text", Look, "The answer's next words.", &[must("delta", Text(TEXT))]),
    driver(
        "thought",
        Look,
        "How long it thought in this step. The thinking itself is not sent.",
        &[must("ms", Number), may("cut_short", Yes)],
    ),
    driver(
        "notice",
        Look,
        "A word of Code Arena's in the thread.",
        &[must("text", Text(RESULT)), note(may("took_in", Number), "the waiting message the turn has read")],
    ),
    driver("tool_waiting", Look, "A call waits for a yes.", CALL_BEGINS),
    driver("tool_start", Look, "A call runs.", CALL_BEGINS),
    driver(
        "tool_progress",
        Look,
        "How far a call is.",
        &[must("id", Text(ID)), may("progress", Amount), may("total", Amount), may("message", Text(LINE))],
    ),
    driver("tool_end", Look, "A call ended.", CALL),
    driver("step_end", Look, "A step of the turn is over.", &[may("context", CONTEXT)]),
    driver(
        "turn_end",
        Look,
        "The turn is over.",
        &[
            must("ok", Yes),
            may("stopped", Yes),
            may("error", Text(WORDS)),
            may("ms", Number),
            may("steps", Number),
            may("tool_calls", Number),
            may("model", Text(LINE)),
            may("usage", USAGE),
        ],
    ),
    driver("took", Look, "The words sent with this key reached the session.", &[must("key", Text(ID))]),
    driver(
        "queued",
        Work,
        "They wait.",
        &[
            note(may("id", Number), "their number, for `queue_…`"),
            must("text", Text(TEXT)),
            may("later", Yes),
            may("after", Yes),
            TOLD_KEY,
        ],
    ),
    driver(
        "took_in",
        Work,
        "The turn reads a waiting message at this step.",
        &[must("id", Number), may("q", Number), may("text", Text(TEXT))],
    ),
    driver(
        "queue",
        Work,
        "Everything that waits, in its order, and how the queue stands. The answer to each `queue_…`.",
        &[
            must("items", List(&Object(QUEUED), ROWS)),
            QUEUE_HELD,
            QUEUE_WAITS,
            QUEUE_SAYS,
            note(may("id", Number), "the message that was asked about"),
        ],
    ),
    driver("queue_error", Work, "A `queue_…` that was not done.", &[may("id", Number), may("reason", Text(WORDS))]),
    driver(
        "refused",
        Look,
        "The session did not take a message.",
        &[must("of", Text(ID)), TOLD_KEY, must("reason", Text(WORDS))],
    ),
    driver("deferred", Look, "It takes it when the turn ends.", &[must("of", Text(ID)), TOLD_KEY]),
    driver("behind", Look, "Messages were left out, as this line was too slow for them: ask for `state`.", &[]),
    driver(
        "question",
        Look,
        "The agent asks the person to choose.",
        &[must("id", Number), must("questions", QUESTIONS)],
    ),
    driver(
        "question_closed",
        Look,
        "That is settled: answered, skipped, or not asked any more.",
        &[must("id", Number), may("answers", PICKED), may("skipped", Yes), may("why", Text(LINE))],
    ),
    driver("jobs", Look, "The session's work beside its turns, the newest first.", &[must("items", List(&JOB, 200))]),
    driver("job_stop", Answer, "", &[must("id", Text(ID)), may("text", Text(WORDS)), ERROR]),
    driver("agent", Look, "A sub-agent began, goes on, or ended.", AGENT),
    driver(
        "agent_tasks",
        Look,
        "",
        &[must("items", List(&Object(AGENT), 200)), may("running", Number), may("most", Number)],
    ),
    driver(
        "agent_task",
        Look,
        "",
        &[
            must("id", Text(ID)),
            may("title", Text(LINE)),
            may("status", Text(ID)),
            may("prompt", Text(TEXT)),
            may("report", Text(TEXT)),
            may("work", List(&Text(WORDS), 1000)),
            may("mode", Text(ID)),
            ERROR,
        ],
    ),
    driver("agent_task_stop", Answer, "", &[must("id", Text(ID)), may("text", Text(WORDS)), ERROR]),
    driver("agent_task_new", Work, "", &[may("id", Text(ID)), may("text", Text(WORDS)), TOLD_KEY, ERROR]),
    driver("goal_pause", Work, "", &[SAID, ERROR]),
    driver("goal_cancel", Work, "", &[SAID, ERROR]),
    driver("loops", Look, "", &[must("items", List(&LOOP, 100))]),
    driver("loop_stop", Work, "", &[must("id", Number), SAID, ERROR]),
    driver("phone_changes", Look, "", &[must("files", List(&FILE_CHANGE, 2000)), ERROR]),
    driver(
        "phone_change",
        Look,
        "The file's lines, 256 KB at most.",
        &[
            must("path", Text(PATH)),
            may("added", Number),
            may("removed", Number),
            may("created", Yes),
            note(
                may("lines", List(&Json(CHANGE), 20_000)),
                "each `[op, old number, new number, text]`; `op` is ` `, `+`, `-`, or `…` for lines left out",
            ),
            note(may("next", Number), "there is more: asked for with it as `from`"),
            ERROR,
        ],
    ),
];

/// What a computer can serve, as `phone_welcome.can` lists it. A word is said only by a build that does it: the app
/// draws nothing for one that is not there.
pub const CAN: &[&str] = &["find", "follow", "send", "queue", "answer", "changes", "tasks", "new", "flows", "arena"];

/// What the page may say to the engine beside [`PAGE_PASSES`]. The page has no word for a yes, for pairing, for a
/// password or for forgetting; `page_open` only opens the shell's own screen, where the person does it.
pub const PAGE_TO_ENGINE: &[Message] = &[
    line(
        "page_ready",
        Nobody,
        "The page can be told things: it gets `app_state` and the list. Said again after a reload.",
        &[],
    ),
    line(
        "page_open",
        Nobody,
        "A screen or sheet of the shell's own opened. `ask`: the question `id` of `row`.",
        &[
            must("what", Word(&["ask", "pair", "arena", "settings", "about"])),
            may("row", Text(ID)),
            may("id", Text(ID)),
        ],
    ),
    line(
        "page_draft",
        Nobody,
        "What stands in a row's box, kept for the next time. Empty: none.",
        &[ROW, must("text", Text(TEXT))],
    ),
    line("page_seen", Nobody, "A row that failed was looked at: it is not under Needs you any more.", &[ROW]),
    line("page_watch", Nobody, "\"Keep watching\" a row, or no more.", &[ROW, must("on", Yes)]),
    line("page_computer", Nobody, "Another of the paired computers shown.", &[must("id", Text(64))]),
    line("phone_list", Look, "The one list. With `after` the next page.", &[may("after", Text(ID))]),
    line(
        "phone_thread",
        Look,
        "A page of a row's thread, from wherever it can be read.",
        &[ROW, may("before", Text(ID))],
    ),
    line(
        "phone_find",
        Look,
        "Looked for on the computer; with the computer away, in the kept copy.",
        &[must("words", Text(LINE)), may("after", Text(ID))],
    ),
    line("arena_models", Look, "The models Arena offers this phone.", &[]),
    line(
        "arena_new",
        Work,
        "A new chat through Arena, begun with these words.",
        &[must("text", Text(TEXT)), may("model", Text(LINE)), KEY],
    ),
    line("arena_model", Work, "The model an Arena chat goes on with.", &[ROW, must("model", Text(LINE))]),
    line(
        "arena_again",
        Work,
        "A question that was not sent is sent, or an answer that was cut off is asked for once more.",
        &[ROW],
    ),
    line("arena_keep", Work, "The part of an answer that came is kept as the answer.", &[ROW]),
];

/// What the page says as the phone does to the computer: the same names and fields, with `row` where that line has
/// `session`. A row reached through Arena takes `phone_send`, `phone_stop`, `phone_follow`, `phone_leave` and the
/// `queue_…` too: the engine answers them itself.
pub const PAGE_PASSES: &[&str] = &[
    "phone_folders",
    "phone_flows",
    "phone_flow_run",
    "phone_flow_stop",
    "phone_log",
    "phone_follow",
    "phone_leave",
    "phone_new",
    "phone_send",
    "phone_stop",
    "question_answer",
    "phone_changes",
    "phone_change",
    "jobs",
    "job_stop",
    "agent_tasks",
    "agent_task",
    "agent_task_stop",
    "agent_task_new",
    "goal_pause",
    "goal_cancel",
    "loops",
    "loop_stop",
    "queue_edit",
    "queue_cancel",
    "queue_clear",
    "queue_move",
    "queue_now",
    "queue_hold",
    "queue_continue",
    "state",
];

const SIDE: &[Field] = &[
    note(must("known", Yes), "it was set up"),
    note(may("away", Yes), "it does not answer; none: not known yet"),
    note(may("since", Number), "since when, by this phone's clock"),
    may("name", Text(LINE)),
];
const ARENA_SIDE: &[Field] = &[
    note(must("known", Yes), "the phone is signed in to it"),
    note(may("unheard", Yes), "not known yet: since the engine began it neither answered nor was found away"),
    note(may("away", Yes), "it does not answer"),
    note(may("since", Number), "since when, by this phone's clock"),
    note(may("refused", Yes), "it answers, but does not take this phone's key any more"),
    may("name", Text(LINE)),
];

/// What the engine says to the page beside [`TO_PAGE_PASSES`].
pub const ENGINE_TO_PAGE: &[Message] = &[
    line(
        "app_state",
        Nobody,
        "How things stand. Said at `page_ready`, at each change, and by itself once the engine's parts have begun anew after `shell_again`.",
        &[
            note(
                may("top", Text(LINE)),
                "the line at the top, with the computer's trouble and Arena's; none: nothing is wrong",
            ),
            must("computer", Object(SIDE)),
            must("arena", Object(ARENA_SIDE)),
            note(
                may(
                    "computers",
                    List(&Object(&[must("id", Text(64)), must("name", Text(LINE)), may("shown", Yes)]), 20),
                ),
                "the paired ones",
            ),
            note(must("can", List(&Word(CAN), 32)), "what the computer shown serves"),
            must("rights", RIGHT_WORDS),
            may("while_working", Word(&["steer", "queue"])),
            note(may("newer", Text(32)), "a newer version of the app is out"),
            must("version", Text(32)),
        ],
    ),
    line(
        "app_note",
        Nobody,
        "A sentence for the person: something they asked for was not done, or is done.",
        &[
            must("text", Text(WORDS)),
            note(may("of", Text(ID)), "the message it is about"),
            may("row", Text(ID)),
            TOLD_KEY,
        ],
    ),
    line(
        "app_draft",
        Nobody,
        "What stood in a row's box when the page was here last.",
        &[ROW, must("text", Text(TEXT))],
    ),
    line("app_words", Nobody, "Words shared into the app from another one, for the box.", &[must("text", Text(TEXT))]),
    line(
        "app_go",
        Nobody,
        "Go to a screen: a notice or a link was pressed.",
        &[must("to", Word(&["work", "history", "new", "row"])), may("row", Text(ID))],
    ),
    line(
        "phone_list",
        Look,
        "Rows of the one list. The parts are as on the line to the computer.",
        &[
            must("part", Word(&["first", "next", "change"])),
            must("rows", List(&Object(PAGE_ROW), 2 * ROWS)),
            may("gone", IDS),
            may("after", Text(ID)),
            note(must("at", Number), "when what is shown was read, by this phone's clock"),
            note(may("old", Yes), "it is the kept copy: grey, with its time"),
        ],
    ),
    line(
        "phone_thread",
        Look,
        "A page of a row's thread, in one shape from wherever it came.",
        &[
            ROW,
            must("way", WAYS),
            may("title", Text(LINE)),
            may("folder", Text(PATH)),
            may("mode", Text(ID)),
            must("messages", PAGE_OF_THREAD),
            note(may("before", Text(ID)), "there is more: asked for with it"),
            note(must("at", Number), "when it was read"),
            ERROR,
        ],
    ),
    line(
        "phone_find",
        Look,
        "The hits.",
        &[
            must("words", Text(LINE)),
            must("way", WAYS),
            must(
                "hits",
                List(
                    &Object(&[
                        ROW,
                        must("title", Text(LINE)),
                        may("folder", Text(PATH)),
                        note(may("before", Text(ID)), "`phone_thread` with it opens at the hit"),
                        must("text", Text(LINE)),
                        may("at", Number),
                    ]),
                    ROWS,
                ),
            ),
            may("after", Text(ID)),
            ERROR,
        ],
    ),
    line(
        "phone_ask",
        Look,
        "A call of this row waits for a yes. Its words are the shell's sheet's: `page_open` opens it.",
        &[
            ROW,
            must("id", Text(ID)),
            must("tool", Text(LINE)),
            may("subject", Text(LINE)),
            may("title", Text(LINE)),
            note(may("cut", Yes), "it can only be denied here"),
            note(may("computer_only", Yes), "it waits at the computer: it can only be denied here"),
        ],
    ),
    line(
        "arena_models",
        Look,
        "The models, the ones for chat first.",
        &[must("models", List(&Object(&[must("id", Text(LINE)), may("name", Text(LINE))]), 1000)), ERROR],
    ),
    line("arena_new", Work, "The new chat's row, or why there is none.", &[KEY, may("row", Text(ID)), ERROR]),
    line(
        "arena_state",
        Look,
        "How an Arena chat stands: `idle`; `asked` (the question is on its way); `answering`; `cut` (a part of an answer is there); `not_sent`; `beside` (the answer is on this phone and not in Arena, as the chat moved on); `held` (the computer works in it).",
        &[
            ROW,
            must("state", Word(&["idle", "asked", "answering", "cut", "not_sent", "beside", "held"])),
            may("model", Text(LINE)),
            note(may("by", Text(LINE)), "who holds it"),
            note(may("text", Text(LINE)), "that, in words, for over the box"),
            note(must("write", Yes), "words can be sent now"),
            may("again", Yes),
            may("keep", Yes),
        ],
    ),
];

/// What the engine tells the page as the computer told it: the same names and fields, with `row` for `session`. An
/// Arena chat's answer is told with them too.
pub const TO_PAGE_PASSES: &[&str] = &[
    "phone_folders",
    "phone_flows",
    "phone_flow_run",
    "phone_flow_stop",
    "phone_log",
    "phone_follow",
    "phone_leave",
    "phone_new",
    "answered",
    "state",
    "status",
    "tasks",
    "user",
    "turn_start",
    "text",
    "thought",
    "notice",
    "tool_waiting",
    "tool_start",
    "tool_progress",
    "tool_end",
    "step_end",
    "turn_end",
    "took",
    "queued",
    "took_in",
    "queue",
    "queue_error",
    "refused",
    "deferred",
    "behind",
    "question",
    "question_closed",
    "jobs",
    "job_stop",
    "agent",
    "agent_tasks",
    "agent_task",
    "agent_task_stop",
    "agent_task_new",
    "goal_pause",
    "goal_cancel",
    "loops",
    "loop_stop",
    "phone_changes",
    "phone_change",
];

const ADDRESS_SAID: &str = "the IP address its two names are at. Empty: the person emptied it, and the names are looked up. None: as it was, or as the paired computer knows it";
const CERT_SAID: &str = "the certificate that counts beside the phone's own: its `sha256` as `show_cert` or this form had it, `none` when the person took it away, `theirs` for the paired computer's. None: as it was";

/// What the shell says to the engine.
pub const SHELL_TO_ENGINE: &[Message] = &[
    line(
        "shell_keys",
        Nobody,
        "The phone's two public keys, made by the shell in the keystore. Said after every `start`, before any other line of the shell's, again when one was made anew, and after each `show_fault` without `down` and each `shell_again`, followed by `shell_front`: the engine is given no key and has no other way to them.",
        &[
            note(must("who", Bytes(SPKI, SPKI)), "SPKI, DER"),
            note(
                may("yes", Bytes(SPKI, SPKI)),
                "SPKI, DER; none: no such key can be made, as the phone has no screen lock. It cannot be paired until it has",
            ),
        ],
    ),
    line(
        "shell_code",
        Nobody,
        "A code read by the camera, or pasted: of a new computer, or new addresses of a paired one.",
        &[must("text", Text(1024))],
    ),
    line(
        "shell_sheet",
        Nobody,
        "The person pressed on the open sheet `sheet`. `allow` on a question asks for the signature; on pairing's sheet it begins the pairing.",
        &[must("sheet", Number), must("press", Word(&["allow", "deny", "close"]))],
    ),
    line(
        "shell_pairing_end",
        Nobody,
        "\"Close\" on the six digits, or that screen left: the pairing under way ends, the line to that computer is closed, nothing of it is kept, and no `show_pairing` tells of it any more. One that was gone through with already stays.",
        &[],
    ),
    line(
        "shell_signin",
        Nobody,
        "Signing in to Arena. The password comes beside the line (`secret`), never in it.",
        &[
            must("url", Text(LINE)),
            note(may("address", Text(64)), ADDRESS_SAID),
            note(may("cert", Text(64)), CERT_SAID),
            must("user", Text(LINE)),
            note(may("budget", Amount), "dollars a month for the phone's key; 10 unless changed"),
        ],
    ),
    line("shell_signin_code", Nobody, "The second factor's code (`secret`).", &[]),
    line(
        "shell_signin_form",
        Nobody,
        "The form of the sign-in was opened from the shell's own settings: `show_signin` with `ready` says what is known for it, as it does after `page_open` with `arena`.",
        &[],
    ),
    line(
        "shell_signin_end",
        Nobody,
        "The sign-in under way is given up: its screen was left. Nothing of it is kept, a key Arena made for it meanwhile is revoked there, and no `show_signin` or `show_ca` tells of it any more. One that was gone through with already stays.",
        &[],
    ),
    line(
        "shell_key",
        Nobody,
        "A key made in Arena and pasted (`secret`).",
        &[
            must("url", Text(LINE)),
            note(may("address", Text(64)), ADDRESS_SAID),
            note(may("cert", Text(64)), CERT_SAID),
        ],
    ),
    line(
        "shell_ca",
        Nobody,
        "The person's answer about a certificate nobody here knows (`show_ca`).",
        &[must("sha256", Text(64)), must("trust", Yes)],
    ),
    line(
        "shell_place",
        Nobody,
        "Arena's address as it stands in the form, asked for its two names (`show_place`).",
        &[must("url", Text(LINE))],
    ),
    line(
        "shell_cert",
        Nobody,
        "A certificate the person chose or pasted, for Arena alone. Its bytes come beside the line (`secret`), as they may hold a private key by mistake: PEM or DER, at most 64 KB. `show_cert` answers.",
        &[note(may("url", Text(LINE)), "the address in the form, to say whether it is for that Arena")],
    ),
    line(
        "shell_cert_use",
        Nobody,
        "The person's answer about the certificate of the last `show_cert`. One that is not valid today is not taken.",
        &[must("sha256", Text(64)), must("use", Word(&["yes", "no"]))],
    ),
    line("shell_cert_none", Nobody, "What was read and chosen, and is not in use yet, is forgotten.", &[]),
    line(
        "shell_connection",
        Nobody,
        "In the settings, signed in: another way to the same Arena. Its two names are connected to and nothing is sent; when both are right it is kept, else it stays as it was. `show_connection` answers.",
        &[
            note(may("address", Text(64)), ADDRESS_SAID),
            must("cert", Text(64)),
            note(may("anyway", Yes), "kept without trying it"),
        ],
    ),
    line("shell_front", Nobody, "The app is in front, or behind.", &[must("front", Yes)]),
    line(
        "shell_locked",
        Nobody,
        "The app locked itself, or was opened again with the screen lock.",
        &[must("locked", Yes)],
    ),
    line("shell_network", Nobody, "The phone's network changed.", &[must("up", Yes)]),
    line(
        "shell_link",
        Nobody,
        "A link that opened the app, as it came. It only opens a screen.",
        &[must("url", Text(LINE))],
    ),
    line("shell_shared", Nobody, "Words shared into the app.", &[must("text", Text(TEXT))]),
    line(
        "shell_setting",
        Nobody,
        "A switch of the app's settings.",
        &[must("name", Word(&["newer", "keep"])), must("on", Yes)],
    ),
    line("shell_watch_ended", Nobody, "Android, or the person, ended the lasting notice.", &[]),
    line(
        "shell_forget",
        Nobody,
        "Taken off this phone: a computer (`id`), Arena (its key is revoked there first), or everything. `show_forgotten` says that it is done.",
        &[must("what", Word(&["computer", "arena", "everything"])), may("id", Text(64))],
    ),
    line("shell_again", Nobody, "\"Start again\" pressed, after `show_fault` with `down`.", &[]),
];

/// A certificate as the shell shows it.
const CERT: &[Field] = &[
    must("sha256", Text(64)),
    note(may("name", Text(LINE)), "the one it gives itself, which anybody can choose"),
    note(must("until", Number), "the last moment it is good"),
    note(must("kind", Word(&["ca", "own"])), "a CA, or a server's own that counts as exactly itself"),
    note(must("der", Bytes(1, 64 * 1024)), "the certificate, for Android's own reader"),
    note(
        may("from", Text(LINE)),
        "the computer that brought it, by its name; none: the person gave it, or said yes to it",
    ),
];
const FROM: &str =
    "the computer that brought what is there of address and certificate, by its name; none: the person gave some of it";
const OFFER: &str = "a computer whose certificate for this Arena is not used, by its name: `theirs` takes it";

/// What the engine says to the shell.
pub const ENGINE_TO_SHELL: &[Message] = &[
    line(
        "show_sheet",
        Nobody,
        "A sheet is drawn, in the place of one that is open: its words as they are, every sign of them. Under one number `title`, `rows` and `warning` never change: `allow`, `state` and `text` do. A question's sheet comes with `allow` false first.",
        &[
            note(must("sheet", Number), "never used for another sheet"),
            must("kind", Word(&["ask", "pair"])),
            must("title", Text(LINE)),
            note(
                must(
                    "rows",
                    List(
                        &Object(&[
                            may("label", Text(LINE)),
                            must("text", Text(BODY)),
                            note(may("code", Yes), "in signs of one width, as it is"),
                        ]),
                        200,
                    ),
                ),
                "from top to bottom",
            ),
            note(may("warning", Text(WORDS)), "what the window warns of too"),
            note(must("allow", Yes), "Allow is there; else only Deny and Close"),
            note(
                may("state", Word(&["open", "signing", "sent", "taken", "not_sent", "elsewhere"])),
                "how far the answer is; none: `open`",
            ),
            note(may("text", Text(WORDS)), "a line under the buttons"),
        ],
    ),
    line("show_sheet_end", Nobody, "That sheet is over: the shell closes it.", &[must("sheet", Number)]),
    line(
        "show_pairing",
        Nobody,
        "The six digits while the computer waits for its Allow; then how it ended.",
        &[
            must("state", Word(&["dialling", "waits", "paired", "failed"])),
            may("digits", Text(8)),
            may("computer", Text(LINE)),
            may("text", Text(WORDS)),
        ],
    ),
    line(
        "show_signin",
        Nobody,
        "Where signing in to Arena stands.",
        &[
            must("state", Word(&["ready", "working", "code", "done", "failed"])),
            note(may("url", Text(LINE)), "of the sign-in there was, or known from the computer, for the form"),
            may("address", Text(64)),
            note(may("gateway", Text(LINE)), "the name the answers come from"),
            may("cert", Object(CERT)),
            note(may("from", Text(LINE)), FROM),
            note(may("offer", Text(LINE)), OFFER),
            may("text", Text(WORDS)),
        ],
    ),
    line(
        "show_ca",
        Nobody,
        "An Arena shows a certificate of a CA nobody here knows, or one it signed itself. Nothing was sent to it.",
        &[
            must("sha256", Text(64)),
            may("name", Text(LINE)),
            must("text", Text(WORDS)),
            note(may("kind", Word(&["own"])), "the server's own certificate; none: its CA's"),
        ],
    ),
    line(
        "show_place",
        Nobody,
        "The two names of the address asked for, or why it is none.",
        &[
            note(must("url", Text(LINE)), "as it was asked"),
            may("name", Text(LINE)),
            note(may("gateway", Text(LINE)), "the name the answers come from"),
            note(may("cert", Text(WORDS)), "why the chosen certificate is not right for them"),
            may("text", Text(WORDS)),
            note(may("number", Text(64)), "an IP address was written there"),
        ],
    ),
    line(
        "show_cert",
        Nobody,
        "The certificate that was read, for the person to look at. It counts for nothing yet.",
        &[
            must("state", Word(&["look", "not_valid", "refused"])),
            may("sha256", Text(64)),
            may("name", Text(LINE)),
            may("until", Number),
            may("kind", Word(&["ca", "own"])),
            may("der", Bytes(1, 64 * 1024)),
            note(
                may("names", List(&Text(LINE), 2)),
                "which of Arena's two names it is for, and neither for a CA that looks like a server's own made without names; none: no address yet. With fewer than two, `text` warns",
            ),
            may("text", Text(WORDS)),
        ],
    ),
    line(
        "show_connection",
        Nobody,
        "What came of `shell_connection`.",
        &[must("state", Word(&["ok", "failed"])), must("text", Text(WORDS))],
    ),
    line(
        "show_screen",
        Nobody,
        "One of the shell's screens opened.",
        &[must("what", Word(&["pair", "arena", "settings", "about", "page"]))],
    ),
    line(
        "show_notice",
        Nobody,
        "The lasting notice while something is watched, or an answer comes. No `text`: it ends.",
        &[may("text", Text(LINE))],
    ),
    line(
        "show_settings",
        Nobody,
        "What the shell's settings and About show.",
        &[
            must("version", Text(32)),
            must("newer", Yes),
            must("keep", Yes),
            may("computers", List(&Object(&[must("id", Text(64)), must("name", Text(LINE)), may("seen", Number)]), 20)),
            may(
                "arena",
                Object(&[
                    must("url", Text(LINE)),
                    may("user", Text(LINE)),
                    note(may("key", Text(LINE)), "the name the phone's key has in Arena, never the key"),
                    may("address", Text(64)),
                    note(may("gateway", Text(LINE)), "the name the answers come from"),
                    may("cert", Object(CERT)),
                    note(may("from", Text(LINE)), FROM),
                    note(may("offer", Text(LINE)), OFFER),
                ]),
            ),
            note(may("fault", Text(LINE)), "the last one: file, line, thread, version, time; none of anybody's words"),
        ],
    ),
    line(
        "show_forgotten",
        Nobody,
        "What `shell_forget` asked for is done. At `everything` the shell deletes its keys in the keystore now, and not before: Arena's key is opened with one of them to be revoked. Then it makes new ones and says `shell_keys`.",
        &[must("what", Word(&["computer", "arena", "everything"]))],
    ),
    line(
        "show_fault",
        Nobody,
        "The engine had a fault and started once more; with `down` it did not, and waits for `shell_again`.",
        &[must("text", Text(WORDS)), may("down", Yes)],
    ),
    line(
        "show_newer",
        Nobody,
        "A newer version of the app is out. The shell opens its page when the person presses it.",
        &[must("version", Text(32)), must("url", Text(LINE))],
    ),
];

/// What `code-arena phone` and the window's dialog say to the phone process. The first line of a connection holds the
/// key of `phone.instance` beside them; no phone's line and no page can say these.
pub const LOCAL_TO_COMPUTER: &[Message] = &[
    line("phones", Nobody, "How it stands, and from now on each change of it.", &[]),
    line(
        "phone_code",
        Nobody,
        "A pairing code made: the one before ends. With `again` the present addresses for a phone that is paired, and no secret.",
        &[may("again", Yes)],
    ),
    line("phone_code_end", Nobody, "The code ends: the dialog was closed.", &[]),
    line(
        "phone_allow",
        Nobody,
        "The person's answer to `phone_wants`. No rights: not allowed.",
        &[must("number", Number), must("rights", RIGHT_WORDS)],
    ),
    line(
        "phone_rights",
        Nobody,
        "What a paired phone may do from now on.",
        &[must("id", Text(32)), must("rights", RIGHT_WORDS)],
    ),
    line(
        "phone_remove",
        Nobody,
        "A phone taken away, its line ended at once; `all`: every one, and a new key for the computer.",
        &[may("id", Text(32)), may("all", Yes)],
    ),
];

/// A phone asks to be let in: said to the dialog, and to a window that never opened it over its lender's line.
const WANTS: &[Field] = &[
    must("number", Number),
    must("name", Text(code::NAME)),
    must("address", Text(64)),
    note(may("digits", Text(8)), "none: a paired phone not seen for 30 days"),
    note(may("seen", Number), "when that was"),
    note(may("id", Text(32)), "of a paired phone: its id in `phones`"),
    note(may("rights", RIGHT_WORDS), "of a paired phone: what it may do, which is offered and never more"),
];
const WANTS_END: &[Field] = &[must("number", Number)];

/// What the phone process says to them.
pub const COMPUTER_TO_LOCAL: &[Message] = &[
    line(
        "phones",
        Nobody,
        "The paired phones, and where it listens.",
        &[
            must(
                "phones",
                List(
                    &Object(&[
                        must("id", Text(32)),
                        must("name", Text(code::NAME)),
                        must("rights", RIGHT_WORDS),
                        must("added", Number),
                        may("seen", Number),
                        note(must("here", Yes), "its line is up"),
                    ]),
                    100,
                ),
            ),
            must("addresses", List(&Text(64), 64)),
            note(
                may("public", List(&Text(64), 8)),
                "with no other address: this computer's that count as public, answered on once `phone.listen` names one",
            ),
            must("port", Number),
            note(may("text", Text(WORDS)), "what is wrong: nothing to listen on, a port taken"),
        ],
    ),
    line(
        "phone_code",
        Nobody,
        "The code.",
        &[
            must("text", Text(1024)),
            note(may("ends", Number), "how many milliseconds it lives; none: it has no secret"),
        ],
    ),
    line(
        "phone_code_end",
        Nobody,
        "The code is over: used, too old, or two phones came with it.",
        &[must("why", Word(&["used", "old", "two_phones", "closed"]))],
    ),
    line("phone_wants", Nobody, "A phone asks to be let in. The person compares the digits.", WANTS),
    line("phone_wants_end", Nobody, "It is not asked any more: settled, or the phone went.", WANTS_END),
    line("phone_error", Nobody, "Not done, and why.", &[must("of", Text(ID)), must("text", Text(WORDS))]),
];

const LENT: Field = note(must("m", Json(super::limits::LINE_TO_PHONE)), "the message, made anew by both ends");
const FACE: Kind = Word(&["window", "page", "editor", "phone"]);

/// What a program with a session open says to the phone process. Its first line is `lend_hello` with the key of
/// `phone.instance`.
pub const LENDER_TO_COMPUTER: &[Message] = &[
    line(
        "lend_hello",
        Nobody,
        "The first line.",
        &[
            note(must("lend", Number), "this line's own number: 1"),
            must("key", Text(ID)),
            must("version", Text(32)),
            must("pid", Number),
            must("face", FACE),
        ],
    ),
    line(
        "lend_session",
        Nobody,
        "The session it has open, at the start and at each change of it. None: it has none.",
        &[
            may("session", Text(ID)),
            may("folder", Text(PATH)),
            may("title", Text(LINE)),
            may("mode", Text(ID)),
            note(may("state", ROW_STATES), "waiting, working or at rest"),
            may("ask", Text(ID)),
            may("now", Text(LINE)),
            may("since", Number),
        ],
    ),
    session(
        "lend",
        Nobody,
        "A message of the followed session, for the phones that follow it: `phone_ask` and the driver's own.",
        &[
            LENT,
            note(
                may("to", Number),
                "for this phone's line alone; none: for every line that follows the session and had its own `state` already",
            ),
        ],
    ),
    session("lend_want", Nobody, "It wants to open a session the phone process has a driver for.", &[]),
];

/// What the phone process says to it.
pub const COMPUTER_TO_LENDER: &[Message] = &[
    line(
        "lend_hello",
        Nobody,
        "Taken, or not: another number of this line. Then its sessions are only listed and read.",
        &[must("ok", Yes), must("lend", Number), may("text", Text(WORDS))],
    ),
    session(
        "lend_follow",
        Nobody,
        "A phone follows the session from now on: its `state` is wanted for line `to`.",
        &[must("to", Number)],
    ),
    session("lend_leave", Nobody, "No phone follows it any more: nothing of it is wanted.", &[]),
    session(
        "lend",
        Nobody,
        "A message of a phone's, checked by its rights already; the driver checks it again. A yes or a no comes as `phone_answer{n, id, yes, of, by}`.",
        &[
            LENT,
            note(
                must(
                    "from",
                    Object(&[must("line", Number), must("name", Text(code::NAME)), must("rights", RIGHT_WORDS)]),
                ),
                "the phone's line, name and rights",
            ),
        ],
    ),
    session(
        "lend_have",
        Nobody,
        "The answer to `lend_want`: it is free now, or a turn of the phone's runs in it.",
        &[must("free", Yes), may("text", Text(WORDS))],
    ),
    line(
        "phone_wants",
        Nobody,
        "As to the dialog, said unasked to a lender whose `face` is `window` and to no other: it tells the person. The answer, `phone_allow`, is said on the dialog's own connection alone.",
        WANTS,
    ),
    line("phone_wants_end", Nobody, "It is not asked any more: settled, or the phone went.", WANTS_END),
];

/// What the phone process says to a driver once it has checked a yes, or passes on a no, in the place of the phone's
/// `phone_answer`: the driver compares `of` with the question that is open now under that id.
pub const CHECKED_ANSWER: &[Field] = &[
    must("id", Text(ID)),
    must("yes", Yes),
    note(must("of", Text(64)), "the SHA-256 of the question's string, in hex digits"),
    note(must("by", Text(code::NAME)), "the phone's name"),
];

/// A question's string (`phone_ask.body`): an object of these, written by the computer once and passed on unchanged.
/// The sheet's words are made from it and nothing else.
pub const BODY_FIELDS: &[Field] = &[
    note(must("v", Number), "1"),
    must("id", Text(ID)),
    must("session", Text(ID)),
    note(must("computer", Text(code::NAME)), "its name"),
    must("folder", Text(PATH)),
    note(may("chat", Text(LINE)), "the session's title"),
    must("from", Word(&["turn", "job", "run"])),
    note(may("task", Text(LINE)), "the background task's, loop's or schedule's title"),
    must("tool", Text(LINE)),
    may("subject", Text(BODY)),
    note(may("title", Text(WORDS)), "the question in words, as the window has it"),
    note(must("arguments", Json(BODY)), "the call's, whole"),
    note(may("change", Json(BODY)), "of an edit, what it would change: `{lines: [text]}`"),
    note(may("risk", Json(16 * 1024)), "the warning the window shows: `{destructive, outside, network, words}`"),
    may("timeless", Yes),
    may("background", Yes),
    must("asked", Number),
    note(may("computer_only", Yes), "a picture of the computer's screen: it is allowed on the computer alone"),
    note(may("cut", Yes), "not whole"),
];

/// The messages said the way `way` that are its own.
pub fn own(way: Way) -> &'static [Message] {
    match way {
        Way::PhoneToComputer => PHONE_TO_COMPUTER,
        Way::ComputerToPhone => COMPUTER_TO_PHONE,
        Way::PageToEngine => PAGE_TO_ENGINE,
        Way::EngineToPage => ENGINE_TO_PAGE,
        Way::ShellToEngine => SHELL_TO_ENGINE,
        Way::EngineToShell => ENGINE_TO_SHELL,
        Way::LocalToComputer => LOCAL_TO_COMPUTER,
        Way::ComputerToLocal => COMPUTER_TO_LOCAL,
        Way::LenderToComputer => LENDER_TO_COMPUTER,
        Way::ComputerToLender => COMPUTER_TO_LENDER,
    }
}

/// The names it takes over from the line between phone and computer, and which way they go there.
fn passes(way: Way) -> Option<(&'static [&'static str], Way)> {
    match way {
        Way::PageToEngine => Some((PAGE_PASSES, Way::PhoneToComputer)),
        Way::EngineToPage => Some((TO_PAGE_PASSES, Way::ComputerToPhone)),
        _ => None,
    }
}

/// The message `name` as it is said the way `way`; none: it is not said that way.
pub fn find(way: Way, name: &str) -> Option<&'static Message> {
    if let Some(m) = own(way).iter().find(|m| m.name == name) {
        return Some(m);
    }
    let (names, from) = passes(way)?;
    names.contains(&name).then(|| own(from).iter().find(|m| m.name == name)).flatten()
}

fn bridge(way: Way) -> bool {
    matches!(way, Way::PageToEngine | Way::EngineToPage)
}

/// The name a field goes by the way `way`. Between page and engine a message taken over from the computer's line names
/// a row wherever that one names a session, in its lists too: the page knows rows alone.
pub fn said(way: Way, f: &Field) -> &'static str {
    if bridge(way) && f.name == "session" { "row" } else { f.name }
}

/// The fields at the head of every message of its sort, before its own.
pub fn head(way: Way, m: &Message) -> std::slice::Iter<'static, Field> {
    const LINE_HEAD: &[Field] = &[N];
    const SESSION_HEAD: &[Field] = &[N, SESSION];
    const ROW_HEAD: &[Field] = &[N, ROW];
    match m.about {
        About::Line => LINE_HEAD,
        _ if bridge(way) => ROW_HEAD,
        _ => SESSION_HEAD,
    }
    .iter()
}

/// Every name said the way `way`.
pub fn all(way: Way) -> impl Iterator<Item = &'static str> {
    let taken = passes(way).map(|(names, _)| names).unwrap_or_default();
    own(way).iter().map(|m| m.name).chain(taken.iter().copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_said_once_each_way_and_what_is_taken_over_is_there() {
        for way in Way::ALL {
            let mut names: Vec<_> = all(way).collect();
            for n in &names {
                assert!(find(way, n).is_some(), "{}: {n}", way.name());
            }
            let before = names.len();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), before, "{}", way.name());
            assert_eq!(Way::of(way.name()), Some(way));
        }
    }

    #[test]
    fn the_page_has_no_word_for_a_yes_for_pairing_a_password_or_forgetting() {
        for name in all(Way::PageToEngine) {
            assert!(
                !["phone_answer", "phone_pair", "phone_proof", "phone_hello", "phone_arena"].contains(&name),
                "{name}"
            );
            assert!(!name.starts_with("shell_") && !name.contains("signin") && !name.contains("forget"), "{name}");
        }
    }

    #[test]
    fn a_phone_cannot_say_what_is_never_let_through() {
        for name in [
            "answer",
            "job_answer",
            "mode",
            "set_setting",
            "trust",
            "terminal_open",
            "save",
            "send",
            "stop",
            "quit",
            "schedule_save",
            "phone_allow",
            "phone_remove",
            "phones",
            "phone_code",
            "lend",
            "changes",
        ] {
            assert!(find(Way::PhoneToComputer, name).is_none(), "{name}");
        }
    }

    #[test]
    fn before_a_phone_is_known_it_can_say_three_things() {
        let first: Vec<_> = PHONE_TO_COMPUTER.iter().filter(|m| m.right == Right::Nobody).map(|m| m.name).collect();
        assert_eq!(first, ["phone_hello", "phone_proof", "phone_pair"]);
        assert_eq!(Right::of(["answer", "look", "root"]), Right::Answer);
        assert_eq!(Right::of([]), Right::Nobody);
        assert!(Right::Work > Right::Answer && Right::Answer > Right::Look && Right::Look > Right::Nobody);
    }
}
