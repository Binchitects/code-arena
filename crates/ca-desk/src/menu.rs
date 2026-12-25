//! The icon's menu as Linux' desktops ask for it (`com.canonical.dbusmenu`): every row has a number and a set of
//! properties, and a press comes back as an event with the number.
//!
//! A number belongs to one row for as long as that row is there and is never given to another one: a desktop may
//! press a row of a menu that has changed since, and then nothing else may be done in its place.
//!
//! A row that keeps its number and reads otherwise is said by itself ([`Menu::changed`]): Ubuntu's desktop reads a
//! row whose number it knows only once, and would show its first words for ever.

use crate::item::{Answer, refused};
use crate::wire::Value;
use crate::{Heard, Item};

pub const PATH: &str = "/MenuBar";
pub const INTERFACE: &str = "com.canonical.dbusmenu";

/// The menu and the numbers its rows were given.
#[derive(Debug)]
pub struct Menu {
    /// Grows with every change.
    pub revision: u32,
    last: i32,
    rows: Vec<Row>,
    /// The rows that kept their numbers and read otherwise since the last [`Menu::set`].
    other: Vec<Other>,
}

/// One row that reads otherwise: its number, what it says now, and the names of what it says no longer.
#[derive(Debug)]
struct Other {
    number: i32,
    now: Vec<(&'static str, Value)>,
    gone: Vec<&'static str>,
}

#[derive(Debug)]
struct Row {
    number: i32,
    /// Which of those with the same name it is, counted from the top (the lines between groups have none).
    nth: usize,
    item: Item,
}

/// All that a row says of itself.
fn told(item: &Item) -> Vec<(&'static str, Value)> {
    match item {
        Item::Line => vec![("type", "separator".into()), ("visible", Value::Bool(true))],
        Item::Row { text, on, ticked, .. } => {
            let mut all = vec![
                // One `_` underlines the letter after it.
                ("label", Value::Text(text.replace('_', "__"))),
                ("enabled", Value::Bool(*on)),
                ("visible", Value::Bool(true)),
            ];
            if let Some(ticked) = ticked {
                all.push(("toggle-type", "checkmark".into()));
                all.push(("toggle-state", Value::I32(i32::from(*ticked))));
            }
            all
        }
    }
}

fn name(item: &Item) -> Option<&str> {
    match item {
        Item::Line => None,
        Item::Row { id, .. } => Some(id),
    }
}

impl Menu {
    pub fn new(items: Vec<Item>) -> Menu {
        let mut menu = Menu { revision: 0, last: 0, rows: Vec::new(), other: Vec::new() };
        menu.set(items);
        menu
    }

    /// Other rows; false when they are the same.
    pub fn set(&mut self, items: Vec<Item>) -> bool {
        self.other.clear();
        if self.revision > 0 && self.rows.iter().map(|r| &r.item).eq(&items) {
            return false;
        }
        let mut rows: Vec<Row> = Vec::with_capacity(items.len());
        for item in items {
            let nth = rows.iter().filter(|r| name(&r.item) == name(&item)).count();
            let before = self.rows.iter().find(|r| r.nth == nth && name(&r.item) == name(&item));
            if let Some(before) = before.filter(|b| b.item != item) {
                let (was, mut now) = (told(&before.item), told(&item));
                let gone = was.iter().map(|(n, _)| *n).filter(|n| now.iter().all(|(m, _)| m != n)).collect();
                now.retain(|said| !was.contains(said));
                self.other.push(Other { number: before.number, now, gone });
            }
            let number = before.map(|r| r.number).unwrap_or_else(|| {
                self.last = self.last.checked_add(1).unwrap_or(1);
                self.last
            });
            rows.push(Row { number, nth, item });
        }
        self.rows = rows;
        self.revision = self.revision.checked_add(1).unwrap_or(1);
        true
    }

