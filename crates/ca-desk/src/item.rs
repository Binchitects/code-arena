//! The icon as Linux' desktops ask for it (`org.kde.StatusNotifierItem`): properties they read, methods they call when
//! it is pressed, and signals that say what is to be read again. And what every object of a program must answer
//! (its properties by the common interface, what it can be asked, whether it is there).
//!
//! Any program of the same person can call these, as it could move the pointer: nothing that asks for the person's
//! yes may ever be a row of the menu.

use std::sync::Arc;

use crate::menu::{self, Menu};
use crate::picture;
use crate::wire::{Message, Value};
use crate::{Heard, Item, Look, Sign};

pub const PATH: &str = "/StatusNotifierItem";
pub const INTERFACE: &str = "org.kde.StatusNotifierItem";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The program's name as a desktop shows it, and the one it knows it by.
const TITLE: &str = "Code Arena";
const ID: &str = "code-arena";

/// What is answered to a call: values, or an error by its name and in words.
pub type Answer = Result<Vec<Value>, (&'static str, String)>;

pub fn refused(name: &'static str, words: &str) -> (&'static str, String) {
    (name, words.into())
}

/// All a desktop can see of us.
#[derive(Debug)]
pub struct Face {
    look: Look,
    /// The picture in its sizes, `a(iiay)`: made when the sign changes, asked for often.
    drawn: Arc<Value>,
    pub menu: Menu,
}

/// A signal to be sent: where from, its interface, its name, and what it says.
pub type Signal = (&'static str, &'static str, &'static str, Vec<Value>);

impl Face {
    pub fn new(look: Look, items: Vec<Item>) -> Face {
        Face { drawn: Arc::new(drawn(look.sign)), look, menu: Menu::new(items) }
    }

    /// Another look, another menu: the signals that say what changed, and none when nothing did.
    pub fn set(&mut self, look: Look, items: Vec<Item>) -> Vec<Signal> {
        let mut out: Vec<Signal> = Vec::new();
        let before = std::mem::replace(&mut self.look, look);
        if before.sign != self.look.sign {
            self.drawn = Arc::new(drawn(self.look.sign));
        }
        if before != self.look {
            // The words are read out with the picture, so it is new with them too.
            out.push((PATH, INTERFACE, "NewIcon", vec![]));
            out.push((PATH, INTERFACE, "NewAttentionIcon", vec![]));
            out.push((PATH, INTERFACE, "NewToolTip", vec![]));
        }
        let status = status(self.look.sign);
        if status != self::status(before.sign) {
            out.push((PATH, INTERFACE, "NewStatus", vec![status.into()]));
        }
        if self.menu.set(items) {
            out.push((
                menu::PATH,
                menu::INTERFACE,
                "LayoutUpdated",
                vec![Value::U32(self.menu.revision), Value::I32(0)],
            ));
            // After the layout: a desktop that reads a row it knows only once (Ubuntu's) takes these words for it,
            // open or closed.
            if let Some(changed) = self.menu.changed() {
                out.push((menu::PATH, menu::INTERFACE, "ItemsPropertiesUpdated", changed));
            }
        }
        out
    }

    fn all(&self) -> Vec<(&'static str, Value)> {
        let none = || Value::List("(iiay)".into(), Vec::new());
        // A tooltip may be read as a page's text there, and the words may hold a folder's name.
        let words = self.look.words.replace('<', "‹").replace('>', "›");
        vec![
            ("Category", "ApplicationStatus".into()),
            ("Id", ID.into()),
            ("Title", TITLE.into()),
            ("Status", status(self.look.sign).into()),
            ("WindowId", Value::I32(0)),
            ("IconThemePath", "".into()),
            ("IconName", "".into()),
            ("IconPixmap", (*self.drawn).clone()),
            ("IconAccessibleDesc", self.look.words.as_str().into()),
            ("OverlayIconName", "".into()),
            ("OverlayIconPixmap", none()),
            ("AttentionIconName", "".into()),
            ("AttentionIconPixmap", (*self.drawn).clone()),
            ("AttentionAccessibleDesc", self.look.words.as_str().into()),
            ("AttentionMovieName", "".into()),
            ("ToolTip", Value::Struct(vec!["".into(), none(), TITLE.into(), Value::Text(words)])),
            // A press is ours to hear where the desktop gives it; the menu is on the other button.
            ("ItemIsMenu", Value::Bool(false)),
            ("Menu", Value::Path(menu::PATH.into())),
        ]
    }

    fn properties(&self, path: &str, interface: &str) -> Option<Vec<(&'static str, Value)>> {
        match (path, interface) {
            (PATH, INTERFACE) => Some(self.all()),
            (menu::PATH, menu::INTERFACE) => Some(self.menu.all()),
            _ => None,
        }
    }

    /// Answers a call. What the person did by it is in `heard`.
    pub fn answer(&self, call: &Message, heard: &mut Vec<Heard>) -> Answer {
        let (path, method) = (call.path.as_str(), call.member.as_str());
        // A call may leave the interface out; the object's own is meant then.
        let interface = match (call.interface.as_str(), path) {
            ("", PATH) => INTERFACE,
            ("", menu::PATH) => menu::INTERFACE,
            (given, _) => given,
        };
        match interface {
            "org.freedesktop.DBus.Peer" if method == "Ping" => return Ok(Vec::new()),
            "org.freedesktop.DBus.Introspectable" if method == "Introspect" => {
                return described(path).map(|text| vec![Value::Text(text)]).ok_or_else(|| no_object(path));
            }
            PROPERTIES => return self.property(path, method, &call.body),
            _ => {}
        }
        match (path, interface) {
            (menu::PATH, menu::INTERFACE) => self.menu.answer(method, &call.body, heard),
            (PATH, INTERFACE) => match method {
                "Activate" => {
                    heard.push(Heard::Pressed);
                    Ok(Vec::new())
                }
                // The desktop shows the menu itself, and the wheel and the middle button mean nothing here.
                "ContextMenu" | "SecondaryActivate" | "Scroll" | "ProvideXdgActivationToken" => Ok(Vec::new()),
                _ => Err(no_method(method, interface)),
            },
            (PATH | menu::PATH, _) => Err(no_method(method, interface)),
            _ => Err(no_object(path)),
        }
    }

    fn property(&self, path: &str, method: &str, given: &[Value]) -> Answer {
        let interface = match given.first() {
            Some(Value::Text(interface)) => interface.as_str(),
            _ => return Err(no_method(method, PROPERTIES)),
        };
        let all = self.properties(path, interface).ok_or_else(|| {
            refused("org.freedesktop.DBus.Error.UnknownInterface", &format!("no interface {interface} at {path}"))
        })?;
        match (method, given.get(1)) {
            ("GetAll", None) => Ok(vec![Value::named(all)]),
            ("Get", Some(Value::Text(name))) => {
                let found = all.into_iter().find(|(n, _)| n == name).map(|(_, value)| vec![value.any()]);
                let none = || {
                    refused("org.freedesktop.DBus.Error.UnknownProperty", &format!("no property {name} in {interface}"))
                };
                found.ok_or_else(none)
            }
            ("Set", Some(_)) => Err(refused("org.freedesktop.DBus.Error.PropertyReadOnly", "nothing can be set here")),
            _ => Err(no_method(method, PROPERTIES)),
        }
    }
}

fn no_method(method: &str, interface: &str) -> (&'static str, String) {
    refused("org.freedesktop.DBus.Error.UnknownMethod", &format!("no method {method} in {interface}"))
}

fn no_object(path: &str) -> (&'static str, String) {
    refused("org.freedesktop.DBus.Error.UnknownObject", &format!("nothing at {path}"))
}

/// A question brings the icon out of a desktop's folded-away ones.
fn status(sign: Sign) -> &'static str {
    match sign {
        Sign::Asks => "NeedsAttention",
        Sign::None | Sign::Working | Sign::Failed => "Active",
    }
}

/// The picture in the sizes that desktops show, each point as alpha, red, green, blue.
fn drawn(sign: Sign) -> Value {
    let one = |(px, mut points): (u32, Vec<u8>)| {
        points.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.rotate_right(1));
        Value::Struct(vec![Value::I32(px as i32), Value::I32(px as i32), Value::Bytes(points)])
    };
    let sizes = picture::points(sign, &[16, 22, 24, 32, 44, 48, 64]);
    Value::List("(iiay)".into(), sizes.into_iter().map(one).collect())
}

