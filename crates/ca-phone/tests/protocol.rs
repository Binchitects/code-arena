//! The protocol's examples (`crates/ca-cli/tests/fixtures/phone/`) held against its lists (`wire::names`): the
//! program's and the page's tests read the same files, so a message changed on one side fails on the others. And the
//! lists in docs/phone-protocol.md held against both: `PHONE_DOC=write cargo test -p ca-phone --test protocol` writes
//! them anew.
// A test is a program with an environment, which the engine is not.
#![allow(clippy::unwrap_used, clippy::disallowed_methods)]

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ca_phone::wire::code::{Code, CodeError};
use ca_phone::wire::names::{self, About, Field, Kind, Right, Way};
use ca_phone::wire::{keys, limits, shape, texts};
use serde_json::Value;

fn here(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(path)
}

/// Every example: its file's name, the way it goes, the message.
fn examples() -> Vec<(String, Way, Value)> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(here("crates/ca-cli/tests/fixtures/phone")).unwrap() {
        let path = e.unwrap().path();
        if path.extension().is_none_or(|x| x != "jsonl") {
            continue;
        }
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        for line in std::fs::read_to_string(&path).unwrap().lines() {
            let v: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{name}: {e}"));
            let way = Way::of(v["way"].as_str().unwrap()).unwrap_or_else(|| panic!("{name}: {}", v["way"]));
            out.push((name.clone(), way, v["m"].clone()));
        }
    }
    assert!(!out.is_empty());
    out
}

/// The longest line that goes a way, its line end with it.
fn longest(way: Way, right: Right) -> usize {
    match way {
        Way::PhoneToComputer if right == Right::Nobody => limits::LINE_BEFORE,
        Way::PhoneToComputer => limits::LINE_TO_COMPUTER,
        Way::ComputerToPhone | Way::EngineToPage | Way::EngineToShell => limits::LINE_TO_PHONE,
        Way::PageToEngine | Way::ShellToEngine => limits::LINE_TO_ENGINE,
        _ => limits::LINE_LENT,
    }
}

#[test]
fn each_example_is_its_files_message_and_reads_back_as_it_was() {
    for (name, way, m) in examples() {
        assert_eq!(m["type"], name.as_str(), "the file's name is the message's");
        let (what, read) = shape::read(way, &m).unwrap_or_else(|e| panic!("{} {name}: {e}\n{m}", way.name()));
        assert_eq!(read, m, "{} {name}: a field that is not in the list", way.name());
        assert_eq!(shape::tell(way, &m).as_ref(), Some(&m), "{} {name}", way.name());
        assert!(m.to_string().len() < longest(way, what.right));
        // What a program that lends a session passes on is a message of the phone's line, with no session of its own.
        if name == "lend" {
            let inner = &m["m"];
            let back = way == Way::ComputerToLender;
            let to = if back { Way::PhoneToComputer } else { Way::ComputerToPhone };
            assert!(names::find(to, inner["type"].as_str().unwrap()).is_some(), "{inner}");
        }
    }
}

#[test]
fn every_message_and_every_field_of_it_has_an_example() {
    let mut seen: BTreeMap<(&str, String), BTreeSet<String>> = BTreeMap::new();
    for (name, way, m) in examples() {
        let at = seen.entry((way.name(), name)).or_default();
        for (k, v) in m.as_object().unwrap() {
            within(at, k, v);
        }
    }
    let mut missing = Vec::new();
    for way in Way::ALL {
        for name in names::all(way) {
            let Some(at) = seen.get(&(way.name(), name.to_string())) else {
                missing.push(format!("{} {name}", way.name()));
                continue;
            };
            let m = names::find(way, name).unwrap();
            // `n` is every message's, and shown with some.
            for f in names::head(way, m).skip(1).chain(m.fields) {
                asked(&mut missing, at, (way, name), "", f);
            }
        }
    }
    assert!(missing.is_empty(), "no example of:\n{}", missing.join("\n"));
}

