//! The mentions of a message that are more than a file's text: a picture (`@shot.png`), shown to the model with the
//! message; `@sym:NAME`, a function or a type by its name in the code index, sent with its path and lines (several of
//! one name: where each is); and `@https://…`, a page read as `web_fetch` reads one, under the same rules.
//!
//! What cannot be sent stays as typed and the person is told why. A file whose name begins so is still that file:
//! [`crate::mentions`] has the first word.

use std::time::Duration;

use ca_tools::code_index::{CodeIndex, Sym, tools as symbols};
use ca_tools::{Kind, web};
use ca_workspace::Workspace;
use serde_json::json;

use crate::mentions::{numbered, raw};
use crate::pictures::{self, Picture};
use crate::policy::{Decision, Policy};
use crate::turn::{Agent, Attached, Events};

/// The most pages one message reads, and how long all of them may take together.
const MOST_PAGES: usize = 3;
const PAGES_TIME: Duration = Duration::from_secs(20);
/// How long the code index is brought up to date for a mention: a folder never read before may take longer, and what
/// was read of it answers.
const INDEX_TIME: Duration = Duration::from_secs(5);
/// The most places listed for a name declared in several.
const MOST_PLACES: usize = 20;

/// What a message's mentions name beside files and folders of text.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    pub pictures: Vec<Picture>,
    /// Each symbol as the model reads it, with the name of what was sent (`src/a.rs:12-30`; none for a list).
    pub symbols: Vec<(Option<String>, String)>,
    /// The addresses, not read yet.
    pub pages: Vec<String>,
    /// What was not sent, and why.
    pub notes: Vec<String>,
}

impl Found {
    /// What was found of files here, each as a chip names it.
    pub fn labels(&self) -> Vec<String> {
        let shown = self.pictures.iter().map(|p| p.name.clone());
        shown.chain(self.symbols.iter().filter_map(|(label, _)| label.clone())).collect()
    }
}

/// Whether a message may hold one of these mentions: looked at before anything is read.
pub fn any(text: &str) -> bool {
    text.contains('@') && !raw(text).is_empty()
}

fn page_of(raw: &str) -> Option<&str> {
    let scheme = raw.split_once("://")?.0;
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http")).then_some(raw)
}

/// The mentions of `from` that are not files of text. A symbol is given `file_chars` characters at most. It reads the
/// disk, and may bring the code index up to date.
pub fn look(from: &str, ws: &Workspace, policy: &Policy, index: Option<&CodeIndex>, file_chars: usize) -> Found {
    let mut found = Found::default();
    let mut seen = std::collections::HashSet::new();
    let mut synced = false;
    for raw in raw(from) {
        if !seen.insert(raw.clone()) || ws.resolve(&raw).is_ok_and(|p| p.is_dir()) {
            continue;
        }
        let is_file = ws.resolve(&raw).is_ok_and(|p| p.is_file());
        if !is_file && let Some(url) = page_of(&raw) {
            found.pages.push(url.to_string());
        } else if !is_file && let Some(name) = raw.strip_prefix("sym:") {
            if name.is_empty() {
                continue;
            }
            match index {
                Some(ix) if !ix.is_off() => {
                    if !std::mem::replace(&mut synced, true) {
                        ix.sync(Some(INDEX_TIME));
                    }
                    match symbol(name, ix, ws, policy, file_chars) {
                        Ok(s) => found.symbols.push(s),
                        Err(why) => found.notes.push(why),
                    }
                }
                _ => found.notes.push(format!("@{raw} was sent as typed: the code index is off.")),
            }
        } else if is_file {
            match pictures::at(&raw, ws, policy) {
                Ok(Some(p)) => {
                    if !found.pictures.iter().any(|had| had.id == p.id) {
                        found.pictures.push(p);
                    }
                }
                Ok(None) => {}
                Err(why) => found.notes.push(format!("@{raw} was sent as typed. {why}")),
            }
        }
    }
    found
}

/// The kinds a name is looked for first: with a function and a field of one name, it is the function.
fn is_code(s: &Sym) -> bool {
    matches!(s.kind, "function" | "method" | "class" | "struct" | "enum" | "interface" | "type")
}

