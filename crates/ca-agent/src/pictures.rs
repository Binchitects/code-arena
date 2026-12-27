//! Pictures that go with a person's message without Arena: a file known for one by its first bytes, held as the
//! message sends it, and what the model reads of it in the words (its name, and whether it is shown).

use std::borrow::Cow;
use std::io::Read;
use std::path::Path;

use crate::turn::Attached;

/// The most bytes of one picture.
pub const MOST_BYTES: u64 = 5 * 1024 * 1024;
/// The most pictures one message carries, and their bytes together: a request past about 30 MB is refused by most
/// providers, and base64 makes a third more of them.
pub const MOST: usize = 10;
pub const MOST_TOGETHER: u64 = 20 * 1024 * 1024;

/// The block that names a message's files begins and ends with these.
pub const MARKER: &str = "\n\n<uploaded>";
pub const END: &str = "\n</uploaded>";

/// What the block says of a picture the model is shown, of one it cannot see, and of one it refused.
pub const SHOWN: &str = "(the picture is shown with this message)";
pub const UNSEEN: &str = "(a picture: this model cannot see pictures, ask the person what it shows if it matters)";
const REFUSED: &str = "(a picture the model refused: it is not shown, ask the person what it shows if it matters)";
const NOT_GIVEN: &str = "(a picture that is not given to you: ask the person what it shows if it matters)";
const GONE: &str = "(a picture that was shown with this message, and no longer is)";

/// A picture, as its message sends it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picture {
    /// Its own by its name and bytes: the same file attached again is the same picture.
    pub id: String,
    pub name: String,
    /// Its media type, by its bytes.
    pub kind: String,
    pub size: u64,
    /// Its bytes as a data URL.
    pub url: String,
}

/// A size as people read it: "7.2 MB", "512 KB".
fn size_text(n: u64) -> String {
    match n {
        n if n >= 1 << 20 => format!("{:.1} MB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{} KB", n >> 10),
        n => format!("{n} bytes"),
    }
}

fn too_large(name: &str, size: u64) -> String {
    format!("{name} is {}: a picture may hold {} MB.", size_text(size), MOST_BYTES >> 20)
}

impl Picture {
    /// A picture of these bytes; `Ok(None)`: they are no picture a model is sent. The words of why not, when it is
    /// too large.
    pub fn of(name: &str, bytes: &[u8]) -> Result<Option<Picture>, String> {
        let Some(kind) = ca_llm::pictures::kind_of(bytes) else { return Ok(None) };
        let size = bytes.len() as u64;
        if size > MOST_BYTES {
            return Err(too_large(name, size));
        }
        let id = ca_tools::code_index::fnv(bytes) ^ ca_tools::code_index::fnv(name.as_bytes()).rotate_left(1);
        Ok(Some(Picture {
            id: format!("pic-{id:016x}"),
            name: name.to_string(),
            kind: kind.to_string(),
            size,
            url: ca_llm::pictures::data_url(kind, bytes),
        }))
    }

    /// The picture at a real path. Only its first bytes are read where it is no picture, or too large.
    pub fn read(real: &Path, name: &str) -> Result<Option<Picture>, String> {
        let failed = |e: std::io::Error| format!("{name} could not be read: {e}");
        if !real.is_file() {
            return Ok(None);
        }
        let mut file = std::fs::File::open(real).map_err(failed)?;
        let mut bytes = Vec::new();
        file.by_ref().take(16).read_to_end(&mut bytes).map_err(failed)?;
        if ca_llm::pictures::kind_of(&bytes).is_none() {
            return Ok(None);
        }
        let size = file.metadata().map_err(failed)?.len();
        if size > MOST_BYTES {
            return Err(too_large(name, size));
        }
        file.take(MOST_BYTES + 1).read_to_end(&mut bytes).map_err(failed)?;
        Picture::of(name, &bytes)
    }
}

/// A picture of the person's at a path as typed, held to what `read_file` may read: inside the folders the tools may
/// use, and not refused by a kept rule. `Ok(None)`: the file is no picture. The words of why not.
pub fn at(path: &str, ws: &ca_workspace::Workspace, policy: &crate::policy::Policy) -> Result<Option<Picture>, String> {
    let real = ws.resolve(path).map_err(|e| e.to_string())?;
    let shown = ws.display(&real);
    let picture = Picture::read(&real, &shown)?;
    if picture.is_some()
        && let Some(why) = no_reading(path, &shown, policy)
    {
        return Err(format!("{shown}: {why}"));
    }
    Ok(picture)
}

