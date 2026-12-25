//! D-Bus messages as bytes: written in little endian, read in both. What is read comes from other programs, so all of
//! it is measured before it is believed: a message of [`MOST`] bytes at most, [`DEEP`] values in one another at most,
//! and whatever does not hold to the protocol is a [`Bad`], never a panic.
//!
//! <https://dbus.freedesktop.org/doc/dbus-specification.html>

/// The largest message read. The bus itself allows 128 MB; nothing said to a tray icon is near this.
pub const MOST: usize = 1 << 20;
/// How deep arrays, structures and variants may lie in one another.
pub const DEEP: usize = 8;

/// Why a message is no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bad(pub &'static str);

impl std::fmt::Display for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "a malformed message on the session bus: {}", self.0)
    }
}

impl From<Bad> for std::io::Error {
    fn from(bad: Bad) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, bad.to_string())
    }
}

/// One value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Byte(u8),
    Bool(bool),
    I16(i16),
    U16(u16),
    I32(i32),
    U32(u32),
    I64(i64),
    U64(u64),
    F64(f64),
    Text(String),
    Path(String),
    Sig(String),
    /// An array of bytes, which would be dear as a [`Value::List`].
    Bytes(Vec<u8>),
    /// An array: the type of what is in it, and that.
    List(String, Vec<Value>),
    Struct(Vec<Value>),
    /// What a dictionary (an array of these) is made of.
    Entry(Box<(Value, Value)>),
    /// A variant: a value that brings its type along.
    Any(Box<Value>),
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.into())
    }
}

impl Value {
    pub fn any(self) -> Value {
        Value::Any(Box::new(self))
    }

    /// `a{sv}`: the names of things and what they are.
    pub fn named(items: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        let entry = |(name, value): (&str, Value)| Value::Entry(Box::new((name.into(), value.any())));
        Value::List("{sv}".into(), items.into_iter().map(entry).collect())
    }

    /// Its type, added to `out`.
    fn sign(&self, out: &mut String) {
        match self {
            Value::Byte(_) => out.push('y'),
            Value::Bool(_) => out.push('b'),
            Value::I16(_) => out.push('n'),
            Value::U16(_) => out.push('q'),
            Value::I32(_) => out.push('i'),
            Value::U32(_) => out.push('u'),
            Value::I64(_) => out.push('x'),
            Value::U64(_) => out.push('t'),
            Value::F64(_) => out.push('d'),
            Value::Text(_) => out.push('s'),
            Value::Path(_) => out.push('o'),
            Value::Sig(_) => out.push('g'),
            Value::Bytes(_) => out.push_str("ay"),
            Value::List(of, _) => {
                out.push('a');
                out.push_str(of);
            }
            Value::Struct(fields) => {
                out.push('(');
                fields.iter().for_each(|f| f.sign(out));
                out.push(')');
            }
            Value::Entry(pair) => {
                out.push('{');
                pair.0.sign(out);
                pair.1.sign(out);
                out.push('}');
            }
            Value::Any(_) => out.push('v'),
        }
    }
}

/// The types of these values, one after another.
pub fn signature(values: &[Value]) -> String {
    let mut out = String::new();
    values.iter().for_each(|v| v.sign(&mut out));
    out
}

/// Where a value of this type may begin: a multiple of this.
fn alignment(kind: u8) -> usize {
    match kind {
        b'n' | b'q' => 2,
        b'b' | b'i' | b'u' | b'h' | b's' | b'o' | b'a' => 4,
        b'x' | b't' | b'd' | b'(' | b'{' => 8,
        _ => 1,
    }
}

fn pad(out: &mut Vec<u8>, to: usize) {
    out.resize(out.len().next_multiple_of(to), 0);
}

/// A text with its length before it and a zero after it. One with a zero inside is no text of D-Bus': the bus would
/// close the connection for it, so the zeroes are left out.
fn write_text(out: &mut Vec<u8>, text: &str) {
    let bytes: Vec<u8> = text.bytes().filter(|b| *b != 0).collect();
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&bytes);
    out.push(0);
}

