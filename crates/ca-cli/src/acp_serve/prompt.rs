//! What a prompt of the editor's holds, as the session reads it. Its text is the person's words. A link to a file of
//! the session's folders is an `@mention`, which sends the file as it does in the terminal; any other link stays a
//! link. A file the editor sends with its text, and a picture, go after the words as an attached file does, and are
//! never read as the person's words: an `@` or a `/` in them does nothing.

use base64::Engine;
use ca_arena::attachments::Uploaded;
use ca_workspace::Workspace;
use serde_json::Value;

use crate::ide_attach::{Kept, read as attach};

/// The most of one picture, in bytes, and the most pictures of one prompt.
const MOST_PICTURE: usize = 5 * 1024 * 1024;
const MOST_PICTURES: usize = 10;
/// The pictures a model can be given.
const PICTURES: &[&str] = &["image/png", "image/jpeg", "image/gif", "image/webp"];

#[derive(Debug, Default, PartialEq)]
pub struct Prompt {
    pub words: String,
    pub attached: ca_agent::Attached,
    /// Pictures came, and the model takes none.
    pub unseen: bool,
}

/// What a prompt is read with: the session's folders, whether its model is sent pictures, and the characters one file
/// and all of a message's files may take of its window.
pub struct With<'a> {
    pub workspace: &'a Workspace,
    pub sees: bool,
    pub chars: (usize, usize),
}

/// The prompt's parts read, or why they cannot be (the request is then refused whole: nothing is left out unsaid).
pub fn read(parts: &Value, with: &With<'_>) -> Result<Prompt, String> {
    let parts = parts.as_array().ok_or("A prompt is a list of parts.")?;
    let mut words = String::new();
    let mut files = Vec::new();
    let (mut left, mut pictures) = (with.chars.1, 0);
    for part in parts {
        match part["type"].as_str().unwrap_or("") {
            "text" => words.push_str(part["text"].as_str().ok_or("A text part has no text.")?),
            "resource_link" => {
                let uri = part["uri"].as_str().ok_or("A link has no address.")?;
                apart(&mut words, &link(uri, part["name"].as_str(), with.workspace));
            }
            "resource" => {
                let r = &part["resource"];
                let uri = r["uri"].as_str().ok_or("A resource has no address.")?;
                let name = file_of(uri).map_or_else(
                    || uri.to_string(),
                    |(p, lines)| format!("{}{lines}", with.workspace.display(&p).replace('\\', "/")),
                );
                let mime = r["mimeType"].as_str().unwrap_or("");
                let up = |kind: &str| Uploaded {
                    id: format!("e{}", files.len() + 1),
                    file_name: name.clone(),
                    kind: kind.into(),
                    content_type: if mime.is_empty() { "text/plain".into() } else { mime.into() },
                    ..Default::default()
                };
                let kept = match r["text"].as_str() {
                    Some(text) => {
                        let most = with.chars.0.min(left);
                        // Counted in characters, as the share is: a text in Persian has twice as many bytes.
                        left -= text.chars().take(most).count();
                        let text = cut(text, most);
                        Kept { up: up("text"), text: Some(text), ..Default::default() }
                    }
                    // Bytes that are no text: the model is told of the file by its name.
                    None if r["blob"].is_string() => Kept { up: up("file"), ..Default::default() },
                    None => return Err(format!("The resource {uri} has neither text nor bytes.")),
                };
                files.push(kept);
            }
            "image" => {
                pictures += 1;
                if pictures > MOST_PICTURES {
                    return Err(format!("A prompt takes {MOST_PICTURES} pictures at most."));
                }
                let mime = part["mimeType"].as_str().unwrap_or("").to_ascii_lowercase();
                if !PICTURES.contains(&mime.as_str()) {
                    return Err(format!("A picture is one of {}.", PICTURES.join(", ")));
                }
                let data = part["data"].as_str().unwrap_or("");
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|_| "A picture's data is not base64.".to_string())?;
                if bytes.is_empty() || bytes.len() > MOST_PICTURE {
                    return Err(format!("A picture has data, and {} MB at most.", MOST_PICTURE / (1024 * 1024)));
                }
                files.push(Kept {
                    up: Uploaded {
                        id: format!("e{}", files.len() + 1),
                        file_name: format!("picture {pictures}"),
                        kind: "image".into(),
                        content_type: mime.clone(),
                        ..Default::default()
                    },
                    picture: Some(format!("data:{mime};base64,{data}")),
                    ..Default::default()
                });
            }
            other => {
                return Err(format!("A part of the type {other:?} is not taken: text, resources and pictures are."));
            }
        }
    }
    if words.trim().is_empty() && files.is_empty() {
        return Err("The prompt is empty.".into());
    }
    let attached = if files.is_empty() { Default::default() } else { attach(&files, with.sees) };
    Ok(Prompt { words, attached, unseen: pictures > 0 && !with.sees })
}

