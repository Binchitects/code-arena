use sample::shelf::Shelf;

#[test]
fn a_shelf_keeps_its_own_names() {
    let mut s = Shelf::default();
    s.add_line(3);
    s.add_line(4);
    assert_eq!(s.sum_cents(), 7);
}