/// Why `read_file` may not read a file the person named, by the path as typed or as shown. A tool the person set to
/// ask does not hold it back: naming the file is their word.
pub(crate) fn no_reading(path: &str, shown: &str, policy: &crate::policy::Policy) -> Option<String> {
    [path, shown].into_iter().find_map(|p| match policy.decide("read_file", ca_tools::Kind::Read, p) {
        crate::Decision::Refuse(why) => Some(why),
        crate::Decision::Ask if policy.secret_read("read_file", p) => Some("it may hold secrets".to_string()),
        _ => None,
    })
}

/// A name as an attribute holds it: no quotes, no line breaks, no angle brackets.
fn clean(value: &str) -> String {
    let text: String =
        value.chars().map(|c| if matches!(c, '"' | '<' | '>') || c.is_control() { '_' } else { c }).collect();
    text.trim().chars().take(200).collect()
}

/// The bytes of the pictures a message holds already, from their data URLs.
fn bytes_of(images: &[String]) -> u64 {
    images.iter().map(|u| u.len() as u64 * 3 / 4).sum()
}

/// What goes with a message for its pictures: each named in the words, and shown unless the model's list says it does
/// not see (`sees`). `had`: the pictures the message holds already, which count with these.
pub fn attached(pictures: &[Picture], sees: Option<bool>, had: &[String]) -> Attached {
    if pictures.is_empty() {
        return Attached::default();
    }
    let mut section = String::from(MARKER);
    let mut images: Vec<String> = Vec::new();
    let mut together = bytes_of(had);
    for p in pictures {
        let said = if sees == Some(false) {
            UNSEEN.to_string()
        } else if p.url.is_empty() {
            "(a picture that is no longer kept: it is not shown)".to_string()
        } else if had.len() + images.len() >= MOST || together + p.size > MOST_TOGETHER {
            format!("(a picture not shown: a message carries {MOST} at most, of {} MB together)", MOST_TOGETHER >> 20)
        } else {
            together += p.size;
            images.push(p.url.clone());
            SHOWN.to_string()
        };
        section.push_str(&format!(
            "\n<upload id=\"{}\" name=\"{}\" kind=\"image\" type=\"{}\">{said}</upload>",
            clean(&p.id),
            clean(&p.name),
            clean(&p.kind)
        ));
    }
    section.push_str(END);
    Attached { section, images }
}

/// What the person is told of the pictures that do not go with their message though the model may see them: those past
/// what a message carries, and those whose bytes are no longer kept. None: all of them go.
pub fn left_out(pictures: &[Picture], sees: Option<bool>, sent: &Attached) -> Option<String> {
    if sees == Some(false) {
        return None;
    }
    let names = |gone: bool| {
        let out = pictures.iter().filter(|p| p.url.is_empty() == gone && !sent.images.contains(&p.url));
        out.map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
    };
    let mut said = Vec::new();
    let (past, gone) = (names(false), names(true));
    if !past.is_empty() {
        said.push(format!(
            "The model is not shown {past}: a message carries {MOST} pictures at most, of {} MB together.",
            MOST_TOGETHER >> 20
        ));
    }
    if !gone.is_empty() {
        said.push(format!("The model is not shown {gone}: it is no longer kept here. Attach it again to show it."));
    }
    (!said.is_empty()).then(|| said.join(" "))
}

/// The pictures taken out of what the model reads, once it refused them: each is named as refused where it stood.
/// Whether there were any.
pub(crate) fn drop_refused(history: &mut [ca_llm::Message]) -> bool {
    let mut any = false;
    for m in history.iter_mut().filter(|m| !m.images.is_empty()) {
        m.images.clear();
        any = true;
        if m.content.contains(SHOWN) {
            m.content = m.content.replace(SHOWN, REFUSED);
        } else {
            m.content.push_str(&format!("\n{REFUSED}"));
        }
    }
    any
}

