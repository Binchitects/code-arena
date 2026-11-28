//! A notebook cell's outputs drawn, as VS Code's notebook draws them. Each output shows its richest form that is drawn
//! here: a picture (PNG, JPEG, GIF's first frame, SVG), Markdown, LaTeX as its text, JSON laid out, then HTML and
//! plain text. What a cell printed and an output's text have their terminal escape codes taken out and their carriage
//! returns applied (a progress bar shows its last state); past 30 lines they are cut, with a link to show them all in
//! a box that scrolls. An error shows its traceback with `ename: evalue` under it in the error colour. HTML is not
//! drawn: its text is shown (the plain text it came with, else its tags taken out) with Open in Browser, which saves
//! it as a page in the system's temporary folder and opens that.
//!
//! The kernel sets a cell's whole outputs again at each piece of output, so the outputs are a list kept by each one's
//! place and a print of its content taken from a few small parts of its texts: a picture is decoded once, off the
//! window's thread, and a stream that grows only relabels itself.

use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use base64::Engine as _;
use floem::reactive::{RwSignal, SignalGet, SignalUpdate, SignalWith, create_memo, create_rw_signal};
use floem::style::{CursorStyle, TextOverflow};
use floem::views::{Decorators, container, dyn_container, dyn_stack, empty, h_stack, label, scroll, v_stack};
use floem::{AnyView, IntoView};
use serde_json::Value;

use super::model::text_of;
use crate::media::{self, Picture};
use crate::prose::{self, Doc};
use crate::state::{Send, Ui};
use crate::widgets::MONO_FONT;

/// As many lines of an output's text as are shown before it is cut (VS Code's `notebook.output.textLineLimit`).
const LINE_LIMIT: usize = 30;
/// As many lines as are kept of a text shown whole.
const MOST_LINES: usize = 5000;
/// The height of an output's line, in the 12 px font it is drawn in.
const LINE_HEIGHT: f64 = 17.0;

/// How one output is shown: the form chosen of what it has.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// Text drawn in the editor's font; `error` draws it in the error colour.
    Text {
        text: String,
        error: bool,
    },
    Markdown(String),
    /// HTML's text, with the page itself for Open in Browser.
    Html {
        text: String,
        html: String,
    },
    /// A picture: its MIME type (its data is read from the output when it is decoded).
    Picture(&'static str),
    /// An error's traceback (without its last line when that is the head) and its `ename: evalue`.
    Error {
        trace: String,
        head: String,
    },
    Nothing,
}

/// The MIME types drawn here, the richest first.
const ORDER: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/svg+xml",
    "text/markdown",
    "text/latex",
    "application/json",
    "text/html",
    "text/plain",
];

/// The richest of an output's MIME types drawn here.
pub fn pick(data: &Value) -> Option<&'static str> {
    let d = data.as_object()?;
    ORDER.iter().copied().find(|m| d.get(*m).is_some_and(|v| !v.is_null()))
}

