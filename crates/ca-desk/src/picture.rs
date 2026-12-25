//! The icon's pictures. `assets/` has each sign once in colour and once in one colour for macOS' menu bar, 192 points
//! wide, drawn by scripts/make-tray-icons.py; what a desktop shows is made from it at the size it asks for.

use crate::Sign;

const fn file(sign: Sign, plain: bool) -> &'static [u8] {
    match (sign, plain) {
        (Sign::None, false) => include_bytes!("../assets/none.png"),
        (Sign::Asks, false) => include_bytes!("../assets/asks.png"),
        (Sign::Working, false) => include_bytes!("../assets/working.png"),
        (Sign::Failed, false) => include_bytes!("../assets/failed.png"),
        (Sign::None, true) => include_bytes!("../assets/none-plain.png"),
        (Sign::Asks, true) => include_bytes!("../assets/asks-plain.png"),
        (Sign::Working, true) => include_bytes!("../assets/working-plain.png"),
        (Sign::Failed, true) => include_bytes!("../assets/failed-plain.png"),
    }
}

fn scaled(sign: Sign, plain: bool, px: u32) -> Option<image::RgbaImage> {
    let mut whole = image::load_from_memory_with_format(file(sign, plain), image::ImageFormat::Png).ok()?.into_rgba8();
    // Shrunk with the colours weighed by their alpha, so that none comes in from what is empty.
    for p in whole.pixels_mut() {
        let alpha = u16::from(p.0[3]);
        p.0[..3].iter_mut().for_each(|c| *c = (u16::from(*c) * alpha / 255) as u8);
    }
    let mut small = image::imageops::resize(&whole, px, px, image::imageops::FilterType::Lanczos3);
    for p in small.pixels_mut() {
        let alpha = u16::from(p.0[3]).max(1);
        p.0[..3].iter_mut().for_each(|c| *c = (u16::from(*c) * 255 / alpha).min(255) as u8);
    }
    Some(small)
}

/// The icon with this sign, `px` wide and high: red, green, blue, alpha, from the top left on.
#[cfg(any(target_os = "linux", windows, test))]
pub fn points(sign: Sign, px: u32) -> Option<Vec<u8>> {
    Some(scaled(sign, false, px)?.into_raw())
}

/// The same in one colour, as a PNG file, for macOS.
#[cfg(any(target_os = "macos", test))]
pub fn plain(sign: Sign, px: u32) -> Option<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    scaled(sign, true, px)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Sign; 4] = [Sign::None, Sign::Asks, Sign::Working, Sign::Failed];

    #[test]
    fn the_signs_differ_in_shape_and_not_in_colour_alone() {
        // In one colour only the shape is left: at the smallest size any two still differ in many points.
        let shapes = ALL.map(|s| scaled(s, true, 16).expect("a picture").pixels().map(|p| p.0[3]).collect::<Vec<_>>());
        for (n, a) in shapes.iter().enumerate() {
            for b in &shapes[n + 1..] {
                let differ = a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 100).count();
                assert!(differ >= 12, "{differ} points");
            }
        }
        for sign in ALL {
            let plain = scaled(sign, true, 36).expect("a picture");
            assert!(plain.pixels().all(|p| p.0[..3] == [0, 0, 0]), "black and its alpha alone");
        }
    }

    #[test]
    fn each_size_is_as_large_as_it_says() {
        for px in [16, 22, 64] {
            assert_eq!(points(Sign::Asks, px).map(|p| p.len()), Some((px * px * 4) as usize));
        }
        assert!(plain(Sign::None, 36).is_some_and(|png| png.starts_with(b"\x89PNG")));
    }
}
