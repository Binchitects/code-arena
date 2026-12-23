//! What stands on a shelf: a part of its own, with names of its own.

#[derive(Default)]
pub struct Shelf {
    pub boards: Vec<u32>,
}

impl Shelf {
    pub fn add_line(&mut self, cents: u32) {
        self.boards.push(cents);
    }

    pub fn sum_cents(&self) -> u32 {
        self.boards.iter().sum()
    }
}
