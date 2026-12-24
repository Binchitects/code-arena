//! What is printed at the till.

use crate::basket::{Basket, price_in_cents};

pub fn footer(basket: &Basket) -> String {
    let all = price_in_cents(basket);
    format!("total {}.{:02}", all / 100, all % 100)
}

/// A basket of one line, as `price_in_cents` sees it.
pub fn single(name: &str, cents: u32) -> u32 {
    let mut b = Basket::default();
    b.add_line(name, 1, cents);
    price_in_cents(&b)
}
