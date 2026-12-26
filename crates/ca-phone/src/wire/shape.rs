//! A message made anew, field by field, from what [`names`](super::names) says it holds. Whatever comes over a line is
//! read by [`read`], which refuses a message with a field too long or of another kind; whatever is told is made by
//! [`tell`], which cuts what is too long and leaves out what it does not know. So a field nobody wrote down goes
//! nowhere, in either way.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use super::names::{self, Field, Kind, Message, Way};

/// Why a message was not taken.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Wrong {
    #[error("not a message")]
    NoMessage,
    #[error("no such message here: {0}")]
    Unknown(String),
    #[error("{0} is missing")]
    Missing(&'static str),
    #[error("{0} is not what it should be, or is too long")]
    Field(&'static str),
}

/// A message that came the way `way`, made anew. A field that is not known is left out (a newer side may send it); one
/// that is known and wrong refuses the whole message.
pub fn read(way: Way, m: &Value) -> Result<(&'static Message, Value), Wrong> {
    let name = m["type"].as_str().ok_or(Wrong::NoMessage)?;
    let what = names::find(way, name).ok_or_else(|| Wrong::Unknown(name.chars().take(64).collect()))?;
    let mut out = Map::new();
    out.insert("type".into(), json!(what.name));
    for f in names::head(way, what).chain(what.fields) {
        let name = names::said(way, f);
        match m.get(name) {
            Some(v) if !v.is_null() => {
                out.insert(name.into(), strict(way, &f.kind, v).ok_or(Wrong::Field(name))?);
            }
            _ if f.must => return Err(Wrong::Missing(name)),
            _ => {}
        }
    }
    Ok((what, Value::Object(out)))
}

/// One line that came, read: not JSON is [`Wrong::NoMessage`].
pub fn line(way: Way, line: &[u8]) -> Result<(&'static Message, Value), Wrong> {
    let m: Value = serde_json::from_slice(line).map_err(|_| Wrong::NoMessage)?;
    read(way, &m)
}

/// Whether a message that is known the way `way` holds a text longer than it may be, at any depth: what [`read`] refuses
/// it for, where the words in it may be a person's.
pub fn too_long(way: Way, m: &Value) -> bool {
    fn long<'a>(way: Way, fields: impl Iterator<Item = &'a Field>, m: &Value) -> bool {
        let mut fields = fields;
        fields.any(|f| m.get(names::said(way, f)).is_some_and(|v| long_one(way, &f.kind, v)))
    }
    fn long_one(way: Way, kind: &Kind, v: &Value) -> bool {
        match kind {
            Kind::Text(most) => v.as_str().is_some_and(|s| s.len() > *most),
            Kind::List(of, _) => v.as_array().is_some_and(|all| all.iter().any(|v| long_one(way, of, v))),
            Kind::Object(fields) => long(way, fields.iter(), v),
            _ => false,
        }
    }
    let Some(what) = m["type"].as_str().and_then(|name| names::find(way, name)) else { return false };
    long(way, names::head(way, what).chain(what.fields), m)
}

/// A message to be sent the way `way`, made anew from `m`: its known fields alone, texts and lists cut to their
/// longest. None: no such message goes that way, or a field it must have is not there.
pub fn tell(way: Way, m: &Value) -> Option<Value> {
    let what = names::find(way, m["type"].as_str()?)?;
    let mut out = Map::new();
    out.insert("type".into(), json!(what.name));
    fill(way, &mut out, names::head(way, what).chain(what.fields), m)?;
    Some(Value::Object(out))
}

fn fill<'a>(way: Way, out: &mut Map<String, Value>, fields: impl Iterator<Item = &'a Field>, m: &Value) -> Option<()> {
    for f in fields {
        let name = names::said(way, f);
        match m.get(name).filter(|v| !v.is_null()).and_then(|v| loose(way, &f.kind, v)) {
            Some(v) => {
                out.insert(name.into(), v);
            }
            None if f.must => return None,
            None => {}
        }
    }
    Some(())
}

/// The largest whole number every side reads as it was written (JavaScript's).
const WHOLE: u64 = 1 << 53;

fn whole(v: &Value) -> Option<Value> {
    let n = v.as_u64().or_else(|| v.as_f64().filter(|f| f.fract() == 0.0 && *f >= 0.0).map(|f| f as u64))?;
    (n <= WHOLE).then(|| json!(n))
}

