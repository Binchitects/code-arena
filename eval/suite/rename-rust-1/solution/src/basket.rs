//! What a customer carries.

#[derive(Default)]
pub struct Basket {
    lines: Vec<(String, u32, u32)>,
}

impl Basket {
    pub fn add_line(&mut self, name: &str, count: u32, cents: u32) {
        self.lines.push((name.to_string(), count, cents));
    }

    /// The names in the order they went in.
    pub fn names(&self) -> Vec<&str> {
        self.lines.iter().map(|(n, _, _)| n.as_str()).collect()
    }
}

/// What a basket costs, in cents.
pub fn price_in_cents(basket: &Basket) -> u32 {
    basket.lines.iter().map(|(_, count, cents)| count * cents).sum()
}
