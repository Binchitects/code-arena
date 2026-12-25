//! A scene's pieces drawn once into pictures of exactly the pixels they take on the screen: a frame then lays a few
//! small pictures, and parses nothing. Drawn off the window's thread.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use ca_core::season::art::{self, Art};
use floem::peniko::{self, Blob, Color};

/// What a scene is drawn for: which, how large (pixels of the screen for each of its own, in thousandths) and the
/// colour of its tinted pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub id: &'static str,
    pub scale: u32,
    pub tint: [u8; 3],
}

impl Key {
    pub fn of(id: &'static str, scale: f64, tint: Color) -> Key {
        Key { id, scale: (scale * 1000.0).round() as u32, tint: [tint.r, tint.g, tint.b] }
    }

    /// Screen pixels for each of the scene's own.
    pub fn pixels(self) -> f64 {
        f64::from(self.scale) / 1000.0
    }
}

/// A piece drawn: its picture, its size on the screen in the screen's pixels, and what a renderer keeps it by.
pub struct Piece {
    pub image: peniko::Image,
    pub width: u32,
    pub height: u32,
    pub hash: Vec<u8>,
}

/// A scene drawn: its pieces, in the order of its art's.
pub struct Baked {
    pub key: Key,
    pub pieces: Vec<Option<Piece>>,
}

thread_local! {
    static ART: RefCell<HashMap<&'static str, Option<Rc<Art>>>> = RefCell::default();
}

/// A scene's description, read once.
pub fn art_of(id: &'static str) -> Option<Rc<Art>> {
    ART.with_borrow_mut(|all| all.entry(id).or_insert_with(|| art::of(id).map(Rc::new)).clone())
}

/// Draws every piece of `key`'s scene.
pub fn bake(key: Key) -> Baked {
    let pieces = art::of(key.id).map(|a| a.pieces).unwrap_or_default();
    let pieces = pieces.iter().enumerate().map(|(n, p)| draw(key, n, p)).collect();
    Baked { key, pieces }
}

fn draw(key: Key, n: usize, p: &art::Piece) -> Option<Piece> {
    use resvg::{tiny_skia, usvg};
    // No fonts and no files: the pieces hold neither (a test of `ca_core::season::art` looks).
    let tree = usvg::Tree::from_str(&p.svg, &usvg::Options::default()).ok()?;
    let side = |s: f64| (s * key.pixels()).round().max(1.0) as u32;
    let (width, height) = (side(p.w), side(p.h));
    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;
    let fit = tiny_skia::Transform::from_scale(width as f32 / p.w as f32, height as f32 / p.h as f32);
    resvg::render(&tree, fit, &mut pixmap.as_mut());
    // The renderers take colours not yet multiplied by how much is seen of them.
    let tint = p.tint.is_some().then_some(key.tint);
    let mut rgba = Vec::with_capacity(pixmap.pixels().len() * 4);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        let [r, g, b] = tint.unwrap_or([c.red(), c.green(), c.blue()]);
        rgba.extend([r, g, b, c.alpha()]);
    }
    let image = peniko::Image::new(Blob::new(Arc::new(rgba)), peniko::Format::Rgba8, width, height);
    let [r, g, b] = tint.unwrap_or_default();
    let hash = format!("scene\0{}\0{n}\0{width}x{height}\0{r:02x}{g:02x}{b:02x}", key.id).into_bytes();
    Some(Piece { image, width, height, hash })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn every_scene_is_drawn_at_the_screens_pixels_and_tinted_by_the_theme() {
        let mut hashes = HashSet::new();
        for scene in ca_core::season::all() {
            let art = art_of(scene.id).expect("its art");
            for scale in [0.75, 1.0, 1.25, 2.0] {
                let baked = bake(Key::of(scene.id, scale, Color::rgb8(10, 200, 30)));
                assert_eq!(baked.pieces.len(), art.pieces.len());
                for (n, (piece, of)) in baked.pieces.iter().zip(&art.pieces).enumerate() {
                    let piece = piece.as_ref().unwrap_or_else(|| panic!("{} {n} is not drawn", scene.id));
                    let size = ((of.w * scale).round() as u32, (of.h * scale).round() as u32);
                    assert_eq!((piece.width, piece.height), size);
                    let rgba = piece.image.data.data();
                    assert_eq!(rgba.len(), (piece.width * piece.height * 4) as usize);
                    let px = rgba.as_chunks::<4>().0;
                    assert!(px.iter().any(|p| p[3] > 40), "{} {n}: nothing is seen", scene.id);
                    // A tinted piece is one colour, a coloured one is not the theme's.
                    let tinted = px.iter().all(|p| p[..3] == [10, 200, 30]);
                    assert_eq!(tinted, of.tint.is_some(), "{} {n}", scene.id);
                    assert!(hashes.insert(piece.hash.clone()), "{} {n}: kept as another's picture", scene.id);
                }
            }
        }
    }
}