/// The conversation as a model that does not see is sent it: each picture named as unseen where it stood. What is kept
/// stays as it is, so that a model that sees is shown them again.
pub(crate) fn unseen(history: &[ca_llm::Message]) -> Cow<'_, [ca_llm::Message]> {
    if history.iter().all(|m| m.images.is_empty()) {
        return Cow::Borrowed(history);
    }
    let mut history = history.to_vec();
    for m in history.iter_mut().filter(|m| !m.images.is_empty()) {
        m.images.clear();
        if m.content.contains(SHOWN) {
            m.content = m.content.replace(SHOWN, UNSEEN);
        } else if !m.content.contains(UNSEEN) {
            m.content.push_str(&format!("\n{UNSEEN}"));
        }
    }
    Cow::Owned(history)
}

/// A message's words for a provider's app, which is not given its pictures.
pub(crate) fn not_given(text: &str) -> String {
    text.replace(SHOWN, NOT_GIVEN)
}

/// Whether two texts are one message, whatever each says of its pictures: shown, refused since, or gone.
pub(crate) fn same_message(a: &str, b: &str) -> bool {
    let bare = |t: &str| {
        let t = t.replace(&format!("\n{REFUSED}"), "");
        [SHOWN, REFUSED, GONE].iter().fold(t, |t, said| t.replace(said, ""))
    };
    a == b || bare(a) == bare(b)
}

