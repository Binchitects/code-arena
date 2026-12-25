//! A pack's frames drawn side by side into one PNG of ours. Only the child does this ([`crate::child`]): what it reads
//! is a stranger's.

use std::collections::BTreeMap;

use image::{ImageDecoder as _, ImageFormat, RgbaImage, imageops};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

use crate::pack::{Art, Files, MOST_HIGH, MOST_WIDE, Pack, Sheet, fault, hex};
use crate::state::State;
use crate::{Fault, Play};

/// Frames in a strip taller than [`THIN_FROM`] pixels: past it every second one is left out, and the others stay twice
/// as long, so that no face reads more than some nine million bytes for a state.
const MOST_IN_TALL: usize = 16;
const THIN_FROM: u32 = 256;
/// The pixels of a whole strip at most, as many as 64 frames of 256 by 256 have: a wide canvas makes wide frames, and
/// a strip of them is thinned in the same way until it is no more than this (one frame alone never is).
const MOST_PIXELS: u64 = 64 * 256 * 256;
/// How long a frame stays at least when it and the one before it differ like a flash: under three a second.
const FLASH_MS: u32 = 340;
/// How far the light of two frames has to be apart (of 0 to 1) to be a flash.
const FLASH: f64 = 0.1;

/// A strip drawn: what the parent is told of it, and its PNG.
pub struct Drawn {
    pub png: Vec<u8>,
    pub hash: String,
    pub cell: (u32, u32),
    pub ms: Vec<u32>,
    pub play: Play,
    pub still: usize,
}

/// A state's frames (one the pack has), each `px` pixels high, with `colors` changed, and an `outline` around the
/// character where the colours around it leave it hard to see.
pub fn strip(
    pack: &Pack,
    files: &Files,
    state: State,
    px: u32,
    colors: &BTreeMap<String, String>,
    outline: Option<[u8; 3]>,
) -> Result<Drawn, Fault> {
    let Some(frames) = pack.states.get(&state) else {
        return Err(fault(state.name(), "The character has no such state."));
    };
    let height = px;
    let width = (u64::from(pack.canvas.0) * u64::from(px)).div_ceil(u64::from(pack.canvas.1)) as u32;
    let mut art = Artist { pack, files, colors, size: (width, height), sheet: None };
    // Which frames are kept, and for how long.
    let mut kept: Vec<(usize, u32)> = frames.ms.iter().copied().enumerate().collect();
    let over = |frames: usize| frames as u64 * u64::from(width) * u64::from(height) > MOST_PIXELS;
    while (height > THIN_FROM && kept.len() > MOST_IN_TALL) || (kept.len() > 1 && over(kept.len())) {
        kept = kept.chunks(2).map(|two| (two[0].0, two.iter().map(|(_, ms)| ms).sum())).collect();
    }
    let mut pictures: Vec<RgbaImage> = Vec::with_capacity(kept.len());
    for (n, (i, _)) in kept.iter().enumerate() {
        // The same art again (a blink that opens as it closed) is not drawn again.
        let same = kept[..n].iter().position(|(j, _)| frames.art[*j] == frames.art[*i]);
        let picture = match same {
            Some(j) => pictures[j].clone(),
            None => {
                let drawn = art.frame(&frames.art[*i])?;
                straight(outline.map_or_else(|| drawn.clone(), |c| outlined(&drawn, c, px)))
            }
        };
        pictures.push(picture);
    }
    let ms = calm(&pictures, kept.iter().map(|(_, ms)| *ms).collect(), frames.play);
    let still = kept.iter().rposition(|(i, _)| *i <= frames.still).unwrap_or(0);
    let mut all = RgbaImage::new(width * pictures.len() as u32, height);
    for (i, p) in pictures.iter().enumerate() {
        imageops::replace(&mut all, p, i64::from(width) * i as i64, 0);
    }
    let mut png = Vec::new();
    all.write_to(&mut std::io::Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|e| fault(state.name(), format!("Its picture could not be written: {e}.")))?;
    use sha2::Digest as _;
    let hash = hex(&sha2::Sha256::digest(&png));
    Ok(Drawn { png, hash, cell: (width, height), ms, play: frames.play, still })
}