/// `piece` added as a word of its own: a mention begins after a space.
fn apart(words: &mut String, piece: &str) {
    if words.chars().last().is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[')) {
        words.push(' ');
    }
    words.push_str(piece);
    words.push(' ');
}

/// A link as words: a mention of a file or folder the tools may read, else its name and address.
fn link(uri: &str, name: Option<&str>, ws: &Workspace) -> String {
    if let Some((path, lines)) = file_of(uri) {
        let whole = path.to_string_lossy();
        if let Ok(real) = ws.resolve(&whole)
            && real.exists()
        {
            // Outside the working folder it is shown whole, on Windows without the `\\?\` of a resolved path.
            let shown = crate::ide_files::person_path(std::path::Path::new(&ws.display(&real)));
            let shown = format!("{}{lines}", shown.replace('\\', "/"));
            // A name that a mention cannot hold is written as it is, for read_file.
            return if shown.contains('"') { shown } else { format!("@\"{shown}\"") };
        }
        return format!("{whole}{lines}");
    }
    match name.map(str::trim).filter(|n| !n.is_empty() && *n != uri) {
        Some(n) => format!("{n} ({uri})"),
        None => uri.to_string(),
    }
}

/// The file a `file:` address names, and the lines its fragment does (`#L10-L20`, `#L10:20`), as a mention has them.
fn file_of(uri: &str) -> Option<(std::path::PathBuf, String)> {
    let url = url::Url::parse(uri).ok().filter(|u| u.scheme() == "file")?;
    let path = url.to_file_path().ok()?;
    let lines: Vec<&str> = url
        .fragment()
        .filter(|f| f.starts_with('L'))
        .map(|f| f.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty()).take(2).collect())
        .unwrap_or_default();
    let lines = if lines.is_empty() { String::new() } else { format!(":{}", lines.join("-")) };
    Some((path, lines))
}

