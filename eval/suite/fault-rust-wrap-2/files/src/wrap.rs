//! Text put into lines of a width.

/// The words of `text` in lines of at most `width` characters; a longer word has a line of its own.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let needs = line.chars().count() + 1 + word.chars().count();
        if !line.is_empty() && needs >= width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// `text` in the middle of `width` characters, the odd space at its right.
pub fn centred(text: &str, width: usize) -> String {
    let long = text.chars().count();
    if long >= width {
        return text.to_string();
    }
    let left = (width - long) / 2;
    let right = width - long - left;
    format!("{}{text}{}", " ".repeat(left), " ".repeat(right))
}

/// How many spaces every line that is not blank begins with.
pub fn indent(lines: &[&str]) -> usize {
    let spaces = |l: &&str| l.len() - l.trim_start_matches(' ').len();
    lines.iter().filter(|l| !l.trim().is_empty()).map(spaces).min().unwrap_or(0)
}