/// Every frame of a pack drawn small: what cannot be drawn, and an idle picture with nothing on it.
pub fn try_all(pack: &Pack, files: &Files) -> Vec<Fault> {
    let none = BTreeMap::new();
    let height = 64;
    let width = (pack.canvas.0 * height).div_ceil(pack.canvas.1).min(2048);
    let mut art = Artist { pack, files, colors: &none, size: (width, height), sheet: None };
    let mut tried: Vec<&Art> = Vec::new();
    let mut faults = Vec::new();
    for (state, frames) in &pack.states {
        for (i, one) in frames.art.iter().enumerate() {
            if tried.contains(&one) && !(i == frames.still && *state == State::Idle) {
                continue;
            }
            tried.push(one);
            match art.frame(one) {
                Err(f) => faults.push(f),
                Ok(p) if *state == State::Idle && i == frames.still && p.pixels().all(|p| p.0[3] < 16) => {
                    faults.push(fault(name(one, pack), "It draws nothing, and it is what the character looks like."));
                }
                Ok(_) => {}
            }
        }
    }
    faults
}

/// The file a frame is in.
fn name(art: &Art, pack: &Pack) -> String {
    match art {
        Art::File(f) => f.clone(),
        Art::Cell(_) => pack.sheet.as_ref().map(|s| s.file.clone()).unwrap_or_default(),
    }
}

struct Artist<'a> {
    pack: &'a Pack,
    files: &'a Files,
    colors: &'a BTreeMap<String, String>,
    size: (u32, u32),
    /// The sheet, read once.
    sheet: Option<RgbaImage>,
}

