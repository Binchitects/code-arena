use crate::percent::percent;

/// What is left of an amount after a discount.
pub fn after_discount(cents: u64, rate: u64) -> u64 {
    cents - percent(cents, rate)
}