/// The length of what `fill` writes, before it; `of` is the type of the array's values.
fn write_array(out: &mut Vec<u8>, of: u8, fill: impl FnOnce(&mut Vec<u8>)) {
    pad(out, 4);
    let length = out.len();
    out.extend_from_slice(&[0; 4]);
    pad(out, alignment(of));
    let from = out.len();
    fill(out);
    let bytes = (out.len() - from) as u32;
    out[length..length + 4].copy_from_slice(&bytes.to_le_bytes());
}

fn write(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Byte(n) => out.push(*n),
        Value::Bool(b) => {
            pad(out, 4);
            out.extend_from_slice(&u32::from(*b).to_le_bytes());
        }
        Value::I16(n) => {
            pad(out, 2);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::U16(n) => {
            pad(out, 2);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::I32(n) => {
            pad(out, 4);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::U32(n) => {
            pad(out, 4);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::I64(n) => {
            pad(out, 8);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::U64(n) => {
            pad(out, 8);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::F64(n) => {
            pad(out, 8);
            out.extend_from_slice(&n.to_le_bytes());
        }
        Value::Text(text) | Value::Path(text) => {
            pad(out, 4);
            write_text(out, text);
        }
        Value::Sig(types) => write_signature(out, types),
        Value::Bytes(bytes) => write_array(out, b'y', |out| out.extend_from_slice(bytes)),
        Value::List(of, values) => {
            write_array(out, of.bytes().next().unwrap_or(b'y'), |out| values.iter().for_each(|v| write(out, v)));
        }
        Value::Struct(fields) => {
            pad(out, 8);
            fields.iter().for_each(|f| write(out, f));
        }
        Value::Entry(pair) => {
            pad(out, 8);
            write(out, &pair.0);
            write(out, &pair.1);
        }
        Value::Any(inner) => {
            write_signature(out, &signature(std::slice::from_ref(inner)));
            write(out, inner);
        }
    }
}

/// Types have one byte of length. Ours are short; one that is not is cut, and the bus refuses it.
fn write_signature(out: &mut Vec<u8>, types: &str) {
    let types = &types.as_bytes()[..types.len().min(255)];
    out.push(types.len() as u8);
    out.extend_from_slice(types);
    out.push(0);
}

/// The length of the first whole type in `types`; `deep` is how many it lies in.
fn first_type(types: &[u8], deep: usize) -> Result<usize, Bad> {
    if deep > DEEP {
        return Err(Bad("types too deep in one another"));
    }
    let basic = |kind: Option<&u8>| kind.is_some_and(|k| b"ybnqiuxtdhsog".contains(k));
    match types.first() {
        Some(b'v') => Ok(1),
        kind if basic(kind) => Ok(1),
        Some(b'a') if types.get(1) == Some(&b'{') => {
            if !basic(types.get(2)) {
                return Err(Bad("a dictionary whose key is no simple type"));
            }
            let value = first_type(&types[3..], deep + 1)?;
            match types.get(3 + value) {
                Some(b'}') => Ok(4 + value),
                _ => Err(Bad("a dictionary's type that does not end")),
            }
        }
        Some(b'a') => Ok(1 + first_type(&types[1..], deep + 1)?),
        Some(b'(') => {
            let mut at = 1;
            while types.get(at) != Some(&b')') {
                at += first_type(&types[at..], deep + 1)?;
            }
            if at == 1 { Err(Bad("a structure with nothing in it")) } else { Ok(at + 1) }
        }
        _ => Err(Bad("a type that is none")),
    }
}

/// Reads values from a message; places are counted from its beginning, as the alignment is.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
    /// The other end of the numbers comes first.
    big: bool,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Bad> {
        let end = self.at.checked_add(n).filter(|end| *end <= self.bytes.len()).ok_or(Bad("it ends too soon"))?;
        let taken = &self.bytes[self.at..end];
        self.at = end;
        Ok(taken)
    }

    fn align(&mut self, to: usize) -> Result<(), Bad> {
        let between = self.take(self.at.next_multiple_of(to) - self.at)?;
        if between.iter().any(|b| *b != 0) { Err(Bad("what lies between two values is not empty")) } else { Ok(()) }
    }

    /// The next `N` bytes with the low one first, from where such a number may begin.
    fn number<const N: usize>(&mut self) -> Result<[u8; N], Bad> {
        self.align(N)?;
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        if self.big {
            out.reverse();
        }
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32, Bad> {
        Ok(u32::from_le_bytes(self.number()?))
    }

    fn text(&mut self, bytes: usize) -> Result<String, Bad> {
        let text = std::str::from_utf8(self.take(bytes)?).map_err(|_| Bad("a text that is not UTF-8"))?;
        if text.contains('\0') || self.take(1)? != [0] {
            return Err(Bad("a text that does not end where it says"));
        }
        Ok(text.into())
    }

    fn signature(&mut self) -> Result<String, Bad> {
        let bytes = self.take(1)?[0];
        let types = self.text(bytes.into())?;
        let mut at = 0;
        while at < types.len() {
            at += first_type(&types.as_bytes()[at..], 0)?;
        }
        Ok(types)
    }

    /// One value of the type `types`, which is one whole type; `deep` is how many it lies in.
    fn value(&mut self, types: &[u8], deep: usize) -> Result<Value, Bad> {
        if deep > DEEP {
            return Err(Bad("values too deep in one another"));
        }
        let kind = *types.first().ok_or(Bad("a value without a type"))?;
        Ok(match kind {
            b'y' => Value::Byte(self.take(1)?[0]),
            b'b' => match self.u32()? {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(Bad("neither yes nor no")),
            },
            b'n' => Value::I16(i16::from_le_bytes(self.number()?)),
            b'q' => Value::U16(u16::from_le_bytes(self.number()?)),
            b'i' => Value::I32(i32::from_le_bytes(self.number()?)),
            // A file handed over is a number into a list that nobody sends us.
            b'u' | b'h' => Value::U32(self.u32()?),
            b'x' => Value::I64(i64::from_le_bytes(self.number()?)),
            b't' => Value::U64(u64::from_le_bytes(self.number()?)),
            b'd' => Value::F64(f64::from_le_bytes(self.number()?)),
            b's' => {
                let bytes = self.u32()? as usize;
                Value::Text(self.text(bytes)?)
            }
            b'o' => {
                let bytes = self.u32()? as usize;
                let path = self.text(bytes)?;
                if !is_path(&path) {
                    return Err(Bad("a path that is none"));
                }
                Value::Path(path)
            }
            b'g' => Value::Sig(self.signature()?),
            b'v' => {
                let types = self.signature()?;
                if first_type(types.as_bytes(), 0) != Ok(types.len()) {
                    return Err(Bad("a variant that is not one value"));
                }
                Value::Any(Box::new(self.value(types.as_bytes(), deep + 1)?))
            }
            b'a' => self.array(&types[1..], deep)?,
            b'(' => {
                self.align(8)?;
                let (mut fields, mut at) = (Vec::new(), 1);
                while types.get(at).is_some_and(|k| *k != b')') {
                    let one = first_type(&types[at..], 0)?;
                    fields.push(self.value(&types[at..at + one], deep + 1)?);
                    at += one;
                }
                Value::Struct(fields)
            }
            b'{' => {
                self.align(8)?;
                let one = first_type(types.get(2..).unwrap_or_default(), 0)?;
                let key = self.value(&types[1..2], deep + 1)?;
                Value::Entry(Box::new((key, self.value(&types[2..2 + one], deep + 1)?)))
            }
            _ => return Err(Bad("a type that is none")),
        })
    }

    fn array(&mut self, of: &[u8], deep: usize) -> Result<Value, Bad> {
        let bytes = self.u32()? as usize;
        let kind = *of.first().ok_or(Bad("an array of nothing"))?;
        self.align(alignment(kind))?;
        if kind == b'y' {
            return Ok(Value::Bytes(self.take(bytes)?.to_vec()));
        }
        let end = self.at.checked_add(bytes).filter(|end| *end <= self.bytes.len()).ok_or(Bad("it ends too soon"))?;
        let mut values = Vec::new();
        // Every value takes a byte at least, so this ends.
        while self.at < end {
            // An entry of a dictionary lies as deep as its array.
            values.push(self.value(of, if kind == b'{' { deep } else { deep + 1 })?);
        }
        if self.at != end {
            return Err(Bad("an array that does not end where it says"));
        }
        let of = std::str::from_utf8(of).map_err(|_| Bad("a type that is none"))?;
        Ok(Value::List(of.into(), values))
    }
}

fn is_path(path: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    path == "/" || path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(part))
}

/// What a message is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Call,
    Return,
    Error,
    Signal,
    /// A kind this version does not know, which is to be passed over.
    Other(u8),
}

/// No answer is wanted to this call.
pub const NO_REPLY: u8 = 1;
/// The bus is not to start a program for this call.
pub const NO_START: u8 = 2;

/// One message; what is empty is not said.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub kind: Kind,
    pub flags: u8,
    pub serial: u32,
    pub path: String,
    pub interface: String,
    pub member: String,
    /// The error's name.
    pub error: String,
    /// The call it answers.
    pub answers: Option<u32>,
    pub to: String,
    pub from: String,
    pub body: Vec<Value>,
}

/// The bytes every message begins with, from which its length is known.
pub const HEAD: usize = 16;

impl Message {
    pub fn bytes(&self) -> Vec<u8> {
        let mut body = Vec::new();
        self.body.iter().for_each(|v| write(&mut body, v));
        let kind = match self.kind {
            Kind::Call => 1,
            Kind::Return => 2,
            Kind::Error => 3,
            Kind::Signal => 4,
            Kind::Other(n) => n,
        };
        let mut out = vec![b'l', kind, self.flags, 1];
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&self.serial.to_le_bytes());
        let mut fields = Vec::new();
        let mut field = |code: u8, value: Value| fields.push(Value::Struct(vec![Value::Byte(code), value.any()]));
        if !self.path.is_empty() {
            field(1, Value::Path(self.path.clone()));
        }
        for (code, text) in [(2, &self.interface), (3, &self.member), (4, &self.error), (6, &self.to), (7, &self.from)]
        {
            if !text.is_empty() {
                field(code, Value::Text(text.clone()));
            }
        }
        if let Some(serial) = self.answers {
            field(5, Value::U32(serial));
        }
        if !self.body.is_empty() {
            field(8, Value::Sig(signature(&self.body)));
        }
        write(&mut out, &Value::List("(yv)".into(), fields));
        pad(&mut out, 8);
        out.extend_from_slice(&body);
        out
    }

    /// The whole length of the message that begins with `head`.
    pub fn length(head: &[u8; HEAD]) -> Result<usize, Bad> {
        let mut r = Reader { bytes: head, at: 4, big: big(head[0])? };
        let (body, _serial, fields) = (r.u32()? as usize, r.u32()?, r.u32()? as usize);
        // Each is looked at alone first, so that no sum runs over.
        if body > MOST || fields > MOST {
            return Err(Bad("it is too long"));
        }
        let all = (HEAD + fields).next_multiple_of(8) + body;
        if all > MOST { Err(Bad("it is too long")) } else { Ok(all) }
    }

    /// Reads one whole message, as long as [`Message::length`] says.
    pub fn read(bytes: &[u8]) -> Result<Message, Bad> {
        let head: &[u8; HEAD] = bytes.first_chunk().ok_or(Bad("it ends too soon"))?;
        if Message::length(head)? != bytes.len() {
            return Err(Bad("it is not as long as it says"));
        }
        let mut r = Reader { bytes, at: 4, big: big(head[0])? };
        let mut out = Message { flags: head[2], ..Message::default() };
        out.kind = match head[1] {
            0 => return Err(Bad("a message of no kind")),
            1 => Kind::Call,
            2 => Kind::Return,
            3 => Kind::Error,
            4 => Kind::Signal,
            other => Kind::Other(other),
        };
        if head[3] != 1 {
            return Err(Bad("another version of the protocol"));
        }
        let body = r.u32()? as usize;
        out.serial = r.u32()?;
        if out.serial == 0 {
            return Err(Bad("a message without its number"));
        }
        let Value::List(_, fields) = r.value(b"a(yv)", 0)? else { return Err(Bad("a head without its fields")) };
        let mut types = String::new();
        for field in fields {
            let Value::Struct(field) = field else { continue };
            let Ok([Value::Byte(code), Value::Any(value)]) = <[Value; 2]>::try_from(field) else { continue };
            match (code, *value) {
                (1, Value::Path(v)) => out.path = v,
                (2, Value::Text(v)) => out.interface = v,
                (3, Value::Text(v)) => out.member = v,
                (4, Value::Text(v)) => out.error = v,
                (5, Value::U32(v)) => out.answers = Some(v),
                (6, Value::Text(v)) => out.to = v,
                (7, Value::Text(v)) => out.from = v,
                (8, Value::Sig(v)) => types = v,
                (1..=8, _) => return Err(Bad("a field of the head with another type")),
                // How many files come with it (none can come to us), and what later versions add.
                _ => {}
            }
        }
        let whole = match out.kind {
            Kind::Call => !out.path.is_empty() && !out.member.is_empty(),
            Kind::Signal => !out.path.is_empty() && !out.member.is_empty() && !out.interface.is_empty(),
            Kind::Return => out.answers.is_some(),
            Kind::Error => out.answers.is_some() && !out.error.is_empty(),
            Kind::Other(_) => true,
        };
        if !whole {
            return Err(Bad("a head without what its kind needs"));
        }
        r.align(8)?;
        if bytes.len() - r.at != body {
            return Err(Bad("it is not as long as it says"));
        }
        let (types, mut at) = (types.as_bytes(), 0);
        while at < types.len() {
            let one = first_type(&types[at..], 0)?;
            out.body.push(r.value(&types[at..at + one], 0)?);
            at += one;
        }
        if r.at != bytes.len() {
            return Err(Bad("more in it than its types say"));
        }
        Ok(out)
    }
}

fn big(first: u8) -> Result<bool, Bad> {
    match first {
        b'l' => Ok(false),
        b'B' => Ok(true),
        _ => Err(Bad("numbers in no known order")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_kinds() -> Vec<Value> {
        vec![
            Value::Byte(7),
            Value::Bool(true),
            Value::I16(-2),
            Value::U16(65535),
            Value::I32(-70_000),
            Value::U32(4_000_000_000),
            Value::I64(-5_000_000_000),
            Value::U64(u64::MAX),
            Value::F64(0.5),
            "انار · pomegranate".into(),
            Value::Path("/a/b_1".into()),
            Value::Sig("a{sv}".into()),
            Value::Bytes(vec![1, 2, 3]),
            Value::List("s".into(), vec![]),
            Value::List(
                "(iiay)".into(),
                vec![Value::Struct(vec![Value::I32(1), Value::I32(2), Value::Bytes(vec![9])])],
            ),
            Value::named([("label", "Quit".into()), ("enabled", Value::Bool(false))]),
            Value::Struct(vec![Value::Byte(1), Value::U64(2)]).any(),
        ]
    }

    fn call(body: Vec<Value>) -> Message {
        Message {
            serial: 3,
            path: "/x".into(),
            interface: "a.b".into(),
            member: "Do".into(),
            to: ":1.4".into(),
            from: ":1.5".into(),
            body,
            ..Message::default()
        }
    }

    /// The same message with its numbers the other way round, as a program on another machine's order writes it.
    fn turned(m: &Message) -> Vec<u8> {
        // Written by hand for the one shape it is needed for: a signal's body `(i)` and a text.
        let mut out = vec![b'B', 4, 0, 1];
        let mut body = Vec::new();
        for v in &m.body {
            match v {
                Value::I32(n) => body.extend_from_slice(&n.to_be_bytes()),
                Value::Text(s) => {
                    body.extend_from_slice(&(s.len() as u32).to_be_bytes());
                    body.extend_from_slice(s.as_bytes());
                    body.push(0);
                }
                other => panic!("not needed: {other:?}"),
            }
        }
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&m.serial.to_be_bytes());
        let mut fields = Vec::new();
        for (code, kind, text) in [(1u8, b'o', &m.path), (2, b's', &m.interface), (3, b's', &m.member)] {
            pad(&mut fields, 8);
            fields.extend_from_slice(&[code, 1, kind, 0]);
            fields.extend_from_slice(&(text.len() as u32).to_be_bytes());
            fields.extend_from_slice(text.as_bytes());
            fields.push(0);
        }
        pad(&mut fields, 8);
        fields.extend_from_slice(&[8, 1, b'g', 0, 2]);
        fields.extend_from_slice(b"is\0");
        out.extend_from_slice(&(fields.len() as u32).to_be_bytes());
        out.extend_from_slice(&fields);
        pad(&mut out, 8);
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn what_is_written_is_read_again() {
        let m = call(all_kinds());
        let bytes = m.bytes();
        let head: &[u8; HEAD] = bytes.first_chunk().expect("a head");
        assert_eq!(Message::length(head), Ok(bytes.len()));
        assert_eq!(Message::read(&bytes), Ok(m));
    }

    #[test]
    fn a_call_is_the_bytes_the_specification_asks_for() {
        // Hello, as every client says it, byte by byte.
        let hello =
            Message { serial: 1, path: "/org/freedesktop/DBus".into(), member: "Hello".into(), ..Message::default() };
        let mut want = b"l\x01\x00\x01\x00\x00\x00\x00\x01\x00\x00\x00\x2e\x00\x00\x00".to_vec();
        want.extend_from_slice(b"\x01\x01o\x00\x15\x00\x00\x00/org/freedesktop/DBus\x00\x00\x00");
        want.extend_from_slice(b"\x03\x01s\x00\x05\x00\x00\x00Hello\x00\x00\x00");
        assert_eq!(hello.bytes(), want);
    }

    #[test]
    fn numbers_in_the_other_order_are_read() {
        let m = Message {
            kind: Kind::Signal,
            to: String::new(),
            from: String::new(),
            ..call(vec![Value::I32(-3), "x".into()])
        };
        assert_eq!(Message::read(&turned(&m)), Ok(m));
    }

    #[test]
    fn a_message_too_long_is_refused_from_its_head() {
        let mut head = [0; HEAD];
        head[..4].copy_from_slice(&[b'l', 1, 0, 1]);
        head[8] = 1;
        head[4..8].copy_from_slice(&(MOST as u32 - 16).to_le_bytes());
        assert_eq!(Message::length(&head), Ok(MOST));
        head[4..8].copy_from_slice(&(MOST as u32 - 15).to_le_bytes());
        assert_eq!(Message::length(&head), Err(Bad("it is too long")));
        head[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        head[12..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(Message::length(&head), Err(Bad("it is too long")));
    }

    #[test]
    fn values_too_deep_in_one_another_are_refused() {
        let nested = |n: usize| (0..n).fold(Value::Byte(1), |v, _| v.any());
        assert!(Message::read(&call(vec![nested(DEEP)]).bytes()).is_ok());
        assert!(Message::read(&call(vec![nested(DEEP + 1)]).bytes()).is_err());
        // Far deeper than any stack, written by hand: the reader stops at the limit and does not try.
        let mut far = call(vec![nested(1)]).bytes();
        let body = far.split_off(far.len() - 4);
        assert_eq!(body, [1, b'y', 0, 1]);
        far.extend_from_slice(&b"\x01v\x00".repeat(100_000));
        far.extend_from_slice(&body);
        far[4..8].copy_from_slice(&300_004u32.to_le_bytes());
        assert_eq!(Message::read(&far), Err(Bad("values too deep in one another")));
        let arrays = |n: usize| format!("{}y", "a".repeat(n));
        assert_eq!(first_type(arrays(DEEP).as_bytes(), 0), Ok(DEEP + 1));
        assert!(first_type(arrays(DEEP + 1).as_bytes(), 0).is_err());
        assert!(first_type("(".repeat(200).as_bytes(), 0).is_err());
    }

    #[test]
    fn what_does_not_hold_to_the_protocol_is_refused() {
        let good = call(vec!["x".into(), Value::Bool(true)]).bytes();
        let with = |at: usize, byte: u8| {
            let mut bytes = good.clone();
            bytes[at] = byte;
            Message::read(&bytes)
        };
        let end = good.len();
        assert!(with(0, b'x').is_err(), "no order of numbers");
        assert!(with(1, 0).is_err(), "no kind");
        assert!(with(3, 2).is_err(), "another version");
        assert!(with(8, 0).is_err(), "no number");
        assert!(with(end - 4, 2).is_err(), "a yes that is 2");
        assert!(with(end - 7, 1).is_err(), "a text without its zero");
        assert!(with(end - 5, 1).is_err(), "something between two values");
        assert!(with(end - 8, 0xff).is_err(), "no UTF-8");
        assert!(Message::read(&good[..end - 1]).is_err(), "cut");
        for types in ["a", "()", "(i", "{sv}", "a{vs}", "a{sv", "z", "a{s}", ")"] {
            let m = call(vec![Value::Sig(types.into())]);
            assert!(Message::read(&m.bytes()).is_err(), "{types}");
        }
        for path in ["", "a", "/a/", "//", "/a-b"] {
            assert!(Message::read(&call(vec![Value::Path(path.into())]).bytes()).is_err(), "{path}");
        }
        // A signal needs an interface, an answer the number it answers.
        assert!(
            Message::read(&Message { kind: Kind::Signal, interface: String::new(), ..call(vec![]) }.bytes()).is_err()
        );
        assert!(Message::read(&Message { kind: Kind::Return, ..call(vec![]) }.bytes()).is_err());
        // A kind of a later version is read, and passed over by who asked.
        assert!(Message::read(&Message { kind: Kind::Other(9), ..call(vec![]) }.bytes()).is_ok());
    }

    #[test]
    fn ten_thousand_damaged_messages_do_no_harm() {
        let whole = [
            call(all_kinds()).bytes(),
            call(vec![Value::List(
                "(isvu)".into(),
                vec![Value::Struct(vec![Value::I32(1), "clicked".into(), Value::I32(0).any(), Value::U32(0)])],
            )])
            .bytes(),
            turned(&Message { kind: Kind::Signal, ..call(vec![Value::I32(-3), "x".into()]) }),
        ];
        // The same numbers every time: a failure is found again.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut refused = 0;
        for round in 0..10_000 {
            let mut bytes = whole[round % whole.len()].clone();
            for _ in 0..=next(4) {
                let at = next(bytes.len());
                match next(4) {
                    0 => bytes[at] = next(256) as u8,
                    1 => bytes[at] ^= 1 << next(8),
                    // A length, which is where the harm would be.
                    2 => {
                        let at = at.min(bytes.len().saturating_sub(4));
                        let far = [0xff, 0xff, 0xff, [0xff, 0x7f, 0x01, 0x00][next(4)]];
                        bytes.iter_mut().skip(at).zip(far).for_each(|(b, f)| *b = f);
                    }
                    _ => bytes.truncate(at.max(1)),
                }
            }
            // Read as it is, and once more with a head that says its true length, so that the reader goes further in.
            refused += u32::from(Message::read(&bytes).is_err());
            if bytes.len() > HEAD
                && let Ok(says) = Message::length(bytes.first_chunk().expect("a head"))
            {
                bytes.resize(says.min(4096), 0);
                let _ = Message::read(&bytes);
            }
        }
        assert!(refused > 5_000, "most damage is seen: {refused}");
    }

    #[test]
    fn a_text_of_ours_with_a_zero_in_it_does_not_break_the_message() {
        let read = Message::read(&call(vec!["a\0b".into()]).bytes()).expect("a message");
        assert_eq!(read.body, vec![Value::from("ab")]);
    }
}