impl Artist<'_> {
    /// A frame at the size asked for; its colours multiplied by how solid they are.
    fn frame(&mut self, art: &Art) -> Result<RgbaImage, Fault> {
        match (art, &self.pack.sheet) {
            (Art::File(f), _) if f.to_ascii_lowercase().ends_with(".svg") => self.svg(f),
            (Art::File(f), _) => {
                let picture = self.picture(f)?;
                Ok(self.fitted(picture))
            }
            (Art::Cell(n), Some(sheet)) => {
                let Sheet { file, columns, rows, cell } = sheet;
                if self.sheet.is_none() {
                    let all = self.picture(file)?;
                    if all.width() < columns * cell.0 || all.height() < rows * cell.1 {
                        let (w, h) = all.dimensions();
                        let why = format!("It is {w} by {h}: too small for {columns} by {rows} cells.");
                        return Err(fault(file, why));
                    }
                    self.sheet = Some(all);
                }
                let (x, y) = (n % columns * cell.0, n / columns * cell.1);
                let all = self.sheet.as_ref().ok_or_else(|| fault(file, "It could not be read."))?;
                let one = imageops::crop_imm(all, x, y, cell.0, cell.1).to_image();
                Ok(self.fitted(one))
            }
            (Art::Cell(_), None) => Err(fault("pet.json", "There is no sheet.")),
        }
    }

    fn content(&self, file: &str) -> Result<&[u8], Fault> {
        self.files.get(file).map(Vec::as_slice).ok_or_else(|| fault(file, "There is no such file."))
    }

    fn svg(&self, file: &str) -> Result<RgbaImage, Fault> {
        let text = std::str::from_utf8(self.content(file)?).map_err(|_| fault(file, "It is not UTF-8."))?;
        // Looked through once more where it is drawn: nothing comes to the drawer that was not.
        let svg = crate::svg::check(text).map_err(|b| fault(file, format!("Line {}: {}", b.line, b.why)))?;
        let text = svg.colored(text, self.colors);
        // No picture is fetched, whatever names one; no text is known to this drawer, or it has no font to write it in.
        let closed =
            usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) };
        let options = usvg::Options { image_href_resolver: closed, ..usvg::Options::default() };
        let tree =
            usvg::Tree::from_str(&text, &options).map_err(|e| fault(file, format!("It cannot be drawn: {e}.")))?;
        let (w, h) = self.size;
        let mut pixels = Pixmap::new(w, h).ok_or_else(|| fault(file, "It cannot be drawn at this size."))?;
        let own = tree.size();
        let scale = (w as f32 / own.width()).min(h as f32 / own.height());
        if !scale.is_finite() || scale <= 0.0 {
            return Err(fault(file, "It has no size."));
        }
        let (x, y) = ((w as f32 - own.width() * scale) / 2.0, (h as f32 - own.height() * scale) / 2.0);
        let place = Transform::from_row(scale, 0.0, 0.0, scale, x, y);
        resvg::render(&tree, place, &mut pixels.as_mut());
        RgbaImage::from_raw(w, h, pixels.take()).ok_or_else(|| fault(file, "It cannot be drawn."))
    }

    /// A PNG or a WebP read, no larger than one may be, with the colours changed.
    fn picture(&self, file: &str) -> Result<RgbaImage, Fault> {
        let bytes = self.content(file)?;
        let kind = match image::guess_format(bytes) {
            Ok(k @ (ImageFormat::Png | ImageFormat::WebP)) => k,
            _ => return Err(fault(file, "It is no PNG and no WebP.")),
        };
        let cannot = |e: image::ImageError| fault(file, format!("It cannot be read: {e}."));
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(MOST_WIDE);
        limits.max_image_height = Some(MOST_HIGH);
        limits.max_alloc = Some(128 * 1024 * 1024);
        let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), kind);
        reader.limits(limits);
        let decoder = reader.into_decoder().map_err(cannot)?;
        let (w, h) = decoder.dimensions();
        if w > MOST_WIDE || h > MOST_HIGH || w == 0 || h == 0 {
            return Err(fault(file, format!("It is {w} by {h}: at most {MOST_WIDE} by {MOST_HIGH} is taken.")));
        }
        let mut picture = image::DynamicImage::from_decoder(decoder).map_err(cannot)?.into_rgba8();
        let new: Vec<([u8; 3], [u8; 3])> =
            self.colors.iter().filter_map(|(a, b)| crate::names::rgb(a).zip(crate::names::rgb(b))).collect();
        for p in picture.pixels_mut() {
            let [r, g, b, a] = p.0;
            if let Some((_, [r, g, b])) = new.iter().find(|(from, _)| *from == [r, g, b]) {
                p.0 = [*r, *g, *b, a];
            }
        }
        Ok(picture)
    }

    /// A picture as large as fits, in the middle. One made much larger keeps its pixels square; else it is smoothed.
    fn fitted(&self, mut p: RgbaImage) -> RgbaImage {
        for p in p.pixels_mut() {
            let [r, g, b, a] = p.0;
            let by = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            p.0 = [by(r), by(g), by(b), a];
        }
        let (w, h) = self.size;
        let scale = (f64::from(w) / f64::from(p.width())).min(f64::from(h) / f64::from(p.height()));
        let side = |n: u32, most: u32| ((f64::from(n) * scale).round() as u32).clamp(1, most);
        let (nw, nh) = (side(p.width(), w), side(p.height(), h));
        if (nw, nh) != p.dimensions() {
            let how = if scale >= 2.0 { imageops::FilterType::Nearest } else { imageops::FilterType::Triangle };
            p = imageops::resize(&p, nw, nh, how);
        }
        if (nw, nh) == (w, h) {
            return p;
        }
        let mut out = RgbaImage::new(w, h);
        imageops::replace(&mut out, &p, i64::from((w - nw) / 2), i64::from((h - nh) / 2));
        out
    }
}