/// A symbol as the model reads it: its lines, or its places when there are several of the name.
fn symbol(
    name: &str,
    ix: &CodeIndex,
    ws: &Workspace,
    policy: &Policy,
    file_chars: usize,
) -> Result<(Option<String>, String), String> {
    let mut all = ix.with(|files| symbols::definitions(files, name));
    if all.iter().any(|(_, s)| is_code(s)) {
        all.retain(|(_, s)| is_code(s));
    } else {
        all.retain(|(_, s)| s.kind != "heading");
    }
    // A path as read_file takes it: the index names files from the project's root, the tools from where they work.
    let place = |rel: &str| ws.resolve(&ix.root().join(rel).to_string_lossy()).ok();
    let typed: String = name.chars().filter(|c| !matches!(c, '"' | '<' | '>')).collect();
    match all.as_slice() {
        [] => {
            let more = if ix.state().whole { "" } else { " (the index has not read the whole folder yet)" };
            Err(format!("@sym:{name} was sent as typed: the code index has no such function or type{more}."))
        }
        [(rel, s)] => {
            let unread = |why: &str| format!("@sym:{name} was sent as typed: {rel} {why}.");
            let real = place(rel).ok_or_else(|| unread("is outside the folders the tools may use"))?;
            let shown = ws.display(&real);
            if let Some(why) = pictures::no_reading(rel, &shown, policy) {
                return Err(unread(&format!("is not read ({why})")));
            }
            let bytes = std::fs::read(&real).map_err(|e| unread(&format!("could not be read ({e})")))?;
            let (body, _) = ca_tools::text::decode(&bytes).map_err(|_| unread("is not text"))?;
            let lines: Vec<&str> = body.lines().collect();
            // The index ends a declaration where the next begins: the empty lines between are not its own.
            let mut end = s.end.max(s.line).min(lines.len());
            if end < s.line {
                return Err(unread("changed since the index read it"));
            }
            while end > s.line && lines[end - 1].trim().is_empty() {
                end -= 1;
            }
            let (text, _) = numbered(&lines, s.line, end, file_chars);
            let range = if end > s.line { format!("{}-{end}", s.line) } else { s.line.to_string() };
            let piece = format!("<symbol name=\"{typed}\" path=\"{shown}\" lines=\"{range}\">\n{text}</symbol>");
            Ok((Some(format!("{shown}:{range}")), piece))
        }
        several => {
            let mut rows: Vec<String> = several
                .iter()
                .take(MOST_PLACES)
                .map(|(rel, s)| {
                    let shown = place(rel).map_or_else(|| rel.clone(), |real| ws.display(&real));
                    // A file a rule keeps says where, not what its line holds.
                    match pictures::no_reading(rel, &shown, policy) {
                        Some(_) => format!("{shown}:{}", s.line),
                        None => symbols::line_of(&shown, s),
                    }
                })
                .collect();
            if several.len() > MOST_PLACES {
                rows.push(format!("… and {} more", several.len() - MOST_PLACES));
            }
            let piece = format!(
                "<symbol name=\"{typed}\">\n{} are named so; read_file reads the one you need:\n{}\n</symbol>",
                several.len(),
                rows.join("\n")
            );
            Ok((None, piece))
        }
    }
}

impl Agent {
    /// What the mentions in `from` send beside files of text, after the message's words: `room` is what is left of the
    /// message's share of the window, `file_chars` the most one of them takes, `had` the pictures it holds already. A
    /// question asked again holds in its `text` what they sent the first time: that is not sent twice. With it, the files
    /// the symbols are of.
    pub(crate) async fn mention_extras(
        &mut self,
        from: &str,
        text: &str,
        (file_chars, mut room): (usize, usize),
        had: &[String],
        events: &mut dyn Events,
    ) -> (String, Attached, Vec<std::path::PathBuf>) {
        if !any(from) {
            return Default::default();
        }
        let (words, ws, policy, index) =
            (from.to_string(), self.ctx.workspace.clone(), self.policy.clone(), self.ctx.index.clone());
        let looked = tokio::task::spawn_blocking(move || look(&words, &ws, &policy, index.as_deref(), file_chars));
        let mut found = looked.await.unwrap_or_default();
        found.pictures.retain(|p| !had.contains(&p.url));
        found.symbols.retain(|(_, piece)| !text.contains(piece.as_str()));
        found.pages.retain(|url| !text.contains(&page_mark(url)));
        // A goal's words come again with each of its turns: what the model still has of them is not sent again.
        if self.by_itself {
            let theirs = || self.history.iter().filter(|m| m.role == ca_llm::Role::User);
            found.pictures.retain(|p| !theirs().any(|m| m.images.contains(&p.url)));
            found.pages.retain(|url| !theirs().any(|m| m.content.contains(&page_mark(url))));
        }
        for n in &found.notes {
            events.notice(n);
        }
        let mut out = String::new();
        let mut add = |piece: &str, what: &str, events: &mut dyn Events| {
            if piece.len() > room {
                events.notice(&format!("@{what} was sent as typed: the message's files are past their share."));
                return;
            }
            room -= piece.len();
            out.push_str("\n\n");
            out.push_str(piece);
        };
        let of = |(label, _): &(Option<String>, String)| {
            self.ctx.workspace.resolve(label.as_deref()?.rsplit_once(':')?.0).ok()
        };
        let files = found.symbols.iter().filter_map(of).collect();
        for (label, piece) in &found.symbols {
            add(piece, label.as_deref().unwrap_or("sym"), events);
        }
        for (url, page, hooks) in self.pages(&found.pages, events).await {
            match fitted(&url, &page, &hooks, file_chars) {
                Some(page) => add(&page, &url, events),
                None => events.notice(&format!("@{url} was sent as typed: the window has no room for the page.")),
            }
        }
        let sees = self.gateway.sees_pictures(&self.model);
        if !found.pictures.is_empty() && sees == Some(false) {
            let names: Vec<&str> = found.pictures.iter().map(|p| p.name.as_str()).collect();
            events.notice(&blind(&self.model, &names.join(", ")));
        }
        let sent = pictures::attached(&found.pictures, sees, had);
        if let Some(said) = pictures::left_out(&found.pictures, sees, &sent) {
            events.notice(&said);
        }
        (out, sent, files)
    }

