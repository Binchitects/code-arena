use crate::percent::percent;

/// The tax on an amount, in cents.
pub fn tax_of(cents: u64, rate: u64) -> u64 {
    percent(cents, rate)
}

pub fn with_tax(cents: u64, rate: u64) -> u64 {
    cents + tax_of(cents, rate)
}
