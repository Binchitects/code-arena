//! What a scene looks like: a still picture made of pieces, which of them are seen after each press, and what may move
//! while the pointer is over it. One description for the window and the page: `art/<id>/scene.json` and its SVG pieces.
//!
//! `{"format": 1, "id", "name", "toy", "canvas": {"width": 420, "height": 160}, "pieces": [{"svg", "x", "y", "w", "h",
//! "tint": "text" | null}], "steps": [[numbers of pieces]], "still": step, "move": {"kind", …}}`. A press shows the next
//! step, and the first again after the last. A piece with `tint` is drawn in the theme's own text colour, by its
//! see-through parts alone, so it is seen on a light theme as on a dark one. `move` is one of:
//!
//! - `scatter` (dots that fall) and `release` (dots that rise): `count` of them in `area` (`[x, y, w, h]`), of `color`.
//! - `fly` (a slow sway) and `light` (a tremble): `pieces`, by at most `reach` (`[x, y]`) pixels.
//!
//! Only these scenes are read; none is loaded from a folder.

use serde::Deserialize;
use serde_json::{Value, json};

/// A place and a size in a scene, in its own pixels.
pub type Area = [f64; 4];

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Piece {
    /// The SVG's text (in `scene.json`: its file's name).
    pub svg: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// `text`: drawn in the theme's text colour.
    #[serde(default)]
    pub tint: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
pub struct Canvas {
    pub width: f64,
    pub height: f64,
}

/// What a press does, which is how the pieces it brings come.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Toy {
    Build,
    Color,
    Light,
    Release,
    Fly,
    Scatter,
}

/// What moves while the pointer is over the scene, and for a moment after a press.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Move {
    pub kind: Toy,
    #[serde(default)]
    pub count: usize,
    /// Pixels a second (dots), or tenths of a turn a second (a sway).
    pub speed: f64,
    #[serde(default)]
    pub area: Area,
    /// `#rrggbb`; none: the theme's text colour.
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub pieces: Vec<usize>,
    #[serde(default)]
    pub reach: [f64; 2],
}

/// A scene as it is drawn.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Art {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub toy: Toy,
    pub canvas: Canvas,
    pub pieces: Vec<Piece>,
    pub steps: Vec<Vec<usize>>,
    pub still: usize,
    #[serde(rename = "move")]
    pub moves: Move,
}

