//! What the pet's icon shows and offers: its words, the sign on it and the rows of its menu, worked out from plain
//! facts, and what a chosen row means. The menu is the system's own, so a screen reader reads what waits here.
//!
//! No row answers a question: any program of the person's can press a tray's row (on Linux by the session bus), and
//! a yes is given only where the question is shown whole. [`Asked::Waits`] shows it.

use crate::{Item, Look, Sign};

/// The facts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// What the pet is called; empty: "the Pet".
    pub name: String,
    /// The pet is on the screen.
    pub shown: bool,
    /// What waits for the person's word, the first to be answered first.
    pub waits: Vec<Waits>,
    /// How many are at work.
    pub working: usize,
    /// Something ended badly and was not looked at yet.
    pub failed: bool,
    /// Whether it starts at login; none where this system or this copy of the program cannot.
    pub at_login: Option<bool>,
    /// A newer version is known, which the running program keeps from being installed.
    pub newer: Option<String>,
}

/// One question that waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waits {
    /// What [`Asked::Waits`] says of it.
    pub id: String,
    /// Where and what, in a few words: "arena: may it run a command?".
    pub text: String,
}

/// What a chosen row asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Asked {
    /// Show the pet, or hide it when it is shown.
    Pet,
    /// Show this question.
    Waits(String),
    /// Bring Code Arena's window.
    Open,
    /// Start at login, or no longer.
    Login,
    Quit,
    /// Quit, so that the newer version can be installed.
    QuitForNewer,
}

/// Questions shown by name; the rest is a number.
const MOST_WAITS: usize = 5;

const WAITS: &str = "waits:";

impl Now {
    /// The most urgent state gives the sign.
    pub fn look(&self) -> Look {
        let (sign, says) = match (self.waits.len(), self.failed, self.working) {
            (1, ..) => (Sign::Asks, "1 question waits for you".to_string()),
            (n @ 2.., ..) => (Sign::Asks, format!("{n} questions wait for you")),
            (0, true, _) => (Sign::Failed, "something failed".into()),
            (0, false, 1) => (Sign::Working, "1 task at work".into()),
            (0, false, n @ 2..) => (Sign::Working, format!("{n} tasks at work")),
            (0, false, 0) => (Sign::None, "nothing is at work".into()),
        };
        Look { sign, words: format!("Code Arena: {says}") }
    }

    pub fn items(&self) -> Vec<Item> {
        let row = |id: &str, text: String| Item::Row { id: id.into(), text, on: true, ticked: None };
        let said = |text: String| Item::Row { id: String::new(), text, on: false, ticked: None };
        let name = if self.name.trim().is_empty() { "the Pet" } else { self.name.trim() };
        // First, since on some desktops a press on the icon opens the menu and nothing else.
        let mut items = vec![row("pet", format!("{} {name}", if self.shown { "Hide" } else { "Show" })), Item::Line];
        for w in self.waits.iter().take(MOST_WAITS) {
            items.push(row(&format!("{WAITS}{}", w.id), w.text.clone()));
        }
        match self.waits.len() {
            0 => items.push(said("Nothing waits for you".into())),
            n if n > MOST_WAITS => items.push(said(format!("and {} more", n - MOST_WAITS))),
            _ => {}
        }
        items.push(Item::Line);
        items.push(row("open", "Open Code Arena".into()));
        if let Some(on) = self.at_login {
            items.push(Item::Row { id: "login".into(), text: "Start at Login".into(), on: true, ticked: Some(on) });
        }
        items.push(Item::Line);
        items.push(row("quit", format!("Quit {name}")));
        if let Some(newer) = &self.newer {
            items.push(row("update", format!("Quit {name} and Update to {newer}")));
        }
        items
    }
}

/// What the row [`crate::Heard::Chosen`] names asks for; none for one that is not of this menu.
pub fn asked(id: &str) -> Option<Asked> {
    Some(match id {
        "pet" => Asked::Pet,
        "open" => Asked::Open,
        "login" => Asked::Login,
        "quit" => Asked::Quit,
        "update" => Asked::QuitForNewer,
        _ => Asked::Waits(id.strip_prefix(WAITS)?.into()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waits(n: usize) -> Vec<Waits> {
        (1..=n).map(|n| Waits { id: n.to_string(), text: format!("arena: question {n}") }).collect()
    }

    /// The menu as lines: `-` a line between groups, `(…)` a row that cannot be pressed, `[x]` one that is on.
    fn told(now: &Now) -> Vec<String> {
        let one = |item: Item| match item {
            Item::Line => "-".to_string(),
            Item::Row { text, on: false, .. } => format!("({text})"),
            Item::Row { text, ticked: Some(on), .. } => format!("[{}] {text}", if on { "x" } else { " " }),
            Item::Row { text, .. } => text,
        };
        now.items().into_iter().map(one).collect()
    }

    #[test]
    fn at_rest_the_menu_brings_the_pet_and_the_window() {
        let now = Now { at_login: Some(false), ..Now::default() };
        let want = ["Show the Pet", "-", "(Nothing waits for you)", "-", "Open Code Arena", "[ ] Start at Login", "-"];
        assert_eq!(told(&now)[..7], want);
        assert_eq!(told(&now)[7..], ["Quit the Pet"]);
        assert_eq!(now.look(), Look { sign: Sign::None, words: "Code Arena: nothing is at work".into() });
    }

    #[test]
    fn what_waits_is_named_and_the_rest_counted() {
        let now = Now {
            name: "Anar".into(),
            shown: true,
            waits: waits(7),
            working: 2,
            failed: true,
            newer: Some("2.12.1".into()),
            ..Now::default()
        };
        let menu = told(&now);
        assert_eq!(menu[..4], ["Hide Anar", "-", "arena: question 1", "arena: question 2"]);
        assert_eq!(
            menu[7..],
            ["(and 2 more)", "-", "Open Code Arena", "-", "Quit Anar", "Quit Anar and Update to 2.12.1"]
        );
        assert_eq!(now.look().sign, Sign::Asks, "a question before a failure, and that before work");
        assert_eq!(now.look().words, "Code Arena: 7 questions wait for you");
        assert_eq!(Now { waits: vec![], ..now.clone() }.look().sign, Sign::Failed);
        assert_eq!(Now { waits: vec![], failed: false, ..now }.look().words, "Code Arena: 2 tasks at work");
    }

    #[test]
    fn every_row_that_can_be_pressed_means_something_and_none_says_yes() {
        let now = Now { waits: waits(2), at_login: Some(true), newer: Some("3".into()), ..Now::default() };
        let pressed: Vec<Asked> = now
            .items()
            .iter()
            .filter_map(|i| if let Item::Row { id, on: true, .. } = i { Some(asked(id).expect("known")) } else { None })
            .collect();
        let shows = |id: &str| Asked::Waits(id.into());
        use Asked::{Login, Open, Pet, Quit, QuitForNewer};
        assert_eq!(pressed, [Pet, shows("1"), shows("2"), Open, Login, Quit, QuitForNewer]);
        assert_eq!(asked(""), None);
        assert_eq!(asked("allow"), None);
    }
}