/// A message's words where its pictures do not go with them (a summary's, a fresh start's).
pub(crate) fn words_alone(text: &str) -> String {
    text.replace(SHOWN, GONE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Mode, Policy, Rules};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nbytes";

    fn picture(name: &str) -> Picture {
        Picture::of(name, PNG).expect("small").expect("a picture")
    }

    #[test]
    fn a_picture_is_shown_unless_its_model_is_said_not_to_see_and_named_either_way() {
        let p = picture("a \"b\".png");
        for sees in [Some(true), None] {
            let a = attached(std::slice::from_ref(&p), sees, &[]);
            assert_eq!(a.images, std::slice::from_ref(&p.url));
            assert!(a.section.starts_with(MARKER) && a.section.ends_with(END), "{}", a.section);
            assert!(a.section.contains("name=\"a _b_.png\" kind=\"image\" type=\"image/png\">(the picture is shown"));
        }
        let blind = attached(&[p], Some(false), &[]);
        assert!(blind.images.is_empty() && blind.section.contains(UNSEEN));
        assert_eq!(attached(&[], None, &[]), Attached::default());
    }

    #[test]
    fn a_message_holds_so_many_pictures_and_so_many_bytes() {
        let many = vec![picture("a.png"); MOST + 1];
        let a = attached(&many, None, &[]);
        assert_eq!(a.images.len(), MOST);
        assert!(a.section.contains("(a picture not shown: a message carries 10 at most, of 20 MB together)"));
        assert_eq!(attached(&many, None, &["x".into(), "y".into()]).images.len(), MOST - 2);
        assert_eq!(left_out(&many[..MOST], None, &a), None);
        let large = Picture { size: 9 << 20, ..picture("b.png") };
        assert_eq!(attached(&[large.clone(), large.clone(), large], None, &[]).images.len(), 2);
    }

    #[test]
    fn the_person_is_told_which_pictures_do_not_go() {
        let of = |name: &str, url: &str| Picture { url: url.into(), size: 9 << 20, ..picture(name) };
        let all = [of("a.png", "data:a"), of("b.png", "data:b"), of("c.png", "data:c"), of("d.png", "")];
        let said = left_out(&all, None, &attached(&all, None, &[])).expect("said");
        assert!(said.contains("not shown c.png: a message carries 10 pictures at most, of 20 MB together"), "{said}");
        assert!(said.contains("not shown d.png: it is no longer kept here"), "{said}");
        // A model that does not see is told of in words of its own.
        assert_eq!(left_out(&all, Some(false), &attached(&all, Some(false), &[])), None);
    }

    #[test]
    fn a_file_named_as_secrets_are_is_read_where_a_rule_or_the_mode_lets_read_file() {
        let no_asking = |mode, rules: serde_json::Value| {
            no_reading(".env", ".env", &Policy::new(mode, Rules::from_setting(&rules)))
        };
        assert_eq!(no_asking(Mode::Ask, serde_json::json!({})).as_deref(), Some("it may hold secrets"));
        assert_eq!(no_asking(Mode::Ask, serde_json::json!({"allow": ["read_file(.env)"]})), None);
        assert_eq!(no_asking(Mode::Yolo, serde_json::json!({})), None);
        assert!(no_asking(Mode::Yolo, serde_json::json!({"deny": ["read_file(.env)"]})).is_some());
    }

    #[test]
    fn a_picture_too_large_says_its_size_and_a_file_that_is_none_is_not_one() {
        let d = tempfile::tempdir().expect("temp");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let policy = Policy::new(Mode::Ask, Rules::default());
        let mut big = PNG.to_vec();
        big.resize(MOST_BYTES as usize + (1 << 20), 0);
        std::fs::write(d.path().join("big.png"), &big).expect("write");
        std::fs::write(d.path().join("words.png"), "not a picture").expect("write");
        std::fs::write(d.path().join("shot"), PNG).expect("write");
        assert_eq!(at("big.png", &ws, &policy), Err("big.png is 6.0 MB: a picture may hold 5 MB.".into()));
        assert_eq!(at("words.png", &ws, &policy), Ok(None));
        let shot = at("shot", &ws, &policy).expect("read").expect("a picture, whatever its name");
        assert_eq!((shot.kind.as_str(), shot.name.as_str(), shot.size), ("image/png", "shot", PNG.len() as u64));
    }

    #[test]
    fn a_picture_is_held_to_what_read_file_may_read() {
        let d = tempfile::tempdir().expect("temp");
        let out = tempfile::tempdir().expect("temp");
        std::fs::create_dir(d.path().join("private")).expect("mkdir");
        std::fs::write(d.path().join("private/a.png"), PNG).expect("write");
        std::fs::write(out.path().join("b.png"), PNG).expect("write");
        let ws = ca_workspace::Workspace::open(d.path(), &[]).expect("ws");
        let rules = Rules::from_setting(&serde_json::json!({"deny": ["read_file(private/*)"]}));
        let policy = Policy::new(Mode::Yolo, rules);
        let why = at("private/a.png", &ws, &policy).expect_err("a rule refuses it");
        assert!(why.starts_with("private/a.png: a kept rule refuses it"), "{why}");
        // Another way to write the same path is the same file.
        assert!(at("./private/a.png", &ws, &policy).is_err());
        let outside = out.path().join("b.png");
        assert!(at(&outside.to_string_lossy(), &ws, &policy).expect_err("outside").contains("outside the folders"));
    }

    #[test]
    fn a_model_that_does_not_see_reads_of_the_pictures_and_what_is_kept_has_them_still() {
        let mut m = ca_llm::Message::user(format!("look{}", attached(&[picture("a.png")], None, &[]).section));
        m.images = vec!["data:image/png;base64,AA".into()];
        let mut bare = ca_llm::Message::tool("c1", "a screenshot");
        bare.images = vec!["data:image/png;base64,BB".into()];
        let history = vec![bare, m, ca_llm::Message::user("words")];
        let sent = unseen(&history);
        assert!(sent.iter().all(|m| m.images.is_empty()));
        assert!(sent[0].content.ends_with(UNSEEN) && sent[1].content.contains(UNSEEN));
        assert!(!sent[1].content.contains(SHOWN));
        assert_eq!(sent[2].content, "words");
        assert!(history[0].images.len() == 1 && history[1].content.contains(SHOWN));
        assert_eq!(unseen(&sent)[0].content, sent[0].content, "said once");
    }

    #[test]
    fn refused_pictures_leave_the_history_and_say_so_where_they_stood() {
        let mut m = ca_llm::Message::user(format!("look{}", attached(&[picture("a.png")], None, &[]).section));
        m.images = vec!["data:image/png;base64,AA".into()];
        let mut bare = ca_llm::Message::user("older");
        bare.images = vec!["data:image/png;base64,BB".into()];
        let mut history = vec![bare, m];
        assert!(drop_refused(&mut history));
        assert!(history.iter().all(|m| m.images.is_empty() && m.content.contains(REFUSED)));
        assert!(!history[1].content.contains(SHOWN));
        assert!(!drop_refused(&mut history), "once");
    }
}