/// A scene's files: its id, its `scene.json`, and its pieces by name.
type Files = (&'static str, &'static str, &'static [(&'static str, &'static str)]);

macro_rules! files {
    ($($id:literal: $($piece:literal)*;)*) => {
        &[$((
            $id,
            include_str!(concat!("art/", $id, "/scene.json")),
            &[$(($piece, include_str!(concat!("art/", $id, "/", $piece, ".svg")))),*],
        )),*]
    };
}

const FILES: &[Files] = files! {
    "winter": "ground" "heap" "ball" "base" "second" "body" "head" "face" "arms" "nose" "scarf" "pot";
    "newyear": "town" "windows" "stars" "gold" "teal" "rose" "violet" "green";
    "nowruz": "table" "dish" "seeds" "shoots" "sprouts" "ribbon" "bowl" "fish" "egg1" "egg2" "egg3" "dyed1" "dyed2" "dyed3" "pot" "leaves" "hyacinth";
    "fire": "ground" "night" "wood1" "wood2" "wood3" "spark" "fire1" "fire2" "fire3" "glow";
    "kite": "field" "grass" "tuft" "knot" "lying" "low" "high" "small";
    "yalda": "table" "candles" "flame1" "flame2" "whole" "open" "melon" "slices" "cup" "nuts";
    "lunar": "branch" "buds" "flowers1" "flowers2" "lantern1" "lantern2" "lantern3" "lantern4" "light";
    "lanterns": "moon" "hills" "water" "one" "two" "three" "four" "far";
};

/// A scene's description as the page takes it: `scene.json` with each piece's SVG in place of its file's name.
pub fn json(id: &str) -> Option<Value> {
    let (_, scene, pieces) = FILES.iter().find(|(of, _, _)| *of == id)?;
    let mut v: Value = serde_json::from_str(scene).ok()?;
    for piece in v["pieces"].as_array_mut()? {
        let name = piece["svg"].as_str()?;
        let (_, svg) = pieces.iter().find(|(n, _)| *n == name)?;
        piece["svg"] = json!(svg.trim());
    }
    Some(v)
}

/// A scene's description, read.
pub fn of(id: &str) -> Option<Art> {
    serde_json::from_value(json(id)?).ok()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    /// The elements and the attributes that name something else an SVG of ours may hold: nothing that runs, is
    /// fetched, or is a letter of a font.
    const ELEMENTS: &[&str] = &[
        "svg",
        "g",
        "defs",
        "path",
        "rect",
        "circle",
        "ellipse",
        "line",
        "polyline",
        "polygon",
        "linearGradient",
        "radialGradient",
        "stop",
        "clipPath",
    ];

    #[test]
    fn every_scene_has_its_picture_and_every_picture_its_scene() {
        let scenes: BTreeSet<&str> = super::super::all().iter().map(|s| s.id).collect();
        assert_eq!(FILES.iter().map(|f| f.0).collect::<BTreeSet<_>>(), scenes);
        for scene in super::super::all() {
            let art = of(scene.id).unwrap_or_else(|| panic!("{}: scene.json cannot be read", scene.id));
            assert_eq!((art.format, art.id.as_str(), art.name.as_str()), (1, scene.id, scene.name));
            assert_eq!((art.canvas.width, art.canvas.height), (420.0, 160.0));
            let (_, _, files) = FILES.iter().find(|f| f.0 == scene.id).expect("files");
            assert_eq!(files.len(), art.pieces.len(), "{}: a file of no piece", scene.id);
            assert!(art.steps.len() >= 4 && art.still < art.steps.len(), "{}", scene.id);
            for (n, step) in art.steps.iter().enumerate() {
                assert!(step.iter().all(|p| *p < art.pieces.len()), "{} {n}", scene.id);
                assert!(step.len() + art.moves.count <= 60, "{} {n}: too much to draw", scene.id);
                assert!(n == 0 || art.steps[n - 1] != *step, "{} {n}: a press that shows nothing", scene.id);
            }
            let seen: BTreeSet<usize> = art.steps.iter().flatten().copied().collect();
            assert_eq!(seen.len(), art.pieces.len(), "{}: a piece never seen", scene.id);
            for p in &art.pieces {
                assert!(p.x >= 0.0 && p.y >= 0.0 && p.x + p.w <= 420.0 && p.y + p.h <= 160.0, "{}: {p:?}", scene.id);
                assert!([p.x, p.y, p.w, p.h].iter().all(|n| n.fract() == 0.0), "{}: whole pixels", scene.id);
                assert!(p.tint.is_none() || p.tint.as_deref() == Some("text"), "{}", scene.id);
                let size = format!(r#"viewBox="0 0 {} {}""#, p.w, p.h);
                assert!(p.svg.contains(&size), "{}: a piece is not {size}", scene.id);
            }
            let m = &art.moves;
            match m.kind {
                Toy::Scatter | Toy::Release => {
                    let [x, y, w, h] = m.area;
                    assert!((1..=40).contains(&m.count) && w > 0.0 && h > 0.0, "{}", scene.id);
                    assert!(x >= 0.0 && y >= 0.0 && x + w <= 420.0 && y + h <= 160.0, "{}", scene.id);
                }
                Toy::Fly | Toy::Light => {
                    assert!(!m.pieces.is_empty() && m.pieces.iter().all(|p| *p < art.pieces.len()), "{}", scene.id)
                }
                Toy::Build | Toy::Color => panic!("{}: not a movement", scene.id),
            }
        }
    }

    /// The snowman is our own by what it wears: a clay pot with a green sprout for a hat. So the figure that is built
    /// to its end has it, and so has the one that stands still; and the pot's picture has the sprout's green and
    /// nothing black, which a hat of felt would be.
    #[test]
    fn the_finished_snowman_wears_its_pot_with_the_sprout() {
        let art = of("winter").expect("winter");
        let pot = art.pieces.iter().position(|p| p.svg.contains("#C4714A")).expect("a clay pot");
        assert_eq!(pot, art.pieces.len() - 1, "the pot is drawn last, over the head");
        assert!(art.steps.last().expect("steps").contains(&pot), "the finished figure");
        assert!(art.steps[art.still].contains(&pot), "the one that stands still");
        let svg = art.pieces[pot].svg.to_ascii_lowercase();
        assert!(svg.matches("#5da05f").count() >= 3, "a stem and two leaves");
        for black in ["#000", "#111", "#222", "#333", "black"] {
            assert!(!svg.contains(black), "{black}");
        }
    }

    #[test]
    fn a_picture_holds_shapes_only_and_is_small() {
        for (id, scene, pieces) in FILES {
            let all: usize = pieces.iter().map(|(_, svg)| svg.len()).sum::<usize>() + scene.len();
            assert!(all <= 40 * 1024, "{id}: {all} bytes");
            for (name, svg) in *pieces {
                for part in svg.split('<').skip(1) {
                    let element = part.trim_start_matches('/').split([' ', '>', '/', '\n', '\r']).next().unwrap_or("");
                    assert!(ELEMENTS.contains(&element), "{id}/{name}: <{element}>");
                }
                for refused in ["href", "style=", "on", "url(http", "<!", "&"] {
                    let there = match refused {
                        "on" => svg.split_whitespace().any(|w| w.starts_with("on") && w.contains('=')),
                        r => svg.contains(r),
                    };
                    assert!(!there, "{id}/{name}: {refused}");
                }
            }
        }
    }
}
