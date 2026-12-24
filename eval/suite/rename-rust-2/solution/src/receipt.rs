//! What is printed at the till.

use crate::basket::{Basket, sum_cents};

pub fn footer(basket: &Basket) -> String {
    let all = sum_cents(basket);
    format!("total {}.{:02}", all / 100, all % 100)
}

/// A basket of one line, as `sum_cents` sees it.
pub fn single(name: &str, cents: u32) -> u32 {
    let mut b = Basket::default();
    b.take_line(name, 1, cents);
    sum_cents(&b)
}