    /// What `ItemsPropertiesUpdated` says after a [`Menu::set`], `a(ia{sv})` and `a(ias)`; none when every row that
    /// is still there reads as before.
    pub fn changed(&self) -> Option<Vec<Value>> {
        let now = self.other.iter().filter(|o| !o.now.is_empty());
        let now = now.map(|o| Value::Struct(vec![Value::I32(o.number), Value::named(o.now.clone())]));
        let gone = self.other.iter().filter(|o| !o.gone.is_empty()).map(|o| {
            let names = o.gone.iter().map(|n| Value::from(*n)).collect();
            Value::Struct(vec![Value::I32(o.number), Value::List("s".into(), names)])
        });
        let said = vec![Value::List("(ia{sv})".into(), now.collect()), Value::List("(ias)".into(), gone.collect())];
        if self.other.is_empty() { None } else { Some(said) }
    }

    fn row(&self, number: i32) -> Option<&Row> {
        self.rows.iter().find(|r| r.number == number)
    }

    /// A row's properties, only those named when some are; none for a number that is no row's.
    fn properties(&self, number: i32, names: &[Value]) -> Option<Vec<(&'static str, Value)>> {
        let all = match (number, self.row(number).map(|r| &r.item)) {
            (0, _) => vec![("children-display", "submenu".into())],
            (_, None) => return None,
            (_, Some(item)) => told(item),
        };
        let wanted = |name: &str| names.is_empty() || names.iter().any(|n| matches!(n, Value::Text(n) if n == name));
        Some(all.into_iter().filter(|(name, _)| wanted(name)).collect())
    }

    /// `(ia{sv}av)`: a row, its properties and what is under it.
    fn layout(&self, number: i32, deep: i32, names: &[Value]) -> Option<Value> {
        let properties = Value::named(self.properties(number, names)?);
        let under: Vec<Value> = match (number, deep) {
            (0, d) if d != 0 => {
                self.rows.iter().filter_map(|r| self.layout(r.number, 0, names)).map(Value::any).collect()
            }
            _ => Vec::new(),
        };
        Some(Value::Struct(vec![Value::I32(number), properties, Value::List("v".into(), under)]))
    }

    /// The menu's own properties.
    pub fn all(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("Version", Value::U32(3)),
            ("TextDirection", "ltr".into()),
            ("Status", "normal".into()),
            ("IconThemePath", Value::List("s".into(), Vec::new())),
        ]
    }

    /// Answers one of the menu's methods; what was pressed goes to `heard`.
    pub fn answer(&self, method: &str, given: &[Value], heard: &mut Vec<Heard>) -> Answer {
        let gone = |number: &i32| refused("org.freedesktop.DBus.Error.InvalidArgs", &format!("no row {number}"));
        match (method, given) {
            ("GetLayout", [Value::I32(number), Value::I32(deep), Value::List(_, names)]) => {
                let layout = self.layout(*number, *deep, names).ok_or_else(|| gone(number))?;
                Ok(vec![Value::U32(self.revision), layout])
            }
            ("GetGroupProperties", [Value::List(_, numbers), Value::List(_, names)]) => {
                let all: Vec<i32> = [0].into_iter().chain(self.rows.iter().map(|r| r.number)).collect();
                let asked: Vec<i32> = if numbers.is_empty() { all } else { whole(numbers) };
                // The same one asked for a thousand times is answered once.
                let mut told = std::collections::HashSet::new();
                let asked = asked.into_iter().filter(|n| told.insert(*n));
                let one = |n: i32| {
                    let properties = Value::named(self.properties(n, names)?);
                    Some(Value::Struct(vec![Value::I32(n), properties]))
                };
                Ok(vec![Value::List("(ia{sv})".into(), asked.filter_map(one).collect())])
            }
            ("GetProperty", [Value::I32(number), Value::Text(name)]) => {
                let properties = self.properties(*number, &[]).ok_or_else(|| gone(number))?;
                let found = properties.into_iter().find(|(n, _)| n == name).map(|(_, v)| v);
                let none = || refused("org.freedesktop.DBus.Error.InvalidArgs", &format!("no property {name}"));
                Ok(vec![found.ok_or_else(none)?.any()])
            }
            ("Event", [Value::I32(number), Value::Text(what), Value::Any(_), Value::U32(_)]) => {
                if !self.event(*number, what, heard) {
                    return Err(gone(number));
                }
                Ok(Vec::new())
            }
            ("EventGroup", [Value::List(_, events)]) => {
                let mut unknown = Vec::new();
                for event in events {
                    let Value::Struct(event) = event else { continue };
                    if let [Value::I32(number), Value::Text(what), ..] = event.as_slice()
                        && !self.event(*number, what, heard)
                    {
                        unknown.push(Value::I32(*number));
                    }
                }
                Ok(vec![Value::List("i".into(), unknown)])
            }
            // Whether it must be read again before it is shown: a change is always said at once.
            ("AboutToShow", [Value::I32(number)]) => {
                if *number != 0 && self.row(*number).is_none() {
                    return Err(gone(number));
                }
                Ok(vec![Value::Bool(false)])
            }
            ("AboutToShowGroup", [Value::List(_, numbers)]) => {
                let unknown = whole(numbers).into_iter().filter(|n| *n != 0 && self.row(*n).is_none());
                let unknown = unknown.map(Value::I32).collect();
                Ok(vec![Value::List("i".into(), Vec::new()), Value::List("i".into(), unknown)])
            }
            _ => Err(refused(
                "org.freedesktop.DBus.Error.UnknownMethod",
                &format!("no method {method} that takes this in {INTERFACE}"),
            )),
        }
    }