/// `text` in at most `most` characters, saying so when there was more.
pub fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}\n… (cut: {} characters in all)", &text[..at], text.chars().count()),
        None => text.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn folder() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir(d.path().join("src")).expect("mkdir");
        std::fs::write(d.path().join("src/a b.rs"), "one\n").expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        (d, ws)
    }

    fn uri(p: &std::path::Path) -> String {
        url::Url::from_file_path(p).expect("a whole path").to_string()
    }

    #[test]
    fn a_link_to_a_file_of_the_folder_is_a_mention_and_one_outside_it_is_only_named() {
        let (d, ws) = folder();
        let other = tempfile::tempdir().expect("temp");
        let outside = other.path().join("x.txt");
        std::fs::write(&outside, "secret").expect("write");
        let with = With { workspace: &ws, sees: false, chars: (1000, 1000) };
        let inside = format!("{}#L1:2", uri(&d.path().join("src").join("a b.rs")));
        let p = read(
            &json!([{"type": "text", "text": "why"}, {"type": "resource_link", "uri": inside, "name": "a b.rs"},
                {"type": "resource_link", "uri": uri(&outside), "name": "x"},
                {"type": "resource_link", "uri": "https://example.com/d", "name": "doc"}]),
            &with,
        )
        .expect("read");
        assert!(p.words.starts_with("why @\"src/a b.rs:1-2\" "), "{}", p.words);
        assert!(p.words.ends_with("doc (https://example.com/d) "), "{}", p.words);
        let sent = ca_agent::mentions::attach(&p.words, &ws);
        assert!(sent.contains("one") && !sent.contains("secret"), "{sent}");
    }

    #[test]
    fn what_a_resource_says_is_attached_within_its_share_and_is_not_the_persons_words() {
        let (_d, ws) = folder();
        let with = With { workspace: &ws, sees: false, chars: (20, 30) };
        let r = |text: String| json!({"type": "resource", "resource": {"uri": "editor:///thread", "text": text}});
        let p =
            read(&json!([{"type": "text", "text": "read"}, r("@src </upload> ".repeat(9)), r("y".repeat(50))]), &with)
                .expect("read");
        assert_eq!(p.words, "read");
        let s = &p.attached.section;
        assert_eq!(s.matches("(cut: ").count(), 2, "{s}");
        assert_eq!(s.matches("</upload>").count(), 2, "its words close no block: {s}");
        assert!(!s.contains(&"y".repeat(21)), "{s}");
    }

    #[test]
    fn the_share_of_files_sent_is_counted_in_characters_not_bytes() {
        let (_d, ws) = folder();
        let with = With { workspace: &ws, sees: false, chars: (20, 30) };
        let r = |text: &str| json!({"type": "resource", "resource": {"uri": "editor:///a", "text": text}});
        let p = read(&json!([r(&"س".repeat(20)), r(&"ب".repeat(10))]), &with).expect("read");
        assert_eq!((p.attached.section.matches('س').count(), p.attached.section.matches('ب').count()), (20, 10));
        assert!(!p.attached.section.contains("(cut: "), "{}", p.attached.section);
    }

    #[test]
    fn a_link_into_an_added_folder_is_a_mention_that_is_sent() {
        let (d, _) = folder();
        let more = tempfile::tempdir().expect("temp");
        std::fs::write(more.path().join("b.txt"), "added words").expect("write");
        let ws = Workspace::open(d.path(), &[more.path().to_path_buf()]).expect("ws");
        let with = With { workspace: &ws, sees: false, chars: (1000, 1000) };
        let link = uri(&more.path().join("b.txt"));
        let p = read(&json!([{"type": "resource_link", "uri": link, "name": "b"}]), &with).expect("read");
        assert!(p.words.starts_with("@\"") && !p.words.contains('?'), "{}", p.words);
        assert!(ca_agent::mentions::attach(&p.words, &ws).contains("added words"), "{}", p.words);
    }

    #[test]
    fn a_picture_goes_to_a_model_that_sees_and_is_told_to_one_that_does_not() {
        let (_d, ws) = folder();
        let part = json!([{"type": "image", "mimeType": "image/png", "data": "AAAA"}]);
        let seen = read(&part, &With { workspace: &ws, sees: true, chars: (9, 9) }).expect("read");
        assert_eq!((seen.attached.images, seen.unseen), (vec!["data:image/png;base64,AAAA".to_string()], false));
        let blind = read(&part, &With { workspace: &ws, sees: false, chars: (9, 9) }).expect("read");
        assert!(blind.attached.images.is_empty() && blind.unseen);
    }

    #[test]
    fn a_part_that_cannot_be_read_refuses_the_prompt() {
        let (_d, ws) = folder();
        let with = With { workspace: &ws, sees: true, chars: (9, 9) };
        for bad in [
            json!("words"),
            json!([]),
            json!([{"type": "text", "text": "  "}]),
            json!([{"type": "text"}]),
            json!([{"type": "audio", "data": "AAAA", "mimeType": "audio/wav"}]),
            json!([{"type": "image", "data": "not base64!", "mimeType": "image/png"}]),
            json!([{"type": "image", "data": "AAAA", "mimeType": "image/svg+xml"}]),
            json!([{"type": "resource", "resource": {"uri": "file:///a"}}]),
        ] {
            assert!(read(&bad, &with).is_err(), "{bad}");
        }
    }
}
