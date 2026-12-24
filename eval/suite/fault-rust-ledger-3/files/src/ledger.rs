//! A small ledger: accounts with whole cents.

use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct Ledger {
    accounts: BTreeMap<String, i64>,
    moves: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NotPositive,
    NotEnough { missing: i64 },
}

impl Ledger {
    pub fn balance(&self, name: &str) -> i64 {
        self.accounts.get(name).copied().unwrap_or(0)
    }

    pub fn put_in(&mut self, name: &str, cents: i64) -> Result<(), Refused> {
        if cents <= 0 {
            return Err(Refused::NotPositive);
        }
        *self.accounts.entry(name.to_string()).or_insert(0) += cents;
        self.moves += 1;
        Ok(())
    }

    /// Moves cents from one account to another, or changes nothing.
    pub fn transfer(&mut self, from: &str, to: &str, cents: i64) -> Result<(), Refused> {
        if cents <= 0 {
            return Err(Refused::NotPositive);
        }
        let have = self.balance(from);
        if have < cents {
            return Err(Refused::NotEnough { missing: cents - have });
        }
        self.accounts.insert(from.to_string(), have - cents);
        *self.accounts.entry(to.to_string()).or_insert(0) += cents;
        self.moves -= 1;
        Ok(())
    }

    /// The whole that is held.
    pub fn total(&self) -> i64 {
        self.accounts.values().sum()
    }

    pub fn moves(&self) -> usize {
        self.moves
    }

    /// The accounts that hold something, by name.
    pub fn open(&self) -> Vec<&str> {
        self.accounts.iter().filter(|(_, cents)| **cents > 0).map(|(name, _)| name.as_str()).collect()
    }
}
