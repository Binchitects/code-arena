//! A stranger's words as they may be shown: what is hidden in them is written out, not dropped, so that the person sees
//! that something was hidden there; and whether a name is made to be taken for another.

/// Whether a character shows nothing on a screen, or turns round what stands beside it. `before`: the character it
/// follows. The two joiners belong to the writing of many languages and to emoji, so they are hidden ones only after a
/// plain letter, a space or nothing.
pub fn hides(c: char, before: Option<char>) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{200c}' | '\u{200d}' => before.is_none_or(|b| b.is_ascii() || hides(b, None)),
        // They pick how the character before them looks: one after a letter, or a row of them, carries something else.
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

/// The hidden characters of a text, each by its number with how often it is there. A mark at the very start that only
/// says how a file is written, and the ends of lines written as Windows does, are not counted.
pub fn hidden(text: &str) -> Vec<(char, usize)> {
    let mut found: Vec<(char, usize)> = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let mut before = None;
    for c in text.chars() {
        if hides(c, before) {
            match found.iter_mut().find(|(f, _)| *f == c) {
                Some((_, n)) => *n += 1,
                None => found.push((c, 1)),
            }
        }
        before = Some(c);
    }
    found
}

/// A text of several lines as it is shown: each hidden character as `<U+202E>`.
pub fn block(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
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

/// A text as one line of at most `most` characters, what is hidden in it written out.
pub fn line(text: &str, most: usize) -> String {
    let words = text.split(['\n', '\r', '\t']).map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ");
    let shown = block(&words);
    if shown.chars().count() <= most {
        return shown;
    }
    let mut cut: String = shown.chars().take(most.saturating_sub(1)).collect();
    cut.push('\u{2026}');
    cut
}

/// Whether a name could be taken for another: the same but for its capitals and dashes, for letters and digits that look
/// alike, or for one letter (in names of five letters and more). A name is not like itself.
pub fn alike(a: &str, b: &str) -> bool {
    if a == b {
        return false;
    }
    let (x, y) = (skeleton(a), skeleton(b));
    x == y || (x.len() >= 5 && y.len() >= 5 && one_apart(&x, &y))
}

fn skeleton(name: &str) -> Vec<char> {
    let plain: String = name.to_lowercase().chars().filter(|c| !matches!(c, '-' | '_')).collect();
    plain
        .replace("rn", "m")
        .replace("vv", "w")
        .chars()
        .map(|c| match c {
            '0' => 'o',
            '1' | 'i' => 'l',
            '5' => 's',
            c => c,
        })
        .collect()
}

/// Whether one letter added, left out, put for another, or changed over with the next makes one of the other.
fn one_apart(a: &[char], b: &[char]) -> bool {
    let start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[start..], &b[start..]);
    let end = a.iter().rev().zip(b.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[..a.len() - end], &b[..b.len() - end]);
    match (a, b) {
        ([], [_]) | ([_], []) | ([_], [_]) => true,
        ([p, q], [r, s]) => p == s && q == r,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_hidden_in_a_text_is_written_out_and_what_a_language_needs_is_left() {
        assert_eq!(block("a\u{202e}b\u{200b}\n\tc\u{1b}[31m"), "a<U+202E>b<U+200B>\n\tc<U+001B>[31m");
        assert_eq!(line(" two\n lines\r\n", 40), "two lines");
        assert_eq!(line("abcdef", 4), "abc\u{2026}");
        // A joiner inside a Persian word, and inside an emoji, is how they are written.
        let fine = "\u{645}\u{6cc}\u{200c}\u{634}\u{648}\u{62f} \u{1f468}\u{200d}\u{1f4bb} \u{2714}\u{fe0f} 1\u{fe0f}";
        assert_eq!(block(fine), fine);
        assert_eq!(block("ab\u{200d}c"), "ab<U+200D>c");
        assert_eq!(block("a\0b\u{1d173}"), "a<U+0000>b<U+1D173>");
        // Letters of the tags' block say something only a program reads; so does a row of the marks that pick a look.
        assert!(block("x\u{e0041}").contains("<U+E0041>"));
        assert_eq!(hidden("\u{2714}\u{fe0f}\u{fe01}\u{fe02}").len(), 2);
        assert_eq!(hidden("\u{feff}a\r\nb\u{200b}\u{200b}"), vec![('\u{200b}', 2)]);
    }

    #[test]
    fn a_name_made_to_be_taken_for_another_is_found() {
        for (a, b) in [
            ("code-review", "code_review"),
            ("Kit", "kit"),
            ("forrnat", "format"),
            ("too1s", "tools"),
            ("database", "databse"),
            ("database", "databaes"),
            ("release", "releases"),
        ] {
            assert!(alike(a, b) && alike(b, a), "{a} {b}");
        }
        for (a, b) in [("kit", "kit"), ("kit", "fit"), ("tidy", "tiny"), ("release", "review"), ("debug", "deploy")] {
            assert!(!alike(a, b), "{a} {b}");
        }
    }
}
