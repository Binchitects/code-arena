//! A page of a session's thread for a phone (`phone_thread`), from the store alone: no driver need run the session, and
//! none is woken. `ide::kept_page` reads it as the faces' own pages are read; the thinking is left out by
//! `wire::shape::tell`.
//!
//! A page is `limits::PAGE_TURNS` turns, fewer when they are longer than `limits::PAGE` together. One turn alone that is
//! longer has its longest texts cut, those of its calls first, and when that is not enough the steps in its middle are
//! left out: what was asked and how it ended are always there.

use std::sync::{Arc, LazyLock};

use ca_agent::code_mode::{RUN_CODE, RunCode, without_mark};
use ca_phone::wire::limits::{PAGE, PAGE_TURNS};
use ca_phone::wire::names::Way;
use ca_phone::wire::shape;
use ca_session::{SessionError, Store};
use ca_tools::Tool;
use serde_json::{Value, json};

/// The most messages a page holds, one less than `names::PAGE_OF_THREAD` lets through: of more, the last ones would be
/// lost, and there may be a word of ours before them ([`with_unread`]).
const MESSAGES: usize = 4999;
/// Room for what a page holds beside its messages (a title, a folder, their names) at their longest, each letter of
/// them one that JSON writes with six.
const HEAD: usize = 32 * 1024;
/// A text is cut down to this, and no further.
const SHORTEST: usize = 256;
/// The most of another program's arguments that stand for what its call is about.
const OTHERS_SUBJECT: usize = 256;

const NOT_READ: &str = "This session could not be read just now.";

/// The answer to `phone_thread{session, before?}`. `live`: some program has the session open.
pub fn page(store: &Store, session: &str, before: Option<u64>, live: bool) -> Value {
    let none =
        |why: &str| json!({"type": "phone_thread", "session": session, "messages": [], "earlier": 0, "error": why});
    let s = match store.summary(session) {
        Ok(s) => s,
        Err(SessionError::NotFound(_)) => return none("This session is not there any more."),
        Err(e) => {
            crate::log::line(&format!("A phone's page of {session} could not be read: {e}"));
            return none(NOT_READ);
        }
    };
    let link = store.chat_link(session).ok().filter(|l| !l.off).and_then(|l| l.chat);
    let upto = link.as_ref().and_then(|_| store.last_sent(session).ok().flatten()).map(|(_, id)| id);
    let (messages, earlier, first) = fitting(store, session, before, s.turns, live);
    if messages.is_empty() && before.is_none() && s.turns > 0 {
        return none(NOT_READ);
    }
    json!({
        "type": "phone_thread", "session": session, "title": s.title, "folder": crate::overview::shown(&s.folder),
        "mode": s.mode, "messages": messages, "earlier": earlier, "first_turn": first, "chat": link, "upto": upto,
    })
}

/// The turns before `before` (the last ones without it) that fit a page, how many come before them, and the first of
/// them.
fn fitting(store: &Store, session: &str, before: Option<u64>, turns: i64, live: bool) -> (Vec<Value>, i64, i64) {
    // Past its end is its end.
    let before = before.map(|b| i64::try_from(b).unwrap_or(i64::MAX).min(turns + 1));
    let read = |most: usize| {
        let (messages, earlier, first, unread) = crate::ide::kept_page(store, session, most as i64, before);
        (shown(messages, live), earlier, first, unread)
    };
    let (messages, earlier, first, unread) = read(PAGE_TURNS);
    let most = last_that_fit(&messages);
    if most == PAGE_TURNS {
        return (with_unread(messages, unread), earlier, first);
    }
    // Read again, not cut out of what was read: where a page begins says how its messages are told.
    drop(messages);
    let (mut messages, earlier, first, unread) = read(most);
    if size(&messages) > PAGE - HEAD || messages.len() > MESSAGES {
        cut(&mut messages);
    }
    (with_unread(messages, unread), earlier, first)
}

/// The page with a word on those of its messages that could not be read: a gap is not passed over in silence.
fn with_unread(mut messages: Vec<Value>, unread: usize) -> Vec<Value> {
    if unread > 0 {
        let words = match unread {
            1 => "1 message here could not be read: the rest is shown. It is still kept as it was.".to_string(),
            n => format!("{n} messages here could not be read: the rest are shown. They are still kept as they were."),
        };
        messages.insert(0, json!({"role": "mark", "text": words}));
    }
    messages
}

