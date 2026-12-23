use sample::wrap::{centred, indent, wrap};

#[test]
fn a_line_is_filled_to_its_width_and_no_further() {
    assert_eq!(wrap("one two three", 7), ["one two", "three"]);
    assert_eq!(wrap("one two three", 6), ["one", "two", "three"]);
    assert_eq!(wrap("a  bb\nccc", 80), ["a bb ccc"]);
}

#[test]
fn a_long_word_stands_alone_and_no_words_are_no_lines() {
    assert_eq!(wrap("a extraordinary b", 5), ["a", "extraordinary", "b"]);
    assert!(wrap("  ", 5).is_empty());
}

#[test]
fn text_in_the_middle() {
    assert_eq!(centred("ab", 5), " ab  ");
    assert_eq!(centred("ab", 6), "  ab  ");
    assert_eq!(centred("abc", 3), "abc");
    assert_eq!(centred("abcd", 3), "abcd");
}

#[test]
fn the_common_indent_passes_over_blank_lines() {
    assert_eq!(indent(&["    a", "", "  b", " "]), 2);
    assert_eq!(indent(&[]), 0);
}