/// How an output is shown.
pub fn form_of(o: &Value) -> Form {
    match o["output_type"].as_str().unwrap_or("") {
        "stream" => Form::Text { text: shown_text(&text_of(&o["text"])), error: false },
        "error" => {
            let head = format!("{}: {}", o["ename"].as_str().unwrap_or(""), o["evalue"].as_str().unwrap_or(""));
            let mut lines: Vec<String> = o["traceback"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .flat_map(|l| super::strip_ansi(l).split('\n').map(str::to_string).collect::<Vec<_>>())
                .collect();
            while lines.last().is_some_and(|l| l.trim().is_empty()) {
                lines.pop();
            }
            if lines.last().is_some_and(|l| l.trim_end() == head.trim_end()) {
                lines.pop();
            }
            Form::Error { trace: lines.join("\n"), head }
        }
        "execute_result" | "display_data" => {
            let data = &o["data"];
            match pick(data) {
                Some(m) if m.starts_with("image/") => Form::Picture(m),
                Some("text/markdown") => Form::Markdown(text_of(&data["text/markdown"])),
                Some("application/json") => {
                    let v = &data["application/json"];
                    let text = match v {
                        Value::String(s) => s.clone(),
                        _ => serde_json::to_string_pretty(v).unwrap_or_default(),
                    };
                    Form::Text { text: shown_text(&text), error: false }
                }
                Some("text/html") => {
                    let html = text_of(&data["text/html"]);
                    let plain = text_of(&data["text/plain"]);
                    let text = if plain.trim().is_empty() { text_of_html(&html) } else { plain };
                    Form::Html { text: shown_text(&text), html }
                }
                Some(m) => Form::Text { text: shown_text(&text_of(&data[m])), error: false },
                None => match data.as_object().map(|d| d.keys().cloned().collect::<Vec<_>>()) {
                    Some(mimes) if !mimes.is_empty() => Form::Text {
                        text: format!(
                            "No renderer could be found for output. It has the following mimetypes: {}",
                            mimes.join(", ")
                        ),
                        error: false,
                    },
                    _ => Form::Nothing,
                },
            }
        }
        _ => Form::Nothing,
    }
}

/// A text as a terminal shows it: its first lines only (so a very long one costs little), its escape codes taken
/// out, each carriage return starting its line again, its last line break left out.
pub fn shown_text(text: &str) -> String {
    let mut out = String::new();
    for (n, line) in text.split('\n').enumerate() {
        if n == MOST_LINES {
            let more = text.split('\n').count() - MOST_LINES;
            out.push_str(&format!("… {more} more lines\n"));
            break;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        let line = line.rsplit('\r').next().unwrap_or(line);
        if line.contains('\u{1b}') {
            out.push_str(&super::strip_ansi(line));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out.trim_end_matches('\n').to_string()
}

/// A text cut to its first `limit` lines, with how many were left out.
pub fn clipped(text: &str, limit: usize) -> (String, usize) {
    let mut lines = text.split('\n');
    let kept: Vec<&str> = lines.by_ref().take(limit).collect();
    (kept.join("\n"), lines.count())
}

/// The text of a page: its tags and its style and script left out, its entities read, a line for each block.
pub fn text_of_html(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find('>').map_or(rest.len(), |e| e + 1);
        let tag = rest[1..end.saturating_sub(1).max(1)].trim().to_ascii_lowercase();
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        rest = &rest[end..];
        if !tag.starts_with('/') && (name == "style" || name == "script") {
            let close = format!("</{name}");
            let lower = rest.to_ascii_lowercase();
            let at = lower.find(&close).unwrap_or(rest.len());
            rest = &rest[at..];
            continue;
        }
        match name.as_str() {
            "br" | "p" | "div" | "tr" | "li" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "table" | "thead"
            | "tbody" | "pre" => {
                if !out.ends_with('\n') && !out.is_empty() {
                    out.push('\n');
                }
            }
            "td" | "th" if !tag.starts_with('/') && !out.ends_with('\n') && !out.is_empty() => out.push('\t'),
            _ => {}
        }
    }
    out.push_str(rest);
    let read = out
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&");
    read.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

/// What an output is kept by between two settings of the outputs: a stream by its name only (its text grows in
/// place), any other by a print of its content taken from a few small parts of each text.
pub fn key_of(o: &Value) -> String {
    if o["output_type"] == "stream" {
        return format!("stream:{}", o["name"].as_str().unwrap_or(""));
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    print(o, &mut h);
    format!("{}:{:x}", o["output_type"].as_str().unwrap_or(""), h.finish())
}

fn print(v: &Value, h: &mut impl Hasher) {
    const PART: usize = 64;
    match v {
        Value::String(s) => {
            let b = s.as_bytes();
            b.len().hash(h);
            b[..b.len().min(PART)].hash(h);
            let mid = b.len() / 2;
            b[mid.saturating_sub(PART / 2)..(mid + PART / 2).min(b.len())].hash(h);
            b[b.len().saturating_sub(PART)..].hash(h);
        }
        Value::Array(a) => {
            a.len().hash(h);
            a.iter().for_each(|v| print(v, h));
        }
        Value::Object(o) => {
            for (k, v) in o {
                k.hash(h);
                print(v, h);
            }
        }
        other => other.to_string().hash(h),
    }
}

/// The name of the page an HTML output is saved as: by its content, so the same output opens the same page.
pub fn page_name(html: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    html.hash(&mut h);
    format!("output-{:016x}.html", h.finish())
}

/// The page an HTML output is saved as.
pub fn page_of(html: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<title>Notebook output</title>\n</head>\n<body>\n{html}\n</body>\n</html>\n"
    )
}

/// An HTML output saved as a page in the system's temporary folder (off the window's thread) and opened.
fn open_in_browser(html: String) {
    std::thread::spawn(move || {
        let dir = std::env::temp_dir().join("code-arena-notebook-outputs");
        let file = dir.join(page_name(&html));
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&file, page_of(&html)).is_ok() {
            crate::citations::browse(&file.to_string_lossy());
        }
    });
}

/// What it adds to the window's registries, once at start.
pub fn register(_ui: Ui, _send: &Send) {
    super::set_outputs_view(Rc::new(view));
}

/// The session's messages that are this part's, taken in; true takes one away from the parts after it.
pub fn take(_ui: Ui, _m: &Value, _send: &Send) -> bool {
    false
}

/// A cell's outputs, one under another.
fn view(ui: Ui, send: &Send, path: &str, outputs: RwSignal<Arc<Vec<Value>>>) -> AnyView {
    let keys =
        create_memo(move |_| outputs.with(|o| o.iter().enumerate().map(|(i, o)| (i, key_of(o))).collect::<Vec<_>>()));
    let (send, folder) = (send.clone(), super::folder_of(path).to_string());
    dyn_stack(move || keys.get(), |k| k.clone(), move |(i, _)| output(ui, &send, &folder, outputs, i))
        .style(|s| s.flex_col().width_full().min_width(0.0))
        .into_any()
}

/// The output at place `i` of a cell's outputs.
fn output(ui: Ui, send: &Send, folder: &str, outputs: RwSignal<Arc<Vec<Value>>>, i: usize) -> AnyView {
    let t = ui.colors;
    let is_stream = outputs.with_untracked(|o| o.get(i).is_some_and(|o| o["output_type"] == "stream"));
    let shown = if is_stream {
        let text = create_memo(move |_| {
            outputs.with(|o| o.get(i).map(|o| shown_text(&text_of(&o["text"]))).unwrap_or_default())
        });
        text_view(ui, move || text.get(), false)
    } else {
        let o = outputs.with_untracked(|o| o.get(i).cloned()).unwrap_or(Value::Null);
        match form_of(&o) {
            Form::Text { text, error } => text_view(ui, move || text.clone(), error),
            Form::Markdown(text) => markdown(ui, send, folder, text),
            Form::Html { text, html } => {
                let open = crate::prose::bar_action(
                    ui,
                    "link-external",
                    || "Open in Browser".into(),
                    move || open_in_browser(html.clone()),
                );
                let bar = h_stack((
                    label(|| "HTML output is shown as its text.")
                        .style(move |s| s.font_size(12.0).color(t.get().desc).flex_grow(1.0_f32)),
                    open,
                ))
                .style(|s| s.width_full().items_center().gap(6.0).padding_horiz(10.0));
                v_stack((bar, text_view(ui, move || text.clone(), false))).style(|s| s.width_full()).into_any()
            }
            Form::Picture(mime) => picture(ui, &o, mime),
            Form::Error { trace, head } => {
                let trace_view = if trace.is_empty() {
                    empty().style(|s| s.hide()).into_any()
                } else {
                    text_view(ui, move || trace.clone(), false)
                };
                let head_view = label(move || head.clone()).style(move |s| {
                    s.width_full()
                        .min_width(0.0)
                        .padding_horiz(10.0)
                        .padding_bottom(4.0)
                        .font_family(MONO_FONT.clone())
                        .font_size(12.0)
                        .font_bold()
                        .text_overflow(TextOverflow::Wrap)
                        .color(t.get().error)
                });
                v_stack((trace_view, head_view)).style(|s| s.width_full().min_width(0.0)).into_any()
            }
            Form::Nothing => empty().style(|s| s.hide()).into_any(),
        }
    };
    container(shown).style(|s| s.width_full().min_width(0.0)).into_any()
}

/// An output's text in the editor's font: its first 30 lines, with a link that shows it all in a box that scrolls.
fn text_view(ui: Ui, text: impl Fn() -> String + 'static, error: bool) -> AnyView {
    let t = ui.colors;
    let whole = create_rw_signal(false);
    let text = Rc::new(text);
    let cut = {
        let text = text.clone();
        create_memo(move |_| clipped(&text(), LINE_LIMIT))
    };
    let full = create_memo(move |_| text());
    let lines = move |s: floem::style::Style| {
        let c = t.get();
        s.width_full()
            .min_width(0.0)
            .font_family(MONO_FONT.clone())
            .font_size(12.0)
            .line_height(LINE_HEIGHT as f32 / 12.0)
            .text_overflow(TextOverflow::Wrap)
            .color(if error { c.error } else { c.editor_fg })
    };
    let showing = create_memo(move |_| whole.get() && cut.with(|(_, more)| *more > 0));
    let body = dyn_container(
        move || showing.get(),
        move |all| {
            if all {
                scroll(label(move || full.get()).style(lines))
                    .style(|s| s.width_full().max_height(LINE_LIMIT as f64 * LINE_HEIGHT))
                    .into_any()
            } else {
                label(move || cut.with(|(t, _)| t.clone())).style(lines).into_any()
            }
        },
    );
    let note = label(|| "Output is truncated. View as a scrollable element.")
        .on_click_stop(move |_| whole.set(true))
        .style(move |s| {
            let more = cut.with(|(_, more)| *more);
            s.font_size(12.0)
                .padding_top(2.0)
                .cursor(CursorStyle::Pointer)
                .color(t.get().link)
                .apply_if(more == 0 || whole.get(), |s| s.hide())
        });
    let empty_text = create_memo(move |_| full.with(|t| t.is_empty()));
    v_stack((body, note))
        .style(move |s| {
            s.width_full().min_width(0.0).padding_horiz(10.0).padding_vert(4.0).apply_if(empty_text.get(), |s| s.hide())
        })
        .into_any()
}

/// A Markdown output, drawn as a Markdown cell is.
fn markdown(ui: Ui, send: &Send, folder: &str, text: String) -> AnyView {
    let t = ui.colors;
    let blocks = create_memo(move |_| crate::markdown::parse(&text).into_iter().map(Rc::new).collect::<Vec<_>>());
    let (folder, to) = (folder.to_string(), send.clone());
    let doc = Doc {
        target: Box::new(move |href| crate::md_preview::target(&folder, href)),
        follow: Box::new(move |link| super::follow(ui, &to, link)),
        picture: Box::new(move |_src, alt| {
            let alt = alt.to_string();
            label(move || alt.clone()).style(move |s| s.color(t.get().desc)).into_any()
        }),
        placed: Box::new(|_, _| {}),
    };
    container(prose::document(ui, blocks, doc).style(|s| s.width_full()))
        .style(|s| s.width_full().min_width(0.0).padding_horiz(10.0).padding_vert(4.0))
        .into_any()
}

/// A picture's bytes: an SVG's text as it is, any other's base64 read (saved notebooks break it into lines).
pub fn picture_bytes(data: &Value, mime: &str) -> Result<Vec<u8>, String> {
    let text = text_of(data);
    if mime == "image/svg+xml" {
        return Ok(text.into_bytes());
    }
    let clean: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(clean).map_err(|e| e.to_string())
}

/// The file ending that tells `media::decode` how to read a picture of this MIME type.
fn ending(mime: &str) -> &'static str {
    match mime {
        "image/svg+xml" => "output.svg",
        "image/gif" => "output.gif",
        "image/jpeg" => "output.jpg",
        _ => "output.png",
    }
}

/// What a picture output shows: its picture once decoded (again for another theme, whose checkerboard it is laid
/// on), or why it could not be.
#[derive(Clone)]
enum Shown {
    Decoding,
    Picture(Rc<Picture>),
    Cannot(String),
}

/// A picture output, decoded off the window's thread and drawn at its own size (or its metadata's), made smaller
/// to fit the cell's width.
fn picture(ui: Ui, o: &Value, mime: &'static str) -> AnyView {
    let t = ui.colors;
    let data = o["data"][mime].clone();
    let meta = &o["metadata"][mime];
    let size = (meta["width"].as_f64(), meta["height"].as_f64());
    let theme = create_memo(move |_| t.with(|c| (c.dark, c.editor_bg)));
    dyn_container(
        move || theme.get(),
        move |_| {
            let shown = create_rw_signal(Shown::Decoding);
            let checker = media::checker(ui);
            let dark = ui.colors.with_untracked(|c| c.dark);
            let data = data.clone();
            let done = floem::ext_event::create_ext_action(
                ui.scope,
                move |made: Result<(media::Decoded, Vec<u8>), String>| {
                    shown.set(match made {
                        Ok((d, hash)) => Shown::Picture(Rc::new(Picture::of(d, 0, hash))),
                        Err(e) => Shown::Cannot(format!("The picture could not be shown: {e}")),
                    });
                },
            );
            std::thread::spawn(move || {
                let made = picture_bytes(&data, mime).and_then(|bytes| {
                    let mut h = std::collections::hash_map::DefaultHasher::new();
                    bytes.hash(&mut h);
                    let hash = format!("notebook-output\0{:x}\0{dark}", h.finish()).into_bytes();
                    media::decode(&bytes, ending(mime), checker).map(|d| (d, hash))
                });
                done(made);
            });
            dyn_container(
                move || shown.get(),
                move |s| match s {
                    Shown::Decoding => empty().style(|s| s.height(LINE_HEIGHT)).into_any(),
                    Shown::Cannot(e) => label(move || e.clone())
                        .style(move |s| s.padding_horiz(10.0).font_size(12.0).color(t.get().error))
                        .into_any(),
                    Shown::Picture(p) => {
                        let w = size.0.unwrap_or(f64::from(p.width)).max(1.0);
                        let h = size.1.unwrap_or(f64::from(p.height) * w / f64::from(p.width).max(1.0)).max(1.0);
                        container(
                            media::drawn(p, false)
                                .style(move |s| s.width_full().max_width(w).aspect_ratio((w / h) as f32)),
                        )
                        .style(|s| s.width_full().min_width(0.0).padding_horiz(10.0).padding_vert(4.0))
                        .into_any()
                    }
                },
            )
            .style(|s| s.width_full().min_width(0.0))
            .into_any()
        },
    )
    .style(|s| s.width_full().min_width(0.0))
    .into_any()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_richest_form_drawn_is_picked() {
        let d = json!({"text/plain": "x", "text/html": "<b>x</b>", "image/png": "AAAA"});
        assert_eq!(pick(&d), Some("image/png"));
        assert_eq!(pick(&json!({"text/plain": "x", "text/html": "<b>x</b>"})), Some("text/html"));
        assert_eq!(pick(&json!({"text/latex": "$x$", "text/plain": "x"})), Some("text/latex"));
        assert_eq!(pick(&json!({"application/x-widget": {}})), None);
        let o = json!({"output_type": "display_data", "data": {"application/x-widget": {}}});
        assert!(matches!(form_of(&o), Form::Text { text, .. } if text.ends_with("application/x-widget")));
    }

    #[test]
    fn streams_lose_their_colours_and_carriage_returns_start_a_line_again() {
        let o = json!({"output_type": "stream", "name": "stdout", "text": ["\u{1b}[31mred\u{1b}[0m\n", "10%\r50%\r100%\n"]});
        assert_eq!(form_of(&o), Form::Text { text: "red\n100%".into(), error: false });
        assert_eq!(shown_text("a\r\nb\n"), "a\nb");
    }

    #[test]
    fn a_long_text_is_cut_with_how_many_lines_are_left() {
        let text: String = (0..40).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        let (kept, more) = clipped(&text, LINE_LIMIT);
        assert_eq!(kept.lines().count(), 30);
        assert_eq!(more, 10);
        assert_eq!(clipped("one", LINE_LIMIT), ("one".to_string(), 0));
        let huge = "x\n".repeat(MOST_LINES + 5);
        assert!(shown_text(&huge).ends_with("… 6 more lines"));
    }

    #[test]
    fn an_error_shows_its_traceback_and_its_head_once() {
        let o = json!({"output_type": "error", "ename": "ZeroDivisionError", "evalue": "division by zero",
            "traceback": ["Traceback (most recent call last):", "  File \"<cell>\", line 1", "\u{1b}[0;31mZeroDivisionError\u{1b}[0m: division by zero"]});
        assert_eq!(
            form_of(&o),
            Form::Error {
                trace: "Traceback (most recent call last):\n  File \"<cell>\", line 1".into(),
                head: "ZeroDivisionError: division by zero".into()
            }
        );
        let bare = json!({"output_type": "error", "ename": "E", "evalue": "v", "traceback": []});
        assert_eq!(form_of(&bare), Form::Error { trace: String::new(), head: "E: v".into() });
    }

    #[test]
    fn json_is_laid_out_and_markdown_and_latex_kept() {
        let o = json!({"output_type": "execute_result", "data": {"application/json": {"a": [1, 2]}}});
        assert_eq!(form_of(&o), Form::Text { text: "{\n  \"a\": [\n    1,\n    2\n  ]\n}".into(), error: false });
        let md = json!({"output_type": "display_data", "data": {"text/markdown": ["# Hi\n", "there"]}});
        assert_eq!(form_of(&md), Form::Markdown("# Hi\nthere".into()));
        let tex = json!({"output_type": "display_data", "data": {"text/latex": "$x^2$"}});
        assert_eq!(form_of(&tex), Form::Text { text: "$x^2$".into(), error: false });
    }

    #[test]
    fn html_shows_its_plain_text_else_its_tags_taken_out() {
        let o = json!({"output_type": "execute_result", "data": {"text/html": "<table><tr><td>a</td></tr></table>", "text/plain": "   a\n0  1"}});
        assert!(matches!(form_of(&o), Form::Html { text, .. } if text == "   a\n0  1"));
        let html = "<style>td{}</style><div><b>Hi</b> &amp; bye<br>next</div><table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table><script>x()</script>";
        assert_eq!(text_of_html(html), "Hi & bye\nnext\na\tb\n1\t2");
    }

    #[test]
    fn a_page_is_named_by_its_content() {
        assert_eq!(page_name("<b>x</b>"), page_name("<b>x</b>"));
        assert_ne!(page_name("<b>x</b>"), page_name("<b>y</b>"));
        assert!(page_name("x").ends_with(".html"));
        assert!(page_of("<b>x</b>").contains("<meta charset=\"utf-8\">\n<title>Notebook output</title>"));
    }

    #[test]
    fn a_stream_is_kept_as_it_grows_and_a_picture_by_its_content() {
        let a = json!({"output_type": "stream", "name": "stdout", "text": "a"});
        let b = json!({"output_type": "stream", "name": "stdout", "text": "ab"});
        assert_eq!(key_of(&a), key_of(&b));
        let p = json!({"output_type": "display_data", "data": {"image/png": "A".repeat(10_000)}});
        let q = json!({"output_type": "display_data", "data": {"image/png": format!("{}B{}", "A".repeat(5_000), "A".repeat(4_999))}});
        assert_eq!(key_of(&p), key_of(&p.clone()));
        assert_ne!(key_of(&p), key_of(&q));
    }

    #[test]
    fn pictures_are_read_from_broken_base64_and_svg_text() {
        let png = {
            let mut bytes = Vec::new();
            image::RgbaImage::new(3, 2)
                .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
                .expect("written");
            bytes
        };
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let (a, b) = b64.split_at(b64.len() / 2);
        let data = json!([format!("{a}\n"), format!("{b}\n")]);
        let bytes = picture_bytes(&data, "image/png").expect("read");
        assert_eq!(bytes, png);
        let d = media::decode(&bytes, ending("image/png"), [[0, 0, 0], [9, 9, 9]]).expect("decoded");
        assert_eq!((d.width, d.height), (3, 2));
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"5\"/>";
        let bytes = picture_bytes(&json!(svg), "image/svg+xml").expect("read");
        let d = media::decode(&bytes, ending("image/svg+xml"), [[0; 3]; 2]).expect("drawn");
        assert_eq!((d.width, d.height), (4, 5));
    }
}