/// How many of the last turns fit a page: [`PAGE_TURNS`] when all do, and one at least.
fn last_that_fit(messages: &[Value]) -> usize {
    let (mut bytes, mut count, mut whole, mut turn) = (0, 0, 0, None);
    for m in messages.iter().rev() {
        // The mark of a compaction is no turn's: it goes with the messages after it.
        if m["turn"].is_i64() && m["turn"].as_i64() != turn {
            whole += usize::from(turn.is_some());
            turn = m["turn"].as_i64();
        }
        bytes += length(m);
        count += 1;
        if bytes > PAGE - HEAD || count > MESSAGES {
            return whole.max(1);
        }
    }
    PAGE_TURNS
}

/// Its bytes on the line, with the comma after it.
fn length(m: &Value) -> usize {
    m.to_string().len() + 1
}

fn size(messages: &[Value]) -> usize {
    messages.iter().map(length).sum()
}

/// The messages as a phone is told them (`names::THREAD`), without what its page has no use for: a call's result stands
/// with its call.
fn shown(messages: Vec<Value>, live: bool) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::with_capacity(messages.len());
    for mut m in messages {
        // An open turn is somebody's who runs it, or was cut off.
        if m["ended"] == "running" {
            m["ended"] = if live { Value::Null } else { json!("interrupted") };
        }
        if m["role"] == "tool" {
            // How its turn ended is said with the turn's last message, which this may be.
            if let Some(last) = out.last_mut().filter(|l| l["turn"] == m["turn"]) {
                for k in ["ended", "error", "usage"] {
                    if last[k].is_null() && !m[k].is_null() {
                        last[k] = m[k].take();
                    }
                }
            }
            continue;
        }
        for c in m["tool_calls"].as_array_mut().into_iter().flatten() {
            says_its_subject(c);
        }
        if m["role"] == "mark" {
            m["text"] = m["summary"].take();
        }
        out.extend(told(&m));
    }
    out
}

/// What a call is about, where the session did not keep it: a driver asks its tools, which are not here, so a tool of
/// Code Arena's own is asked by its name, and another's call is told by its arguments.
fn says_its_subject(c: &mut Value) {
    static OWN: LazyLock<Vec<(String, Arc<dyn Tool>)>> = LazyLock::new(|| {
        let code: Arc<dyn Tool> = Arc::new(RunCode::default());
        ca_tools::builtin().into_iter().chain([code]).map(|t| (t.def().name, t)).collect()
    });
    let kept = c["subject"].as_str().unwrap_or("");
    let name = c["name"].as_str().unwrap_or("");
    // Of a program its mark is always there: whether it ran safely.
    let code = name == RUN_CODE;
    if !kept.is_empty() && !(code && without_mark(kept).is_empty()) || !c["arguments"].is_object() {
        return;
    }
    let subject = match OWN.iter().find(|(n, _)| n == name) {
        Some((_, t)) if code => format!("{kept}{}", without_mark(&t.subject(&c["arguments"]))),
        Some((_, t)) => t.subject(&c["arguments"]),
        None => {
            let call = ca_llm::ToolCall { id: String::new(), name: name.into(), arguments: c["arguments"].to_string() };
            let whole = crate::export::readable::whole_subject(&call);
            shape::cut(whole.trim(), OTHERS_SUBJECT)
        }
    };
    c["subject"] = json!(subject);
}

/// One message made anew as the protocol has it: what is counted is what will be sent.
fn told(m: &Value) -> Option<Value> {
    let page = json!({"type": "phone_thread", "session": "", "messages": [m], "earlier": 0});
    let mut page = shape::tell(Way::ComputerToPhone, &page)?;
    page["messages"].as_array_mut()?.pop()
}

