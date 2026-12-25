//! Which names and words of a pack are taken: a file's path as every system takes it, an id, a colour, and words cut
//! to one line with what is hidden in them written out. The rules are the catalogues' (`catalogue::fetch::fits`,
//! `catalogue::text` in `ca-cli`, where a test holds the two alike).

/// The folder names every system refuses, or takes for a device.
fn device(stem: &str) -> bool {
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || stem.strip_prefix("com").or(stem.strip_prefix("lpt")).is_some_and(|n| {
            n.chars().count() == 1 && n.chars().all(|c| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³'))
        })
}

/// Whether a path of a pack (its parts joined by `/`) can be a file's on every system, and inside its folder; else why
/// not.
pub fn fits(path: &str) -> Result<(), &'static str> {
    if path.len() > 300 {
        return Err("Its name is too long.");
    }
    if path.contains(char::REPLACEMENT_CHARACTER) || path.contains(['\n', '\t']) || shown(path) != path {
        return Err("Its name has hidden characters.");
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err("Its name leads out of the pack.");
        }
        let low = part.to_ascii_lowercase();
        if low == ".git" || low.starts_with("git~") {
            return Err("It is git's own folder.");
        }
        if part.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) || part.ends_with(['.', ' ']) {
            return Err("Its name is one that not every system takes.");
        }
        if device(low.split('.').next().unwrap_or("").trim_end()) {
            return Err("Its name is a device's.");
        }
    }
    Ok(())
}

/// Whether this is a pack's id (or a publisher's): one word of small letters, digits, `-` and `_`, 64 at most, that can
/// be a folder's name.
pub fn is_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && !device(id)
}

/// A colour as a pack or a person writes it (`#b3202a`, `#fff`), as `#` and six small digits.
pub fn color(text: &str) -> Option<String> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let low = hex.to_ascii_lowercase();
    match low.len() {
        6 => Some(format!("#{low}")),
        3 => Some(low.chars().fold(String::from("#"), |s, c| format!("{s}{c}{c}"))),
        _ => None,
    }
}

/// The parts of a colour [`color`] gave.
pub fn rgb(color: &str) -> Option<[u8; 3]> {
    let n = u32::from_str_radix(color.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    let [_, r, g, b] = n.to_be_bytes();
    Some([r, g, b])
}

/// Whether a character shows nothing on a screen, or turns round what stands beside it. `before`: the character it
/// follows (the joiners belong to the writing of many languages, Persian among them).
pub fn hides(c: char, before: Option<char>) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{200c}' | '\u{200d}' => before.is_none_or(|b| b.is_ascii() || hides(b, None)),
        '\u{fe00}'..='\u{fe0f}' => {
            before.is_none_or(|b| b.is_ascii_alphabetic() || b.is_whitespace() || matches!(b, '\u{fe00}'..='\u{fe0f}'))
        }
        '\u{ad}'
        | '\u{34f}'
        | '\u{61c}'
        | '\u{115f}'
        | '\u{1160}'
        | '\u{17b4}'
        | '\u{17b5}'
        | '\u{180b}'..='\u{180f}'
        | '\u{200b}'
        | '\u{200e}'
        | '\u{200f}'
        | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}'
        | '\u{3164}'
        | '\u{feff}'
        | '\u{ffa0}'
        | '\u{fff9}'..='\u{fffb}'
        | '\u{1d173}'..='\u{1d17a}'
        | '\u{e0000}'..='\u{e0fff}' => true,
        c => c.is_control(),
    }
}

/// A text with each hidden character written out as `<U+202E>`.
fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    for c in text.chars() {
        if hides(c, before) {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
        before = Some(c);
    }
    out
}

/// A pack's words as they may be shown: one line of at most `most` characters, what is hidden in them written out.
pub fn line(text: &str, most: usize) -> String {
    let words = text.split(['\n', '\r', '\t']).map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let shown = shown(&words);
    if shown.chars().count() <= most {
        return shown;
    }
    let mut cut: String = shown.chars().take(most.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_that_leads_out_or_is_a_file_on_one_system_only_does_not_fit() {
        for good in ["pet.json", "idle/1.svg", "art/انار.png", "a-b_c.1.svg"] {
            assert_eq!(fits(good), Ok(()), "{good}");
        }
        for bad in
            ["../a", "a/../b", "/a", "a//b", "", "a\\b", "c:x", "con", "NUL.svg", "a.", "a ", ".git/x", "a\u{202e}b"]
        {
            assert!(fits(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_id_is_one_small_word_and_a_colour_six_digits() {
        assert!(is_id("anar") && is_id("my-pet_2"));
        for bad in ["", "Anar", "a.b", "a b", "انار", "con", &"a".repeat(65)] {
            assert!(!is_id(bad), "{bad:?}");
        }
        assert_eq!(color("#FFf"), Some("#ffffff".into()));
        assert_eq!(color(" #B3202A "), Some("#b3202a".into()));
        assert_eq!((color("red"), color("#12345"), color("#ééé")), (None, None, None));
        assert_eq!(rgb("#b3202a"), Some([0xb3, 0x20, 0x2a]));
    }

    #[test]
    fn words_are_one_line_cut_and_show_what_was_hidden_in_them() {
        assert_eq!(line("  a\n  b ", 40), "a b");
        assert_eq!(line("Allow\u{202e}x", 40), "Allow<U+202E>x");
        assert_eq!(line("می\u{200c}خواهم", 40), "می\u{200c}خواهم", "Persian's own joiner is no hidden one");
        assert_eq!(line(&"a".repeat(50), 40).chars().count(), 40);
    }
}
