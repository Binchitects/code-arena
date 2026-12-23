use sample::intervals::{Interval, merged};

fn i(start: i64, end: i64) -> Interval {
    Interval { start, end }
}

#[test]
fn an_interval_does_not_end_before_it_starts() {
    assert_eq!(Interval::new(2, 5), Some(i(2, 5)));
    assert_eq!(Interval::new(2, 2), Some(i(2, 2)));
    assert_eq!(Interval::new(5, 2), None);
}

#[test]
fn its_length_and_what_it_holds() {
    assert_eq!(i(2, 5).length(), 3);
    let held: Vec<i64> = (0..8).filter(|n| i(2, 5).holds(*n)).collect();
    assert_eq!(held, [2, 3, 4]);
}

#[test]
fn an_overlap_is_never_empty() {
    assert_eq!(i(1, 5).overlap(&i(3, 9)), Some(i(3, 5)));
    assert_eq!(i(1, 3).overlap(&i(3, 9)), None);
    assert_eq!(i(1, 2).overlap(&i(3, 9)), None);
}

#[test]
fn intervals_that_touch_are_merged() {
    assert_eq!(merged(&[i(5, 7), i(1, 3), i(3, 4), i(2, 3)]), [i(1, 4), i(5, 7)]);
    assert_eq!(merged(&[i(1, 9), i(2, 3)]), [i(1, 9)]);
}