/// The page knows rows alone: no line of the bridge names a session, at any depth.
#[test]
fn between_page_and_engine_a_row_stands_where_a_session_stood() {
    for (name, way, m) in examples() {
        if matches!(way, Way::PageToEngine | Way::EngineToPage) {
            let mut at = BTreeSet::new();
            within(&mut at, "", &m);
            assert!(!at.iter().any(|f| f.ends_with(".session")), "{} {name}: {m}", way.name());
        }
    }
    let m = serde_json::json!({"type": "phone_new", "key": "k", "session": "x"});
    assert!(shape::read(Way::EngineToPage, &m).unwrap().1["session"].is_null());
}

/// The names of a value's fields, each with those above it.
fn within(at: &mut BTreeSet<String>, path: &str, v: &Value) {
    at.insert(path.to_string());
    match v {
        Value::Object(o) => o.iter().for_each(|(k, v)| within(at, &format!("{path}.{k}"), v)),
        Value::Array(a) => a.iter().for_each(|v| within(at, path, v)),
        _ => {}
    }
}

fn asked(missing: &mut Vec<String>, at: &BTreeSet<String>, message: (Way, &str), above: &str, f: &Field) {
    let name = names::said(message.0, f);
    let path = if above.is_empty() { name.to_string() } else { format!("{above}.{name}") };
    if !at.contains(&path) {
        missing.push(format!("{} {}: {path}", message.0.name(), message.1));
        return;
    }
    let mut kind = &f.kind;
    while let Kind::List(of, _) = kind {
        kind = of;
    }
    // A thread's messages and a call's fields are the same wherever they stand: `state` shows them all.
    if let Kind::Object(fields) = kind
        && !(path.starts_with("messages") && message.1 != "phone_thread")
    {
        fields.iter().filter(|f| path != "messages.tool_calls" || f.must).for_each(|f| {
            asked(missing, at, message, &path, f);
        });
    }
}

fn signed() -> Value {
    let text = std::fs::read_to_string(here("crates/ca-cli/tests/fixtures/phone/signed.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    STANDARD.decode(v.as_str().unwrap()).unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().fold(String::new(), |mut s, b| {
        write!(s, "{b:02x}").unwrap();
        s
    })
}

/// The bytes that are signed are those of the example file, made there by another program (Python and openssl) from
/// the document's words: nobody may change them within protocol number 1.
#[test]
fn the_signed_bytes_the_digits_and_the_code_are_those_of_the_example() {
    let v = signed();
    let spki = |k: &str| bytes(&v["keys"][k]["spki"]);
    let (who, yes) = (spki("who"), spki("yes"));
    let computer = keys::hash(&spki("computer"));
    assert_eq!(hex(&computer), v["computer_sha256"].as_str().unwrap());
    assert_eq!(keys::phone_id(&who), v["phone_id"].as_str().unwrap());
    let nonce: [u8; 32] = bytes(&v["nonce"]).try_into().unwrap();
    let secret: [u8; 16] = bytes(&v["secret"]).try_into().unwrap();
    let text = |k: &str| v[k]["text"].as_str().unwrap().to_string();
    let y = &v["yes"];
    let (session, id, body) = (y["session"].as_str().unwrap(), y["id"].as_str().unwrap(), y["body"].as_str().unwrap());
    let made = [
        ("who", texts::who(&computer, &nonce, v["phone_id"].as_str().unwrap()), &who),
        ("pair", texts::pair(&computer, &nonce, &secret, v["name"].as_str().unwrap(), &who, &yes), &who),
        ("yes", texts::yes(&computer, &nonce, session, id, body), &yes),
    ];
    for (k, bytes_, key) in &made {
        assert_eq!(hex(bytes_), text(k), "{k}");
        assert_eq!(keys::check(key, bytes_, &bytes(&v[*k]["sign"])), Ok(()), "{k}");
    }
    // A yes is the key "yes"'s, and for that string alone.
    assert!(keys::check(&who, &made[2].1, &bytes(&y["sign"])).is_err());
    let other = texts::yes(&computer, &nonce, session, id, &body.replace("test", "tesT"));
    assert!(keys::check(&yes, &other, &bytes(&y["sign"])).is_err());
    assert_eq!(hex(&texts::of_body(body)), y["body_sha256"].as_str().unwrap());
    assert_eq!(texts::digits(&computer, &secret, &who, &yes), v["digits"].as_str().unwrap());

    for c in v["codes"].as_array().unwrap() {
        let code = Code::read(c["text"].as_str().unwrap()).unwrap();
        assert_eq!((code.computer, code.port), (computer, c["port"].as_u64().unwrap() as u16));
        assert_eq!(code.secret, (c["kind"] == "pair").then_some(secret));
        let addresses: Vec<String> = code.addresses.iter().map(ToString::to_string).collect();
        assert_eq!(serde_json::json!(addresses), c["addresses"]);
        assert_eq!(code.name, c["name"].as_str().unwrap());
        assert_eq!(code.text().unwrap(), c["text"].as_str().unwrap());
    }
    assert_eq!(Code::read("CODEARENA1:AAAA"), Err(CodeError::Broken));
}