/// The colours as they are, not multiplied by how solid they are: what a PNG holds.
fn straight(mut p: RgbaImage) -> RgbaImage {
    for p in p.pixels_mut() {
        let [r, g, b, a] = p.0;
        if a == 0 {
            p.0 = [0; 4];
        } else if a < 255 {
            let by = |c: u8| ((u16::from(c) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
            p.0 = [by(r), by(g), by(b), a];
        }
    }
    p
}

/// The character with a line of this colour around it, two pixels of a small one wide.
fn outlined(p: &RgbaImage, [r, g, b]: [u8; 3], px: u32) -> RgbaImage {
    let wide = i64::from((px / 72).clamp(2, 6));
    let around: Vec<(i64, i64)> = (-wide..=wide)
        .flat_map(|y| (-wide..=wide).map(move |x| (x, y)))
        .filter(|(x, y)| x * x + y * y <= wide * wide)
        .collect();
    let (w, h) = (i64::from(p.width()), i64::from(p.height()));
    let solid = |x: i64, y: i64| {
        if (0..w).contains(&x) && (0..h).contains(&y) { p.get_pixel(x as u32, y as u32).0[3] } else { 0 }
    };
    RgbaImage::from_fn(p.width(), p.height(), |x, y| {
        let own = p.get_pixel(x, y).0;
        if own[3] == 255 {
            return image::Rgba(own);
        }
        let near = around.iter().map(|(dx, dy)| solid(i64::from(x) + dx, i64::from(y) + dy)).max().unwrap_or(0);
        // The line lies under the character.
        let left = u16::from(255 - own[3]);
        let by = |line: u8, over: u8| {
            let line = u16::from(line) * u16::from(near) / 255;
            (u16::from(over) + line * left / 255).min(255) as u8
        };
        image::Rgba([by(r, own[0]), by(g, own[1]), by(b, own[2]), by(255, own[3])])
    })
}

/// The times of the frames, longer where light and dark would flash more than three times a second.
fn calm(pictures: &[RgbaImage], mut ms: Vec<u32>, play: Play) -> Vec<u32> {
    let light: Vec<f64> = pictures
        .iter()
        .map(|p| {
            let sum: f64 = p
                .pixels()
                .map(|p| {
                    let [r, g, b, a] = p.0.map(f64::from);
                    (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0 * a / 255.0
                })
                .sum();
            sum / f64::from(p.width() * p.height()).max(1.0)
        })
        .collect();
    let n = light.len();
    for i in 0..n {
        let before = if i > 0 { i - 1 } else { n - 1 };
        if (i > 0 || play == Play::Loop) && (light[i] - light[before]).abs() > FLASH {
            ms[i] = ms[i].max(FLASH_MS);
            ms[before] = ms[before].max(FLASH_MS);
        }
    }
    ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_come_back_as_they_were_and_the_outline_lies_around_them() {
        let mut p = RgbaImage::new(9, 9);
        p.put_pixel(4, 4, image::Rgba([200, 10, 10, 255]));
        let line = outlined(&p, [255, 255, 255], 96);
        assert_eq!(line.get_pixel(4, 4).0, [200, 10, 10, 255]);
        assert_eq!(line.get_pixel(5, 4).0, [255, 255, 255, 255]);
        assert_eq!(line.get_pixel(8, 8).0, [0, 0, 0, 0]);
        let half = RgbaImage::from_pixel(1, 1, image::Rgba([100, 50, 0, 128]));
        assert_eq!(straight(half).get_pixel(0, 0).0, [199, 100, 0, 128]);
    }

    #[test]
    fn a_flash_is_slowed_down_and_a_small_change_is_not() {
        let of = |v: u8| RgbaImage::from_pixel(4, 4, image::Rgba([v, v, v, 255]));
        assert_eq!(calm(&[of(0), of(255)], vec![100, 100], Play::Loop), [FLASH_MS, FLASH_MS]);
        assert_eq!(calm(&[of(100), of(110)], vec![100, 100], Play::Loop), [100, 100]);
        // Played once, the last frame is not followed by the first.
        assert_eq!(calm(&[of(0), of(10), of(200)], vec![100, 900, 100], Play::Once), [100, 900, FLASH_MS]);
    }
}
