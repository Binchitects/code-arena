//! Pictures that tools make, as the model is shown them: `read_file` of one, a page's or a virtual machine's screen, what
//! an MCP server returned. The tool names a file ([`ca_tools::Output::pictures`]); the turn reads it here once, within a
//! message's limits, and keeps its bytes with the result ([`ca_llm::Message::images`]), whose words say of each whether
//! the model is shown it. Over a long conversation the oldest leave the request again, each said to be gone.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use ca_llm::pictures::{RESULT_SHOWN as SHOWN, taken};
use ca_llm::{Message, Role, Sight};
use image::{DynamicImage, ImageFormat};

use crate::context::PICTURE_CHARS;
use crate::pictures::{MOST, MOST_BYTES, MOST_TOGETHER, Picture, bytes_of, clean, size_text};
use crate::turn::Agent;

/// The longest side of a picture providers take, in pixels.
const MOST_SIDE: u32 = 8_000;
/// A picture's file past this is not opened to be made smaller.
const MOST_FILE: u64 = 64 << 20;

/// What the pictures of a conversation's results may come to, and what is left of them once they came to more: the
/// oldest go in one pass down to half, so that the start of the request (which the server has cached) changes once in
/// many steps, not with each.
const KEPT: usize = 16;
const KEPT_BYTES: u64 = 10 << 20;

/// What a result says of a picture after its name and size, where it is not shown ([`SHOWN`]): the model does not see;
/// it was shown before and is gone since.
pub(crate) const UNSEEN: &str = "a picture you are not shown: this model cannot see pictures.)";
const GONE: &str = "a picture you were shown, and no longer are: its file can be read again.)";

/// What goes into a result for its pictures: a line of words for each, and those that are shown (data URLs).
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Shown {
    pub lines: String,
    pub images: Vec<String>,
}

/// A picture as it goes to the model, and what its line says of it: its name, how large it is, whether it was made
/// smaller.
#[derive(Debug)]
struct Ready {
    picture: Picture,
    said: String,
}

impl Agent {
    /// Whether the session's model is sent pictures ([`ca_llm::Gateway::sees_pictures`]): what its list says is a hint,
    /// its server's refusal is not. Every picture, a person's or a tool's, and every request, goes by this one answer.
    pub(crate) fn sees(&self) -> Sight {
        self.gateway.sees_pictures(&self.model)
    }

    /// Whether the pictures of tools' results are sent to the session's model
    /// ([`ca_llm::Gateway::takes_tool_pictures`]): its server may take a person's and none after a tool's result.
    pub(crate) fn shows_results(&self) -> bool {
        self.sees().sent() && self.gateway.takes_tool_pictures(&self.model)
    }

    /// The pictures a call made, as its result shows them, within what a message carries: the pictures of the step's
    /// earlier results count with them, since they are sent together.
    pub(crate) async fn shown(&mut self, files: &[PathBuf]) -> Shown {
        let mut out = Shown::default();
        let step = self.history.iter().rev().take_while(|m| m.role == Role::Tool);
        let (mut count, mut bytes) = step.fold((0, 0), |(n, b), m| (n + m.images.len(), b + bytes_of(&m.images)));
        for file in files {
            let name = clean(&file.file_name().unwrap_or_default().to_string_lossy());
            if !self.shows_results() {
                let said = if self.sees().sent() { ca_llm::pictures::RESULT_UNTAKEN } else { UNSEEN };
                out.lines.push_str(&format!("\n({name}: {said}"));
                continue;
            }
            let (file, called) = (file.clone(), name.clone());
            // Beside the turn: a large one takes a while to be made smaller.
            let read = tokio::task::spawn_blocking(move || ready(&file, &called)).await;
            let line = match read.unwrap_or_else(|_| Err("it could not be read".into())) {
                Err(why) => format!("({name}: a picture you are not shown: {why}.)"),
                Ok(r) if count >= MOST || bytes + r.picture.size > MOST_TOGETHER => format!(
                    "({}: a picture you are not shown: one step shows {MOST} at most, of {} MB together. Read its file in the next step.)",
                    r.said,
                    MOST_TOGETHER >> 20
                ),
                Ok(r) => {
                    count += 1;
                    bytes += r.picture.size;
                    out.images.push(r.picture.url);
                    format!("({}: {SHOWN}", r.said)
                }
            };
            out.lines.push('\n');
            out.lines.push_str(&line);
        }
        out
    }
}

