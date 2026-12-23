//! Parts of a whole number of cents.

/// So many percent of `cents`, rounded down.
pub fn percent(cents: u64, rate: u64) -> u64 {
    cents * rate / 100
}