/// A question's string is an object of the fields the list has, and no more.
#[test]
fn a_questions_string_holds_the_fields_of_the_list() {
    const BODY: Kind = Kind::Object(names::BODY_FIELDS);
    let mut seen = BTreeSet::new();
    for (_, _, m) in examples().into_iter().filter(|(n, w, _)| n == "phone_ask" && *w == Way::ComputerToPhone) {
        let body: Value = serde_json::from_str(m["body"].as_str().unwrap()).unwrap();
        let Kind::Object(fields) = BODY else { unreachable!() };
        for (k, _) in body.as_object().unwrap() {
            assert!(fields.iter().any(|f| f.name == k), "{k}");
            seen.insert(k.clone());
        }
        for f in fields.iter().filter(|f| f.must) {
            assert!(!body[f.name].is_null(), "{}: {body}", f.name);
        }
        // The two that are JSON in the list have one shape each, the one a driver writes.
        let of = |v: &Value| v.as_object().map(|o| o.keys().cloned().collect::<BTreeSet<String>>());
        let named = |names: &[&str]| Some(names.iter().map(ToString::to_string).collect::<BTreeSet<_>>());
        if let Some(risk) = body.get("risk") {
            assert_eq!(of(risk), named(&["destructive", "outside", "network", "words"]), "{risk}");
        }
        if let Some(change) = body.get("change") {
            assert_eq!(of(change), named(&["lines"]), "{change}");
            assert!(change["lines"].as_array().unwrap().iter().all(Value::is_string), "{change}");
        }
        assert_eq!((&body["id"], &body["session"]), (&m["id"], &m["session"]));
        // `cut` stands around one that is not whole, and around one the computer alone allows; and around no other.
        assert_eq!(body["cut"] == true || body["computer_only"] == true, m["cut"] == true);
    }
    let all: BTreeSet<String> = names::BODY_FIELDS.iter().map(|f| f.name.to_string()).collect();
    assert_eq!(seen, all, "each field has an example");
}

/// Under one number a sheet's title, rows and warning stay as they were: what the person reads is what they allow.
#[test]
fn a_sheet_told_again_under_its_number_differs_in_allow_state_and_text_alone() {
    let mut told: BTreeMap<u64, Vec<Value>> = BTreeMap::new();
    for (_, _, m) in examples().into_iter().filter(|(n, _, _)| n == "show_sheet") {
        told.entry(m["sheet"].as_u64().unwrap()).or_default().push(m);
    }
    assert!(told.values().any(|t| t.len() > 1), "an example of a sheet told again");
    for t in told.values() {
        for m in &t[1..] {
            for k in ["kind", "title", "rows", "warning"] {
                assert_eq!(m[k], t[0][k], "{k}");
            }
        }
        if t[0]["kind"] == "ask" && t[0]["state"] == "open" && t.len() > 1 {
            assert_eq!((&t[0]["allow"], &t[1]["allow"]), (&Value::Bool(false), &Value::Bool(true)));
        }
    }
}

