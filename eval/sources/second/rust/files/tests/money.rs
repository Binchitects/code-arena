use sample::discount::after_discount;
use sample::invoice::{tax_of, with_tax};

#[test]
fn tax_rounds_half_a_cent_up() {
    assert_eq!(tax_of(250, 5), 13);
    assert_eq!(tax_of(249, 5), 12);
    assert_eq!(with_tax(250, 5), 263);
}

#[test]
fn a_discount_rounds_down() {
    assert_eq!(after_discount(250, 5), 238);
    assert_eq!(after_discount(199, 50), 100);
}