/// One turn that is too long: its texts cut shorter and shorter until it fits, first what its calls were given and gave,
/// then what was said; then the steps in its middle left out.
fn cut(messages: &mut Vec<Value>) {
    for calls in [true, false] {
        let mut most = 16 * 1024;
        while size(messages) > PAGE - HEAD && most >= SHORTEST {
            for m in messages.iter_mut() {
                if calls {
                    for c in m.get_mut("tool_calls").and_then(Value::as_array_mut).into_iter().flatten() {
                        cut_call(c, most);
                    }
                } else {
                    for k in ["text", "typed", "error"] {
                        cut_text(m, k, most);
                    }
                }
            }
            most /= 2;
        }
    }
    let (mut from, mut left) = (messages.len(), PAGE - HEAD);
    // What was asked is the first message, or the one after a compaction's mark. Then from the end back as many as there
    // is room for.
    let head = 1 + messages.iter().take(2).position(|m| m["role"] == "user").unwrap_or(0);
    left = left.saturating_sub(size(&messages[..head.min(from)]) + 256);
    while from > head && messages.len() - from + head + 1 < MESSAGES {
        let bytes = length(&messages[from - 1]);
        if bytes > left {
            break;
        }
        left -= bytes;
        from -= 1;
    }
    if from > head {
        let n = from - head;
        let words = format!("{n} messages of this turn are left out here: it is too long for the phone.");
        let turn = messages[head - 1]["turn"].clone();
        messages.splice(head..from, [json!({"role": "mark", "text": words, "turn": turn})]);
    }
}

fn cut_call(c: &mut Value, most: usize) {
    if cut_text(c, "text", most) {
        c["cut"] = json!(true);
    }
    cut_text(c, "subject", most);
    // Not cut inside: half of what a call was given is not what it was given. And of many files their list goes whole.
    if let Some(o) = c.as_object_mut() {
        o.retain(|k, v| !matches!(k.as_str(), "arguments" | "diffs") || v.to_string().len() <= most);
    }
}