    /// The pages of these addresses that could be read, each as `web_fetch` gives it, with what the hooks said of it.
    async fn pages(&mut self, urls: &[String], events: &mut dyn Events) -> Vec<(String, String, String)> {
        let mut reads = Vec::new();
        for (n, url) in urls.iter().enumerate() {
            if n >= MOST_PAGES {
                events.notice(&format!("@{url} was sent as typed: a message reads {MOST_PAGES} pages at most."));
                continue;
            }
            match self.page_allowed(url, events).await {
                Ok((tool, args)) => {
                    let (url, ctx) = (url.clone(), self.ctx.clone());
                    reads.push(async move {
                        let o = tokio::time::timeout(PAGES_TIME, tool.run(args.clone(), &ctx)).await;
                        (url, args, o)
                    });
                }
                Err(why) => events.notice(&format!("@{url} was sent as typed: {why}")),
            }
        }
        let mut out = Vec::new();
        for (url, args, o) in futures_util::future::join_all(reads).await {
            match o {
                Ok(o) if !o.is_error => {
                    self.policy.outside_text();
                    let words = self.post_tool(web::NAME, &args, &o, events).await;
                    out.push((url, o.text, words));
                }
                // The first line says what went wrong: what follows is the page's own.
                Ok(o) => {
                    let why: String = o.text.lines().take(2).collect::<Vec<_>>().join(" ").chars().take(300).collect();
                    events.notice(&format!("@{url} was sent as typed: it could not be read. {why}"));
                }
                Err(_) => events
                    .notice(&format!("@{url} was sent as typed: it gave no page within {} s.", PAGES_TIME.as_secs())),
            }
        }
        out
    }

    /// The reader for an address and its arguments, where the rules, the mode and the hooks let `web_fetch` read it
    /// unasked; the words of why not.
    async fn page_allowed(
        &mut self,
        url: &str,
        events: &mut dyn Events,
    ) -> Result<(std::sync::Arc<dyn ca_tools::Tool>, serde_json::Value), String> {
        let offered = self.tools.iter().chain(&self.deferred).any(|t| web::is_fetch(&t.def().name));
        let Some(web::Reader(tool)) = self.ctx.pages.clone().filter(|_| offered) else {
            return Err("web_fetch is off here.".into());
        };
        let args = json!({"url": url});
        let host = tool.subject(&args);
        let asks = || {
            format!(
                "web_fetch asks before it reads {host}; a rule web_fetch(domain:{host}) under permissions.allow lets it read there."
            )
        };
        match self.policy.decide(web::NAME, Kind::Shell, &host) {
            Decision::Run => {}
            Decision::Ask => return Err(asks()),
            Decision::Refuse(why) => return Err(format!("{why}.")),
        }
        let hooks = self.hooks.clone();
        let said = Agent::pre_tool(&hooks, web::NAME, &args, events).await;
        if let Some(why) = said.block {
            return Err(format!("a hook blocked it: {why}"));
        }
        if said.updated_input.is_some() || said.permission.as_deref().is_some_and(|p| p != "allow") {
            return Err(asks());
        }
        Ok((tool, args))
    }
}

/// The line before a page named in a message, by which a later turn of the same words knows that it has it.
fn page_mark(url: &str) -> String {
    format!("(The page @{url} of the message:)\n")
}

/// A page as its message sends it, within `most` characters: what the hooks said of it stays whole after its end mark,
/// and the page's text alone is cut.
fn fitted(url: &str, page: &str, hooks: &str, most: usize) -> Option<String> {
    let mark = page_mark(url);
    let page = web::within(page, most.checked_sub(mark.len() + hooks.len())?)?;
    Some(format!("{mark}{page}{hooks}"))
}

