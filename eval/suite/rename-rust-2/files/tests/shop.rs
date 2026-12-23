use sample::basket::{Basket, sum_cents};
use sample::receipt::{footer, single};

#[test]
fn a_basket_is_summed() {
    let mut b = Basket::default();
    b.take_line("tea", 2, 150);
    b.take_line("cup", 1, 405);
    assert_eq!(sum_cents(&b), 705);
    assert_eq!(b.names(), ["tea", "cup"]);
    assert_eq!(footer(&b), "total 7.05");
}

#[test]
fn a_basket_of_one() {
    assert_eq!(single("tea", 150), 150);
}