/// Whether the text `k` of `v` was longer.
fn cut_text(v: &mut Value, k: &str, most: usize) -> bool {
    match v.get(k).and_then(Value::as_str) {
        Some(t) if t.len() > most => {
            v[k] = json!(shape::cut(t, most));
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(turn: i64, text: &str) -> Value {
        json!({"role": "assistant", "text": text, "turn": turn})
    }

    #[test]
    fn as_many_of_the_last_turns_go_as_fit_and_one_always_does() {
        let fat = "x".repeat(PAGE / 3);
        let turns = |all: &[(i64, &str)]| all.iter().map(|(t, w)| says(*t, w)).collect::<Vec<_>>();
        assert_eq!(last_that_fit(&turns(&[(1, "a"), (2, "b")])), PAGE_TURNS);
        assert_eq!(last_that_fit(&turns(&[(1, &fat), (2, &fat), (2, "b"), (3, &fat)])), 2);
        assert_eq!(last_that_fit(&turns(&[(1, "a"), (2, &fat), (2, &fat), (2, &fat)])), 1);
        assert_eq!(last_that_fit(&turns(&[(1, &fat), (2, &fat), (3, &fat), (4, "b")])), 3);
        assert_eq!(last_that_fit(&[]), PAGE_TURNS);
    }

    #[test]
    fn a_page_says_how_many_of_its_messages_could_not_be_read() {
        assert_eq!(with_unread(vec![says(1, "a")], 0), [says(1, "a")]);
        for (unread, words) in [(1, "1 message here"), (3, "3 messages here")] {
            let page = with_unread(vec![says(1, "a")], unread);
            assert_eq!((page.len(), &page[0]["role"], &page[1]), (2, &json!("mark"), &says(1, "a")));
            assert!(page[0]["text"].as_str().is_some_and(|t| t.starts_with(words)), "{page:?}");
            assert_eq!(told(&page[0]), Some(page[0].clone()), "the protocol has it so");
        }
    }

    #[test]
    fn a_result_goes_with_its_call_and_how_the_turn_ended_with_the_last_that_is_left() {
        let all = vec![
            json!({"role": "user", "text": "go", "turn": 1}),
            json!({"role": "assistant", "text": "", "turn": 1, "tool_calls": [{"name": "ls", "text": "a"}], "reasoning": "x"}),
            json!({"role": "tool", "text": "a", "turn": 1, "ended": "stopped", "error": "why", "usage": {"ms": 1}}),
        ];
        let told = shown(all.clone(), false);
        assert_eq!(told.len(), 2);
        assert_eq!(
            (&told[1]["ended"], &told[1]["error"], &told[1]["usage"]),
            (&json!("stopped"), &json!("why"), &json!({"ms": 1}))
        );
        assert!(told[1].get("reasoning").is_none());
        // One that is open: at work, or cut off.
        let open = |live| {
            shown(vec![json!({"role": "user", "text": "go", "turn": 1, "ended": "running"})], live)[0]["ended"].clone()
        };
        assert_eq!((open(true), open(false)), (Value::Null, json!("interrupted")));
    }

    #[test]
    fn a_call_says_what_it_is_about_though_nobody_kept_it() {
        let about = |name: &str, kept: &str, arguments: Value| {
            let mut c = json!({"name": name, "subject": kept, "arguments": arguments});
            says_its_subject(&mut c);
            c["subject"].as_str().expect("a text").to_string()
        };
        assert_eq!(about("read_file", "", json!({"path": "a.rs"})), "a.rs");
        assert_eq!(about("run_shell", "", json!({"command": "npm test"})), "npm test");
        assert_eq!(about("read_file", "a.rs, as it was kept", json!({"path": "a.rs"})), "a.rs, as it was kept");
        let code = json!({"code": "print(1)", "safe": true});
        assert_eq!(about(RUN_CODE, "[safe] ", code.clone()), "[safe] print(1)");
        assert_eq!(about(RUN_CODE, "[full] print(2)", code), "[full] print(2)");
        // Another program's tool, and arguments that were none.
        assert_eq!(about("shop__find", "", json!({"query": "shoes"})), "shoes");
        assert_eq!(about("shop__buy", "", json!({"count": 2})), r#"{"count":2}"#);
        assert!(about("shop__buy", "", json!({"note": "x".repeat(9_000)})).len() <= OTHERS_SUBJECT);
        assert_eq!(about("read_file", "", Value::Null), "");
    }

    #[test]
    fn a_turn_too_long_loses_its_calls_texts_before_its_words() {
        let mut all = vec![json!({"role": "user", "text": "q".repeat(20_000), "turn": 1})];
        for _ in 0..100 {
            let call = json!({"name": "write", "text": "r".repeat(9_000), "arguments": {"content": "c".repeat(8_000)}});
            all.push(json!({"role": "assistant", "text": "s".repeat(3_000), "turn": 1, "tool_calls": [call]}));
        }
        let mut told = all.clone();
        cut(&mut told);
        assert!(size(&told) <= PAGE - HEAD, "{}", size(&told));
        assert_eq!((told.len(), &told[0]["text"], &told[7]["text"]), (all.len(), &all[0]["text"], &all[7]["text"]));
        let call = &told[7]["tool_calls"][0];
        assert_eq!((&call["cut"], call.get("arguments")), (&json!(true), None), "{call}");
        // What is said is cut when that is not enough.
        let mut told: Vec<Value> = (0..40).map(|_| says(1, &"s".repeat(100_000))).collect();
        cut(&mut told);
        assert!(size(&told) <= PAGE - HEAD && told.len() == 40);
        // And when nothing can be cut any more, the middle goes and is said to.
        let mut told: Vec<Value> = (0..20_000).map(|n| says(1, &format!("{n} {}", "s".repeat(150)))).collect();
        cut(&mut told);
        assert!(size(&told) <= PAGE - HEAD && told.len() <= MESSAGES, "{} {}", size(&told), told.len());
        assert!(told[0]["text"].as_str().is_some_and(|t| t.starts_with("0 ")));
        assert_eq!(told[1]["role"], "mark");
        assert!(told.last().expect("last")["text"].as_str().is_some_and(|t| t.starts_with("19999 ")));
        // What was asked stays where a compaction's mark stands before it.
        let mut told =
            vec![json!({"role": "mark", "text": "before"}), json!({"role": "user", "text": "go", "turn": 1})];
        told.extend((0..20_000).map(|n| says(1, &format!("{n} {}", "s".repeat(150)))));
        cut(&mut told);
        assert!(size(&told) <= PAGE - HEAD);
        assert_eq!((&told[1]["text"], &told[2]["role"], &told[2]["turn"]), (&json!("go"), &json!("mark"), &json!(1)));
    }
}