// ---- the document ----

fn size(n: usize) -> String {
    if n >= 1024 && n.is_multiple_of(1024) { format!("{} KB", n / 1024) } else { n.to_string() }
}

fn kind(k: &Kind) -> String {
    match k {
        Kind::Text(n) => format!("text {}", size(*n)),
        Kind::Word(w) => w.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(" "),
        Kind::Number => "number".into(),
        Kind::Amount => "amount".into(),
        Kind::Yes => "yes/no".into(),
        Kind::Id => "id".into(),
        Kind::Bytes(a, b) if a == b => format!("{a} bytes"),
        Kind::Bytes(a, b) => format!("{a} to {b} bytes"),
        Kind::List(of, n) => format!("list of up to {n}: {}", kind(of)),
        Kind::Object(f) => format!("{{{}}}", f.iter().map(field).collect::<Vec<_>>().join("; ")),
        Kind::Json(n) => format!("JSON {}", size(*n)),
    }
}

fn field(f: &Field) -> String {
    let note = if f.note.is_empty() { String::new() } else { format!(" ({})", f.note) };
    format!("**{}**{} {}{note}", f.name, if f.must { "" } else { "?" }, kind(&f.kind))
}

fn row(m: &names::Message) -> String {
    let about = match m.about {
        About::Line => "",
        About::Session => "session",
        About::Driver => "driver",
    };
    let fields: Vec<String> = m.fields.iter().map(field).collect();
    let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    let what = if m.what.is_empty() { "The answer to it." } else { m.what };
    format!("| `{}` | {} | {about} | {} | {} |\n", m.name, m.right.name(), cell(what), cell(&fields.join("<br>")))
}

fn lists() -> String {
    let mut out = String::new();
    for way in Way::ALL {
        let title = way.name().replace('>', " to ");
        let _ = write!(out, "### From {title}\n\n| name | right | about | what | fields |\n|---|---|---|---|---|\n");
        names::own(way).iter().for_each(|m| out.push_str(&row(m)));
        let own: BTreeSet<&str> = names::own(way).iter().map(|m| m.name).collect();
        let taken: Vec<String> = names::all(way).filter(|n| !own.contains(n)).map(|n| format!("`{n}`")).collect();
        if !taken.is_empty() {
            let from = if way == Way::PageToEngine { "phone to computer" } else { "computer to phone" };
            let _ = write!(out, "\nAs from {from}, with `row` for `session`: {}.\n", taken.join(", "));
        }
        out.push('\n');
    }
    out
}

fn fields_of(fields: &[Field]) -> String {
    fields.iter().map(|f| format!("- {}\n", field(f))).collect()
}

#[test]
fn the_document_has_the_lists_as_they_are() {
    let path = here("docs/phone-protocol.md");
    let was = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    let mut now = was.clone();
    for (mark, text) in [
        ("messages", lists()),
        ("question", fields_of(names::BODY_FIELDS)),
        ("checked", fields_of(names::CHECKED_ANSWER)),
    ] {
        let (begin, end) = (format!("<!-- {mark}: written by a test -->\n"), format!("<!-- /{mark} -->"));
        let from = now.find(&begin).unwrap_or_else(|| panic!("no {begin}")) + begin.len();
        let to = from + now[from..].find(&end).unwrap();
        now.replace_range(from..to, &format!("\n{}\n", text.trim_end()));
    }
    if std::env::var_os("PHONE_DOC").is_some_and(|v| v == "write") {
        std::fs::write(&path, &now).unwrap();
        return;
    }
    assert!(was == now, "docs/phone-protocol.md is not as the lists are: run this test with PHONE_DOC=write");
}