    /// One event; false when there is no such row. Only a press on a row that can be pressed means something.
    fn event(&self, number: i32, what: &str, heard: &mut Vec<Heard>) -> bool {
        let row = self.row(number);
        if let ("clicked", Some(Row { item: Item::Row { id, on: true, .. }, .. })) = (what, row) {
            heard.push(Heard::Chosen(id.clone()));
        }
        number == 0 || row.is_some()
    }
}

fn whole(numbers: &[Value]) -> Vec<i32> {
    numbers.iter().filter_map(|n| if let Value::I32(n) = n { Some(*n) } else { None }).collect()
}

/// What the menu can be asked, for those who look first.
pub const DESCRIBED: &str = r#"<interface name="com.canonical.dbusmenu">
<property name="Version" type="u" access="read"/>
<property name="TextDirection" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="IconThemePath" type="as" access="read"/>
<method name="GetLayout"><arg type="i" name="parentId" direction="in"/><arg type="i" name="recursionDepth" direction="in"/><arg type="as" name="propertyNames" direction="in"/><arg type="u" name="revision" direction="out"/><arg type="(ia{sv}av)" name="layout" direction="out"/></method>
<method name="GetGroupProperties"><arg type="ai" name="ids" direction="in"/><arg type="as" name="propertyNames" direction="in"/><arg type="a(ia{sv})" name="properties" direction="out"/></method>
<method name="GetProperty"><arg type="i" name="id" direction="in"/><arg type="s" name="name" direction="in"/><arg type="v" name="value" direction="out"/></method>
<method name="Event"><arg type="i" name="id" direction="in"/><arg type="s" name="eventId" direction="in"/><arg type="v" name="data" direction="in"/><arg type="u" name="timestamp" direction="in"/></method>
<method name="EventGroup"><arg type="a(isvu)" name="events" direction="in"/><arg type="ai" name="idErrors" direction="out"/></method>
<method name="AboutToShow"><arg type="i" name="id" direction="in"/><arg type="b" name="needUpdate" direction="out"/></method>
<method name="AboutToShowGroup"><arg type="ai" name="ids" direction="in"/><arg type="ai" name="updatesNeeded" direction="out"/><arg type="ai" name="idErrors" direction="out"/></method>
<signal name="ItemsPropertiesUpdated"><arg type="a(ia{sv})" name="updatedProps"/><arg type="a(ias)" name="removedProps"/></signal>
<signal name="LayoutUpdated"><arg type="u" name="revision"/><arg type="i" name="parent"/></signal>
</interface>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Item {
        Item::Row { id: id.into(), text: id.to_uppercase(), on: true, ticked: None }
    }

    fn ask(menu: &Menu, method: &str, given: &[Value]) -> (Answer, Vec<Heard>) {
        let mut heard = Vec::new();
        (menu.answer(method, given, &mut heard), heard)
    }

    fn press(number: i32) -> [Value; 4] {
        [Value::I32(number), "clicked".into(), Value::I32(0).any(), Value::U32(0)]
    }

    fn names(of: &[&str]) -> Value {
        Value::List("s".into(), of.iter().map(|n| (*n).into()).collect())
    }

    #[test]
    fn the_whole_menu_is_told_in_one_answer() {
        let ticked = Item::Row { id: "login".into(), text: "Start_at & login".into(), on: false, ticked: Some(true) };
        let menu = Menu::new(vec![row("pet"), Item::Line, ticked]);
        let (answer, _) = ask(&menu, "GetLayout", &[Value::I32(0), Value::I32(-1), names(&[])]);
        let one = |n: i32, properties: Vec<(&'static str, Value)>| {
            Value::Struct(vec![Value::I32(n), Value::named(properties), Value::List("v".into(), vec![])]).any()
        };
        let rows = vec![
            one(1, vec![("label", "PET".into()), ("enabled", Value::Bool(true)), ("visible", Value::Bool(true))]),
            one(2, vec![("type", "separator".into()), ("visible", Value::Bool(true))]),
            one(
                3,
                vec![
                    ("label", "Start__at & login".into()),
                    ("enabled", Value::Bool(false)),
                    ("visible", Value::Bool(true)),
                    ("toggle-type", "checkmark".into()),
                    ("toggle-state", Value::I32(1)),
                ],
            ),
        ];
        let root = Value::named([("children-display", "submenu".into())]);
        let layout = Value::Struct(vec![Value::I32(0), root, Value::List("v".into(), rows)]);
        assert_eq!(answer, Ok(vec![Value::U32(1), layout.clone()]));
        assert_eq!(crate::wire::signature(&[layout]), "(ia{sv}av)");
    }

    #[test]
    fn a_desktop_that_asks_in_two_steps_gets_the_same() {
        // Ubuntu's: the shape first, with two properties by name, then all of the rows it found.
        let menu = Menu::new(vec![row("pet"), Item::Line]);
        let shape = [Value::I32(0), Value::I32(-1), names(&["type", "children-display"])];
        let Ok(answer) = ask(&menu, "GetLayout", &shape).0 else { panic!("no layout") };
        let [_, Value::Struct(root)] = answer.as_slice() else { panic!("{answer:?}") };
        let Value::List(_, rows) = &root[2] else { panic!("{root:?}") };
        let first = Value::Struct(vec![Value::I32(1), Value::named([]), Value::List("v".into(), vec![])]);
        assert_eq!(rows[0], first.any());
        let asked = [1, 1, 2, 77].map(Value::I32).to_vec();
        let Ok(answer) = ask(&menu, "GetGroupProperties", &[Value::List("i".into(), asked), names(&[])]).0 else {
            panic!("no properties")
        };
        let [Value::List(of, told)] = answer.as_slice() else { panic!("{answer:?}") };
        assert_eq!((of.as_str(), told.len()), ("(ia{sv})", 2), "each once, and none for a row that is not there");
        let label = ask(&menu, "GetProperty", &[Value::I32(1), "label".into()]).0;
        assert_eq!(label, Ok(vec![Value::from("PET").any()]));
        assert!(ask(&menu, "GetProperty", &[Value::I32(1), "nothing".into()]).0.is_err());
    }

    #[test]
    fn a_press_is_heard_only_from_a_row_that_can_be_pressed() {
        let off = Item::Row { id: "off".into(), text: "x".into(), on: false, ticked: None };
        let menu = Menu::new(vec![row("pet"), Item::Line, off]);
        assert_eq!(ask(&menu, "Event", &press(1)), (Ok(vec![]), vec![Heard::Chosen("pet".into())]));
        assert_eq!(ask(&menu, "Event", &press(2)), (Ok(vec![]), vec![]));
        assert_eq!(ask(&menu, "Event", &press(3)), (Ok(vec![]), vec![]));
        let (answer, heard) = ask(&menu, "Event", &press(9));
        assert!(answer.is_err() && heard.is_empty());
        let opened = [Value::I32(0), "opened".into(), Value::I32(0).any(), Value::U32(0)];
        assert_eq!(ask(&menu, "Event", &opened), (Ok(vec![]), vec![]));
        // Many at once.
        let group = [press(1), press(9)].map(|e| Value::Struct(e.to_vec())).to_vec();
        let (answer, heard) = ask(&menu, "EventGroup", &[Value::List("(isvu)".into(), group)]);
        assert_eq!(answer, Ok(vec![Value::List("i".into(), vec![Value::I32(9)])]));
        assert_eq!(heard, [Heard::Chosen("pet".into())]);
        // The wrong types are no press.
        assert!(ask(&menu, "Event", &[Value::I32(1), "clicked".into()]).0.is_err());
    }

    #[test]
    fn a_row_that_went_never_gives_its_number_to_another() {
        let mut menu = Menu::new(vec![row("a"), row("b"), row("c")]);
        assert!(!menu.set(vec![row("a"), row("b"), row("c")]), "nothing changed");
        assert_eq!(menu.revision, 1);
        // Pressed where "b" was, after the menu changed: nothing, and not "c".
        assert!(menu.set(vec![row("c"), row("d"), row("a")]));
        assert_eq!(menu.revision, 2);
        let (answer, heard) = ask(&menu, "Event", &press(2));
        assert!(answer.is_err() && heard.is_empty());
        assert_eq!(ask(&menu, "Event", &press(3)).1, [Heard::Chosen("c".into())]);
        assert_eq!(ask(&menu, "Event", &press(4)).1, [Heard::Chosen("d".into())]);
        // Back again: a new number.
        assert!(menu.set(vec![row("b")]));
        assert_eq!(ask(&menu, "Event", &press(5)).1, [Heard::Chosen("b".into())]);
    }

    #[test]
    fn a_row_that_keeps_its_number_and_reads_otherwise_is_said_by_itself() {
        let login = |on| Item::Row { id: "login".into(), text: "Start_at Login".into(), on: true, ticked: on };
        let mut menu = Menu::new(vec![row("a"), login(Some(false)), row("b")]);
        assert_eq!(menu.changed(), None, "a first menu is read whole");
        // The tick alone; the row that went and the one that came are the layout's to say.
        assert!(menu.set(vec![row("a"), login(Some(true)), row("c")]));
        let now = Value::Struct(vec![Value::I32(2), Value::named([("toggle-state", Value::I32(1))])]);
        let none = || Value::List("(ias)".into(), vec![]);
        assert_eq!(menu.changed(), Some(vec![Value::List("(ia{sv})".into(), vec![now]), none()]));
        // No tick any more: what it said of one is taken back by name.
        assert!(menu.set(vec![row("a"), login(None), row("c")]));
        let names = Value::List("s".into(), vec!["toggle-type".into(), "toggle-state".into()]);
        let gone = Value::Struct(vec![Value::I32(2), names]);
        assert_eq!(
            menu.changed(),
            Some(vec![Value::List("(ia{sv})".into(), vec![]), Value::List("(ias)".into(), vec![gone])])
        );
        // Only the order is other: no row reads otherwise. And the same again says nothing, nor repeats.
        assert!(menu.set(vec![login(None), row("a"), row("c")]));
        assert_eq!(menu.changed(), None);
        assert!(!menu.set(vec![login(None), row("a"), row("c")]));
        assert_eq!(menu.changed(), None);
    }

    #[test]
    fn two_rows_of_one_name_and_two_lines_are_told_apart() {
        let menu = Menu::new(vec![Item::Line, row("a"), Item::Line, row("a")]);
        let numbers: Vec<i32> = menu.rows.iter().map(|r| r.number).collect();
        assert_eq!(numbers, [1, 2, 3, 4]);
    }
}