/// The picture at a path as it is sent: as it is where it may be, else a smaller one of it. The words of why not.
fn ready(file: &Path, name: &str) -> Result<Ready, String> {
    let failed = |e: std::io::Error| format!("it could not be read ({e})");
    if !file.is_file() {
        return Err("its file is not there".into());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(file).map_err(failed)?.take(MOST_FILE + 1).read_to_end(&mut bytes).map_err(failed)?;
    if bytes.len() as u64 > MOST_FILE {
        return Err(format!("it is over {} MB. Make a smaller copy with a command, then read that", MOST_FILE >> 20));
    }
    let size = bytes.len() as u64;
    // One whose head does not read is broken: a provider would refuse the whole request for it.
    let Some((w, h)) = sides(&bytes) else {
        return Err("its file is broken, or no picture (PNG, JPEG, GIF, WebP)".into());
    };
    let said = format!("{name}, {w}×{h}, {}", size_text(size));
    if size <= MOST_BYTES
        && w.max(h) <= MOST_SIDE
        && let Some(picture) = Picture::of(name, &bytes)?
    {
        return Ok(Ready { picture, said });
    }
    let (smaller, now) = smaller(&bytes).map_err(|why| {
        format!(
            "it is {} and could not be made smaller ({why}). A picture may hold {} MB: make a smaller copy with a command, then read that",
            size_text(size),
            MOST_BYTES >> 20
        )
    })?;
    let picture = Picture::of(name, &smaller)?.ok_or("it could not be made smaller")?;
    // One that only changed its format (a QEMU machine's screen) is as large as it was.
    let said = if now == (w, h) { said } else { format!("{said}, made smaller: {}×{}", now.0, now.1) };
    Ok(Ready { picture, said })
}

/// A picture's width and height, from its head.
fn sides(bytes: &[u8]) -> Option<(u32, u32)> {
    if let [b'G', b'I', b'F', _, _, _, w0, w1, h0, h1, ..] = bytes {
        return Some((u16::from_le_bytes([*w0, *w1]).into(), u16::from_le_bytes([*h0, *h1]).into()));
    }
    image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// A picture drawn again within what may be sent, and its sides: a PNG where that is small enough, else a JPEG, smaller
/// until it is. A picture that says it is larger than the reader's own bound on memory is refused.
fn smaller(bytes: &[u8]) -> Result<(Vec<u8>, (u32, u32)), String> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let from = reader.format();
    let mut drawn = reader.decode().map_err(|e| e.to_string())?;
    let mut side = drawn.width().max(drawn.height()).min(MOST_SIDE);
    // Drawn again as it is, a PNG too heavy would be as heavy.
    let mut as_png = match from {
        Some(ImageFormat::Jpeg) => false,
        Some(ImageFormat::Png) => drawn.width().max(drawn.height()) > side,
        _ => true,
    };
    loop {
        if drawn.width().max(drawn.height()) > side {
            drawn = drawn.resize(side, side, image::imageops::FilterType::Triangle);
        }
        for png in [true, false] {
            if png && !std::mem::take(&mut as_png) {
                continue;
            }
            let out = written(&drawn, png)?;
            if out.len() as u64 <= MOST_BYTES {
                return Ok((out, (drawn.width(), drawn.height())));
            }
        }
        if side < 200 {
            return Err("it stays too large".into());
        }
        side = side * 7 / 10;
    }
}

fn written(drawn: &DynamicImage, png: bool) -> Result<Vec<u8>, String> {
    let mut out = Cursor::new(Vec::new());
    let done = if png {
        drawn.write_to(&mut out, ImageFormat::Png)
    } else {
        // A JPEG has no alpha: what is see-through is white, as a page would show it.
        let mut flat = drawn.to_rgba8();
        for p in flat.pixels_mut() {
            let a = u32::from(p.0[3]);
            for c in &mut p.0[..3] {
                *c = ((u32::from(*c) * a + 255 * (255 - a)) / 255) as u8;
            }
        }
        DynamicImage::ImageRgba8(flat).to_rgb8().write_to(&mut out, ImageFormat::Jpeg)
    };
    done.map_err(|e| e.to_string())?;
    Ok(out.into_inner())
}

/// A result's pictures let go for room. Gives the characters freed, as a request counts them.
pub(crate) fn let_go(m: &mut Message) -> usize {
    if m.role != Role::Tool { 0 } else { taken(m, GONE) * PICTURE_CHARS }
}

/// Where the results of a conversation hold more pictures than it goes on showing, the oldest are let go, to half of
/// that. Those of the last step always stay: the model has not answered them yet. The session keeps them all.
pub(crate) fn within_budget(history: &mut [Message]) {
    let of = |m: &Message| if m.role == Role::Tool { (m.images.len(), bytes_of(&m.images)) } else { (0, 0) };
    let (mut count, mut bytes) = history.iter().map(of).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    if count <= KEPT && bytes <= KEPT_BYTES {
        return;
    }
    let last_step = history.iter().rposition(|m| m.role == Role::Assistant).unwrap_or(0);
    for m in &mut history[..last_step] {
        if count <= KEPT / 2 && bytes <= KEPT_BYTES / 2 {
            return;
        }
        let (n, b) = of(m);
        (count, bytes) = (count - n, bytes - b);
        let_go(m);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture nothing makes lighter: its every point another colour.
    fn noise(w: u32, h: u32) -> DynamicImage {
        let mut n = 0x9E37_79B9u32;
        DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |_, _| {
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            image::Rgb([n as u8, (n >> 8) as u8, (n >> 16) as u8])
        }))
    }

    fn file(bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().expect("temp");
        let f = d.path().join("shot");
        std::fs::write(&f, bytes).expect("write");
        (d, f)
    }

    fn sent(r: &Ready) -> Vec<u8> {
        let (_, data) = r.picture.url.split_once(";base64,").expect("a data URL");
        ca_llm_bytes(data)
    }

    /// Base64 back to bytes, without a decoder of its own in this crate.
    fn ca_llm_bytes(data: &str) -> Vec<u8> {
        let of = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let mut out = Vec::new();
        for four in data.trim_end_matches('=').as_bytes().chunks(4) {
            let n = four.iter().enumerate().fold(0u32, |n, (i, c)| n | u32::from(of(*c)) << (18 - 6 * i));
            out.extend_from_slice(&n.to_be_bytes()[1..four.len()]);
        }
        out
    }

    #[test]
    fn a_picture_that_may_be_sent_goes_as_it_is() {
        let png = written(&noise(30, 20), true).expect("png");
        let (_d, f) = file(&png);
        let r = ready(&f, "a.png").expect("ready");
        assert_eq!(sent(&r), png);
        assert_eq!(r.said, format!("a.png, 30×20, {}", size_text(png.len() as u64)));
        assert_eq!(sides(b"GIF89a\x02\x01\x03\x00rest"), Some((258, 3)));
    }

    #[test]
    fn a_picture_too_large_is_made_smaller_and_said_to_be() {
        // Too tall for a provider: a long page.
        let (_d, f) = file(&written(&DynamicImage::new_rgb8(100, 10_000), true).expect("png"));
        let r = ready(&f, "page.png").expect("ready");
        assert_eq!((r.picture.kind.as_str(), sides(&sent(&r))), ("image/png", Some((80, 8_000))));
        assert!(
            r.said.starts_with("page.png, 100×10000, ") && r.said.ends_with(", made smaller: 80×8000"),
            "{}",
            r.said
        );
        // Too heavy as a PNG.
        let heavy = written(&noise(1_500, 1_400), true).expect("png");
        assert!(heavy.len() as u64 > MOST_BYTES);
        let (_d, f) = file(&heavy);
        let r = ready(&f, "heavy.png").expect("ready");
        assert!(r.picture.size <= MOST_BYTES && r.picture.kind == "image/jpeg", "{}", r.said);
    }

    #[test]
    fn a_qemu_machines_screen_is_sent_as_a_png() {
        let mut ppm = b"P6\n3 2\n255\n".to_vec();
        ppm.extend([7u8; 18]);
        let (_d, f) = file(&ppm);
        let r = ready(&f, "vm.ppm").expect("ready");
        assert_eq!((r.picture.kind.as_str(), sides(&sent(&r))), ("image/png", Some((3, 2))));
        assert_eq!(r.said, "vm.ppm, 3×2, 29 bytes");
    }

    #[test]
    fn what_cannot_be_shown_says_what_to_do() {
        assert_eq!(ready(Path::new("/not/there.png"), "x").expect_err("none"), "its file is not there");
        let (_d, f) = file(b"\x89PNG\r\n\x1a\nbytes");
        assert!(ready(&f, "x").expect_err("broken").contains("its file is broken"));
        // Its head reads and the rest does not, though it would have to be made smaller.
        let mut cut = written(&DynamicImage::new_rgb8(9_000, 10), true).expect("png");
        cut.truncate(60);
        let (_d, f) = file(&cut);
        let why = ready(&f, "x").expect_err("cut");
        assert!(
            why.contains("could not be made smaller") && why.contains("make a smaller copy with a command"),
            "{why}"
        );
        // One that says it is vast is not made room for.
        let (_d, f) = file(b"P6\n60000 60000\n255\n");
        assert!(ready(&f, "x").expect_err("vast").contains("could not be made smaller"));
    }

    #[test]
    fn a_see_through_picture_is_drawn_on_white() {
        let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 0, 0])));
        let drawn = image::load_from_memory(&written(&clear, false).expect("jpeg")).expect("read").to_rgb8();
        assert!(drawn.pixels().all(|p| p.0.iter().all(|c| *c > 250)));
    }

    fn step(id: usize, pictures: usize, bytes: usize) -> [Message; 2] {
        let mut a = Message::assistant("");
        a.tool_calls.push(ca_llm::ToolCall { id: format!("c{id}"), name: "read_file".into(), arguments: "{}".into() });
        let mut m = Message::tool(format!("c{id}"), format!("{id}.png is a picture.\n({id}.png: {SHOWN}"));
        m.images = vec!["x".repeat(bytes); pictures];
        [a, m]
    }

    #[test]
    fn the_oldest_pictures_leave_in_steps_that_rarely_change_what_was_sent() {
        let mut persons = Message::user("like this");
        persons.images = vec!["mine".into()];
        let mut history = vec![persons.clone()];
        let mut changed = 0;
        for id in 0..60 {
            let before = history.clone();
            history.extend(step(id, 1, 40));
            within_budget(&mut history);
            changed += usize::from(history[..before.len()] != before[..]);
            assert!(history.iter().filter(|m| m.role == Role::Tool).map(|m| m.images.len()).sum::<usize>() <= KEPT);
            assert_eq!(history.last().map(|m| m.images.len()), Some(1), "the newest is there");
        }
        assert!(changed <= 60 / (KEPT / 2), "{changed} passes");
        assert_eq!(history[0], persons, "the person's own stay");
        let gone = &history[2].content;
        assert!(gone.contains("0.png is a picture.") && gone.contains(GONE) && !gone.contains(SHOWN), "{gone}");
        let last = history.last().expect("a result");
        assert!(last.content.contains(SHOWN));
    }

    #[test]
    fn screens_of_a_megabyte_leave_in_few_passes_too() {
        // What a screen brought down to 1,568 points weighs, more or less: there the bytes count before the number.
        let mut history = Vec::new();
        let mut changed = 0;
        for id in 0..60 {
            let before = history.clone();
            history.extend(step(id, 1, 1_400_000));
            within_budget(&mut history);
            changed += usize::from(history[..before.len()] != before[..]);
        }
        assert!(changed <= 12, "{changed} passes in 60 steps");
    }

    #[test]
    fn a_heavy_last_step_stays_whole_and_the_ones_before_it_go() {
        let mut history: Vec<Message> = (0..2).flat_map(|id| step(id, 1, 4 << 20)).collect();
        history.extend(step(2, 4, 4 << 20));
        within_budget(&mut history);
        assert_eq!(history.iter().map(|m| m.images.len()).collect::<Vec<_>>(), [0, 0, 0, 0, 0, 4]);
    }

    #[test]
    fn a_result_whose_words_were_cut_says_it_of_all_its_pictures() {
        let [_, mut m] = step(1, 2, 4);
        m.content = "(Summarised: …)".into();
        assert_eq!(let_go(&mut m), 2 * PICTURE_CHARS);
        assert!(m.content.ends_with(&format!("(Its pictures: {GONE}")) && m.images.is_empty(), "{}", m.content);
        assert_eq!(let_go(&mut m), 0, "once");
        assert_eq!(m.content.matches(GONE).count(), 1);
    }
}