/// What the person is told when the model's list says it does not see the pictures of their message.
pub fn blind(model: &str, names: &str) -> String {
    format!("{model} does not see pictures, as its list says: it is given the name only ({names}).")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::{Mode, Rules};

    fn folder() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().expect("temp");
        std::fs::create_dir_all(d.path().join("src")).expect("mkdir");
        std::fs::write(
            d.path().join("src/car.rs"),
            "pub struct Car {\n    go: bool,\n}\n\nimpl Car {\n    pub fn go(&self) -> bool {\n        true\n    }\n}\n\npub fn park() {}\n",
        )
        .expect("write");
        std::fs::write(d.path().join("src/bus.rs"), "pub fn park() {\n    stop();\n}\n").expect("write");
        let ws = Workspace::open(d.path(), &[]).expect("ws");
        (d, ws)
    }

    fn look_at(from: &str, ws: &Workspace, rules: serde_json::Value) -> Found {
        let ix = CodeIndex::new(ws.root(), None);
        look(from, ws, &Policy::new(Mode::Ask, Rules::from_setting(&rules)), Some(&ix), 8_000)
    }

    #[test]
    fn a_symbol_is_sent_with_its_path_and_lines_and_several_of_a_name_as_a_list() {
        let (_d, ws) = folder();
        let f = look_at("what does @sym:Car.go do?", &ws, json!({}));
        assert_eq!(f.labels(), ["src/car.rs:6-9"]);
        assert_eq!(
            f.symbols[0].1,
            "<symbol name=\"Car.go\" path=\"src/car.rs\" lines=\"6-9\">\n     6\t    pub fn go(&self) -> bool {\n     7\t        true\n     8\t    }\n     9\t}\n</symbol>"
        );
        let f = look_at("and @sym:park, @sym:park?", &ws, json!({}));
        assert_eq!((f.symbols.len(), f.labels().len()), (1, 0));
        let list = &f.symbols[0].1;
        assert!(list.starts_with("<symbol name=\"park\">\n2 are named so"), "{list}");
        assert!(list.contains("src/bus.rs:1-3  function park") && list.contains("src/car.rs:11"), "{list}");
    }

    #[test]
    fn a_symbol_not_there_or_in_a_file_a_rule_keeps_stays_as_typed_with_a_note() {
        let (_d, ws) = folder();
        let f = look_at("@sym:Boat and @sym: and @sym:Car", &ws, json!({"deny": ["read_file(src/car.rs)"]}));
        assert!(f.symbols.is_empty());
        assert_eq!(f.notes.len(), 2, "{:?}", f.notes);
        assert_eq!(f.notes[0], "@sym:Boat was sent as typed: the code index has no such function or type.");
        assert!(f.notes[1].contains("a kept rule refuses it"), "{:?}", f.notes);
        let off = look("@sym:Car", &ws, &Policy::new(Mode::Ask, Rules::default()), None, 8_000);
        assert_eq!(off.notes, ["@sym:Car was sent as typed: the code index is off."]);
    }

    #[test]
    fn an_address_is_taken_whole_and_what_is_no_mention_is_left() {
        let (_d, ws) = folder();
        let f = look_at(
            "@https://docs.example.com:8080/a?b=1#L3-L5. me@https://no.example @ftp://x.example @Override @src/car.rs @src",
            &ws,
            json!({}),
        );
        assert_eq!(f, Found { pages: vec!["https://docs.example.com:8080/a?b=1#L3-L5".into()], ..Default::default() });
        // An address with a parenthesis in it is typed in quotes.
        assert_eq!(look_at("@\"https://x.example/a_(b)\"", &ws, json!({})).pages, ["https://x.example/a_(b)"]);
    }

    #[test]
    fn a_page_cut_to_its_share_keeps_the_words_of_a_hook_after_its_end() {
        let page = format!(
            "[web_fetch] x\n--- begin outside content ---\n{}\n--- end outside content ---",
            "word ".repeat(2_000)
        );
        let hook = "\n(A hook of the person's adds: mind the date)";
        let sent = fitted("https://x.example", &page, hook, 2_000).expect("a part of it");
        assert!(sent.len() <= 2_000 && sent.ends_with(hook), "{sent}");
        assert_eq!(sent.matches("--- end outside content ---").count(), 1);
        assert!(sent.contains(" of 10000 characters;"), "the page's own are counted: {sent}");
        assert!(fitted("https://x.example", &page, &hook.repeat(60), 2_000).is_none());
    }

    #[test]
    fn a_picture_named_twice_goes_once() {
        let (d, ws) = folder();
        std::fs::write(d.path().join("a.png"), b"\x89PNG\r\n\x1a\nx").expect("write");
        let f = look_at("@a.png and @./a.png, not @src/car.rs", &ws, json!({}));
        assert_eq!(f.labels(), ["a.png"]);
        assert!(f.notes.is_empty());
    }
}