fn strict(way: Way, kind: &Kind, v: &Value) -> Option<Value> {
    match kind {
        Kind::Text(most) => v.as_str().filter(|s| s.len() <= *most).map(|s| json!(s)),
        Kind::Word(words) => v.as_str().filter(|s| words.contains(s)).map(|s| json!(s)),
        Kind::Number => whole(v),
        Kind::Amount => v.as_f64().filter(|f| f.is_finite()).map(|_| v.clone()),
        Kind::Yes => v.as_bool().map(|b| json!(b)),
        Kind::Id => whole(v).or_else(|| v.as_str().filter(|s| s.len() <= names::ID).map(|s| json!(s))),
        Kind::Bytes(least, most) => {
            let s = v.as_str()?;
            // Checked by its length first, so that no long text is taken apart.
            let ok = s.len() <= most.div_ceil(3) * 4
                && STANDARD.decode(s).is_ok_and(|b| (*least..=*most).contains(&b.len()));
            ok.then(|| json!(s))
        }
        Kind::List(of, most) => {
            let all = v.as_array().filter(|a| a.len() <= *most)?;
            all.iter().map(|v| strict(way, of, v)).collect::<Option<Vec<_>>>().map(Value::Array)
        }
        Kind::Object(fields) => {
            v.as_object()?;
            let mut out = Map::new();
            for f in *fields {
                let name = names::said(way, f);
                match v.get(name) {
                    Some(v) if !v.is_null() => {
                        out.insert(name.into(), strict(way, &f.kind, v)?);
                    }
                    _ if f.must => return None,
                    _ => {}
                }
            }
            Some(Value::Object(out))
        }
        Kind::Json(most) => (v.to_string().len() <= *most).then(|| v.clone()),
    }
}

fn loose(way: Way, kind: &Kind, v: &Value) -> Option<Value> {
    match kind {
        Kind::Text(most) => v.as_str().map(|s| json!(cut(s, *most))),
        // One bad row does not lose the list.
        Kind::List(of, most) => {
            Some(Value::Array(v.as_array()?.iter().filter_map(|v| loose(way, of, v)).take(*most).collect()))
        }
        Kind::Object(fields) => {
            v.as_object()?;
            let mut out = Map::new();
            fill(way, &mut out, fields.iter(), v)?;
            Some(Value::Object(out))
        }
        _ => strict(way, kind, v),
    }
}

/// `text` in `most` bytes: cut where a letter ends, its last sign `…` then.
pub fn cut(text: &str, most: usize) -> String {
    if text.len() <= most {
        return text.to_string();
    }
    let mut end = most.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_comes_is_made_anew_and_a_field_nobody_knows_is_left_out() {
        let sent =
            json!({"type": "phone_send", "session": "s1", "text": "hi", "key": "k", "when": "now", "mode": "yolo"});
        let (what, read) = read(Way::PhoneToComputer, &sent).expect("taken");
        assert_eq!(what.name, "phone_send");
        assert_eq!(read, json!({"type": "phone_send", "session": "s1", "text": "hi", "key": "k", "when": "now"}));
    }

    #[test]
    fn what_comes_wrong_is_refused_whole() {
        let ok = json!({"type": "phone_send", "session": "s1", "text": "hi", "key": "k", "when": "now"});
        let with = |k: &str, v: Value| {
            let mut m = ok.clone();
            m[k] = v;
            read(Way::PhoneToComputer, &m).err()
        };
        assert_eq!(with("text", json!("x".repeat(super::super::limits::TEXT + 1))), Some(Wrong::Field("text")));
        assert_eq!(with("text", json!(["hi"])), Some(Wrong::Field("text")));
        assert_eq!(with("text", Value::Null), Some(Wrong::Missing("text")));
        assert_eq!(with("when", json!("later")), Some(Wrong::Field("when")));
        assert_eq!(with("type", json!("terminal_open")), Some(Wrong::Unknown("terminal_open".into())));
        assert_eq!(line(Way::PhoneToComputer, b"[1").err(), Some(Wrong::NoMessage));
        assert_eq!(line(Way::PhoneToComputer, b"[1]").err(), Some(Wrong::NoMessage));
    }

    #[test]
    fn what_is_told_is_cut_and_what_it_must_have_is_there_or_it_is_not_told() {
        let m = json!({"type": "notice", "session": "s", "text": "é".repeat(20_000), "secret": 1});
        let told = tell(Way::ComputerToPhone, &m).expect("told");
        let text = told["text"].as_str().expect("text");
        assert!(text.len() <= 16 * 1024 && text.ends_with('…') && told.get("secret").is_none());
        assert_eq!(tell(Way::ComputerToPhone, &json!({"type": "notice", "session": "s"})), None);
        assert_eq!(tell(Way::ComputerToPhone, &json!({"type": "settings", "session": "s"})), None);
        // A row that is no row is left out, the others stay.
        let hits =
            json!({"type": "phone_find", "words": "a", "hits": [7, {"session": "s", "title": "t", "text": "a"}]});
        assert_eq!(tell(Way::ComputerToPhone, &hits).expect("told")["hits"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn a_cut_text_ends_at_a_letter() {
        assert_eq!((cut("abc", 3).as_str(), cut("abcd", 3).as_str()), ("abc", "…"));
        assert_eq!(cut("ééé", 5), "é…");
    }
}