/// What an object can be asked, in the bus' own words. `Activate` is answered but not named: Ubuntu's desktop looks
/// here for it, and where it is named the menu waits for a second press before it opens.
fn described(path: &str) -> Option<String> {
    const COMMON: &str = r#"<interface name="org.freedesktop.DBus.Introspectable"><method name="Introspect"><arg type="s" direction="out"/></method></interface>
<interface name="org.freedesktop.DBus.Peer"><method name="Ping"/></interface>
"#;
    const READ: &str = r#"<interface name="org.freedesktop.DBus.Properties">
<method name="Get"><arg type="s" name="interface" direction="in"/><arg type="s" name="name" direction="in"/><arg type="v" direction="out"/></method>
<method name="GetAll"><arg type="s" name="interface" direction="in"/><arg type="a{sv}" direction="out"/></method>
<method name="Set"><arg type="s" name="interface" direction="in"/><arg type="s" name="name" direction="in"/><arg type="v" name="value" direction="in"/></method>
</interface>
"#;
    const ITEM: &str = r#"<interface name="org.kde.StatusNotifierItem">
<property name="Category" type="s" access="read"/>
<property name="Id" type="s" access="read"/>
<property name="Title" type="s" access="read"/>
<property name="Status" type="s" access="read"/>
<property name="WindowId" type="i" access="read"/>
<property name="IconThemePath" type="s" access="read"/>
<property name="IconName" type="s" access="read"/>
<property name="IconPixmap" type="a(iiay)" access="read"/>
<property name="IconAccessibleDesc" type="s" access="read"/>
<property name="OverlayIconName" type="s" access="read"/>
<property name="OverlayIconPixmap" type="a(iiay)" access="read"/>
<property name="AttentionIconName" type="s" access="read"/>
<property name="AttentionIconPixmap" type="a(iiay)" access="read"/>
<property name="AttentionAccessibleDesc" type="s" access="read"/>
<property name="AttentionMovieName" type="s" access="read"/>
<property name="ToolTip" type="(sa(iiay)ss)" access="read"/>
<property name="ItemIsMenu" type="b" access="read"/>
<property name="Menu" type="o" access="read"/>
<method name="ContextMenu"><arg type="i" name="x" direction="in"/><arg type="i" name="y" direction="in"/></method>
<method name="SecondaryActivate"><arg type="i" name="x" direction="in"/><arg type="i" name="y" direction="in"/></method>
<method name="Scroll"><arg type="i" name="delta" direction="in"/><arg type="s" name="orientation" direction="in"/></method>
<signal name="NewIcon"/>
<signal name="NewAttentionIcon"/>
<signal name="NewToolTip"/>
<signal name="NewStatus"><arg type="s" name="status"/></signal>
</interface>
"#;
    let inside = match path {
        "/" => format!(r#"{COMMON}<node name="{}"/><node name="{}"/>"#, &PATH[1..], &menu::PATH[1..]),
        PATH => format!("{COMMON}{READ}{ITEM}"),
        menu::PATH => format!("{COMMON}{READ}{}", menu::DESCRIBED),
        _ => return None,
    };
    Some(format!("<node>\n{inside}</node>\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::signature;

    fn face(sign: Sign) -> Face {
        Face::new(Look { sign, words: "Two <b> wait".into() }, vec![Item::Line])
    }

    fn ask(face: &Face, path: &str, interface: &str, member: &str, body: Vec<Value>) -> (Answer, Vec<Heard>) {
        let mut heard = Vec::new();
        let call = Message {
            serial: 1,
            path: path.into(),
            interface: interface.into(),
            member: member.into(),
            body,
            ..Message::default()
        };
        (face.answer(&call, &mut heard), heard)
    }

    #[test]
    fn every_property_is_what_the_description_says_it_is() {
        let face = face(Sign::Asks);
        for (path, interface) in [(PATH, INTERFACE), (menu::PATH, menu::INTERFACE)] {
            let text = described(path).expect("described");
            let all = face.properties(path, interface).expect("properties");
            assert_eq!(text.matches("<property ").count(), all.len());
            for (name, value) in all {
                let kind = signature(std::slice::from_ref(&value));
                assert!(text.contains(&format!(r#"<property name="{name}" type="{kind}" access="read"/>"#)), "{name}");
                assert_eq!(
                    ask(&face, path, PROPERTIES, "Get", vec![interface.into(), name.into()]).0,
                    Ok(vec![value.any()])
                );
            }
        }
        assert!(described("/other").is_none());
    }

    #[test]
    fn what_ubuntus_desktop_waits_for_is_there() {
        // It shows no icon without `Id` and `Menu`, and opens the menu at once only where `Activate` is not named.
        let face = face(Sign::None);
        let (all, _) = ask(&face, PATH, PROPERTIES, "GetAll", vec![INTERFACE.into()]);
        let Ok([Value::List(of, entries)]) = all.as_deref() else { panic!("{all:?}") };
        assert_eq!(of, "{sv}");
        let has = |name: &str, value: Value| entries.contains(&Value::Entry(Box::new((name.into(), value.any()))));
        assert!(has("Id", "code-arena".into()) && has("Menu", Value::Path("/MenuBar".into())));
        assert!(!described(PATH).expect("described").contains("\"Activate\""));
        assert_eq!(
            ask(&face, PATH, INTERFACE, "Activate", vec![Value::I32(1), Value::I32(2)]),
            (Ok(vec![]), vec![Heard::Pressed])
        );
        assert_eq!(ask(&face, PATH, "", "Activate", vec![]).1, [Heard::Pressed]);
    }

    #[test]
    fn what_is_not_there_is_refused_by_the_name_of_its_error() {
        let face = face(Sign::None);
        let error = |path: &str, interface: &str, member: &str, body: Vec<Value>| {
            ask(&face, path, interface, member, body).0.expect_err("refused").0.rsplit('.').next().expect("a name")
        };
        assert_eq!(error("/x", "a.b", "Do", vec![]), "UnknownObject");
        assert_eq!(error(PATH, INTERFACE, "Do", vec![]), "UnknownMethod");
        assert_eq!(error(PATH, PROPERTIES, "Get", vec![INTERFACE.into(), "Nothing".into()]), "UnknownProperty");
        assert_eq!(error(PATH, PROPERTIES, "Get", vec!["a.b".into(), "Id".into()]), "UnknownInterface");
        assert_eq!(error(PATH, PROPERTIES, "Get", vec![]), "UnknownMethod");
        let set = vec![INTERFACE.into(), "Id".into(), Value::from("x").any()];
        assert_eq!(error(PATH, PROPERTIES, "Set", set), "PropertyReadOnly");
        assert_eq!(error(menu::PATH, menu::INTERFACE, "GetLayout", vec![]), "UnknownMethod");
        assert_eq!(ask(&face, "/", "org.freedesktop.DBus.Peer", "Ping", vec![]).0, Ok(vec![]));
    }

    #[test]
    fn only_what_changed_is_said() {
        let mut face = face(Sign::None);
        let look = |sign, words: &str| Look { sign, words: words.into() };
        let names = |signals: Vec<Signal>| signals.into_iter().map(|s| s.2).collect::<Vec<_>>();
        assert_eq!(names(face.set(look(Sign::None, "Two <b> wait"), vec![Item::Line])), [] as [&str; 0]);
        assert_eq!(
            names(face.set(look(Sign::Working, "x"), vec![Item::Line])),
            ["NewIcon", "NewAttentionIcon", "NewToolTip"]
        );
        let asks = face.set(look(Sign::Asks, "x"), vec![Item::Line]);
        assert_eq!(asks.last(), Some(&(PATH, INTERFACE, "NewStatus", vec!["NeedsAttention".into()])));
        let menu = face.set(look(Sign::Asks, "x"), vec![]);
        assert_eq!(menu, [(menu::PATH, menu::INTERFACE, "LayoutUpdated", vec![Value::U32(2), Value::I32(0)])]);
    }

    /// The menu as Ubuntu's desktop keeps it (its extension's dbusMenu.js, read on 26.04): of a changed menu it asks
    /// the rows' numbers alone, reads all of a row only when its number is new to it, and for a row it knows already
    /// takes what `ItemsPropertiesUpdated` says and nothing else.
    #[derive(Default)]
    struct Ubuntus {
        rows: std::collections::HashMap<i32, Vec<(String, Value)>>,
        order: Vec<i32>,
    }

    impl Ubuntus {
        fn pairs(named: &Value) -> Vec<(String, Value)> {
            let Value::List(_, entries) = named else { panic!("{named:?}") };
            let one = |entry: &Value| match entry {
                Value::Entry(pair) => match &**pair {
                    (Value::Text(name), Value::Any(value)) => (name.clone(), (**value).clone()),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            };
            entries.iter().map(one).collect()
        }

        fn put(&mut self, number: i32, name: String, value: Option<Value>) {
            let row = self.rows.entry(number).or_default();
            row.retain(|(n, _)| *n != name);
            row.extend(value.map(|v| (name, v)));
        }

        fn hear(&mut self, face: &Face, signals: Vec<Signal>) {
            for (_, _, name, body) in signals {
                match (name, body.as_slice()) {
                    ("LayoutUpdated", _) => self.layout(face),
                    ("ItemsPropertiesUpdated", [Value::List(_, changed), Value::List(_, removed)]) => {
                        for row in changed.iter().chain(removed) {
                            let Value::Struct(row) = row else { panic!("{row:?}") };
                            let [Value::I32(number), what] = row.as_slice() else { panic!("{row:?}") };
                            if !self.rows.contains_key(number) {
                                continue;
                            }
                            match what {
                                Value::List(of, names) if of == "s" => {
                                    for name in names {
                                        let Value::Text(name) = name else { panic!("{name:?}") };
                                        self.put(*number, name.clone(), None);
                                    }
                                }
                                named => {
                                    Ubuntus::pairs(named).into_iter().for_each(|(n, v)| self.put(*number, n, Some(v)));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        fn layout(&mut self, face: &Face) {
            let two = Value::List("s".into(), vec!["type".into(), "children-display".into()]);
            let (bar, menu) = (menu::PATH, menu::INTERFACE);
            let answer = ask(face, bar, menu, "GetLayout", vec![Value::I32(0), Value::I32(-1), two]).0.expect("layout");
            let [_, Value::Struct(root)] = answer.as_slice() else { panic!("{answer:?}") };
            let Value::List(_, under) = &root[2] else { panic!("{root:?}") };
            let mut new = Vec::new();
            self.order.clear();
            for row in under {
                let Value::Any(row) = row else { panic!("{row:?}") };
                let Value::Struct(row) = &**row else { panic!("{row:?}") };
                let [Value::I32(number), named, _] = row.as_slice() else { panic!("{row:?}") };
                self.order.push(*number);
                if self.rows.contains_key(number) {
                    Ubuntus::pairs(named).into_iter().for_each(|(n, v)| self.put(*number, n, Some(v)));
                } else {
                    self.rows.insert(*number, Vec::new());
                    new.push(Value::I32(*number));
                }
            }
            self.rows.retain(|number, _| self.order.contains(number));
            if new.is_empty() {
                return;
            }
            let all = vec![Value::List("i".into(), new), Value::List("s".into(), vec![])];
            let answer = ask(face, bar, menu, "GetGroupProperties", all).0.expect("properties");
            let [Value::List(_, told)] = answer.as_slice() else { panic!("{answer:?}") };
            for row in told {
                let Value::Struct(row) = row else { panic!("{row:?}") };
                let [Value::I32(number), named] = row.as_slice() else { panic!("{row:?}") };
                self.rows.insert(*number, Ubuntus::pairs(named));
            }
        }

        /// What a person reads: `-` a line, `(…)` a row that cannot be pressed, `[x]` one that is on.
        fn read(&self) -> Vec<String> {
            let one = |number: &i32| {
                let row = &self.rows[number];
                let get = |name: &str| row.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
                if get("type") == Some("separator".into()) {
                    return "-".to_string();
                }
                let Some(Value::Text(label)) = get("label") else { panic!("{row:?}") };
                match (get("enabled"), get("toggle-type"), get("toggle-state")) {
                    (Some(Value::Bool(false)), ..) => format!("({label})"),
                    (_, Some(_), Some(Value::I32(on))) => format!("[{}] {label}", if on == 1 { "x" } else { " " }),
                    _ => label,
                }
            };
            self.order.iter().map(one).collect()
        }
    }

    #[test]
    fn a_desktop_that_reads_a_known_row_only_once_is_told_what_changed_in_it() {
        use crate::pet::{Now, Waits};
        let waits = |n: usize| (1..=n).map(|n| Waits { id: n.to_string(), text: format!("arena: {n}") }).collect();
        let mut now = Now { at_login: Some(false), ..Now::default() };
        let mut face = Face::new(now.look(), now.items());
        let mut ubuntus = Ubuntus::default();
        ubuntus.layout(&face);
        assert_eq!(ubuntus.read()[..3], ["Show the Pet", "-", "(Nothing waits for you)"]);
        // The same rows with other words, another tick, one that can be pressed no longer, and a tick that goes.
        let steps: [&dyn Fn(&mut Now); 6] = [
            &|now| now.shown = true,
            &|now| now.at_login = Some(true),
            &|now| now.waits = waits(7),
            &|now| now.name = "Anar".into(),
            &|now| (now.waits, now.at_login) = (waits(1), None),
            &|now| (now.waits, now.shown, now.at_login) = (Vec::new(), false, Some(false)),
        ];
        for step in steps {
            step(&mut now);
            let signals = face.set(now.look(), now.items());
            for (path, _, name, body) in &signals {
                if *name == "ItemsPropertiesUpdated" {
                    assert_eq!((*path, signature(body).as_str()), (menu::PATH, "a(ia{sv})a(ias)"));
                }
            }
            ubuntus.hear(&face, signals);
            // One that reads the whole menu for the first time sees the same.
            let mut fresh = Ubuntus::default();
            fresh.layout(&face);
            assert_eq!(ubuntus.read(), fresh.read());
        }
        assert_eq!(ubuntus.read()[..3], ["Show Anar", "-", "(Nothing waits for you)"]);
        // Nothing changed: nothing is said.
        assert!(face.set(now.look(), now.items()).is_empty());
    }

    #[test]
    fn words_with_a_tag_in_them_are_no_tag_in_the_tooltip() {
        let tip = ask(&face(Sign::None), PATH, PROPERTIES, "Get", vec![INTERFACE.into(), "ToolTip".into()]).0;
        assert!(format!("{tip:?}").contains("Two ‹b› wait"), "{tip:?}");
    }

    #[test]
    fn the_picture_is_alpha_first() {
        let Value::List(_, sizes) = drawn(Sign::None) else { panic!("no list") };
        let Value::Struct(first) = &sizes[0] else { panic!("no picture") };
        let [Value::I32(16), Value::I32(16), Value::Bytes(points)] = first.as_slice() else { panic!("{first:?}") };
        assert_eq!(points.len(), 16 * 16 * 4);
        // The corner is empty, and the tile's middle is whole and dark blue.
        assert_eq!(points[0], 0);
        let middle = &points[(8 * 16 + 8) * 4..][..4];
        assert!(middle[0] == 255 && middle[3] > middle[1], "{middle:?}");
    }
}
