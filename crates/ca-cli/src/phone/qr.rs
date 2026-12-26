//! The pairing code's text as a QR code: its squares, drawn by the window's dialog, and as blocks for a terminal.
//!
//! One sort of code is made here: the text as bytes, with the lowest of the four levels of correction (a screen has no
//! dirt on it, and a smaller code has larger squares), in the smallest of the versions 1 to 20 that holds it (858
//! bytes; the longest pairing code is 355). ISO/IEC 18004 says how. `tests/fixtures/phone_qr/` holds codes another
//! program made of the same texts, square for square (`make.sh` there makes them).

/// The squares of a code, row by row, dark is true, without the empty border it needs around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Squares {
    /// Of one side.
    pub size: usize,
    pub dark: Vec<bool>,
}

/// For each version: the bytes of correction of one block, and how many blocks there are.
const LEVEL_L: [(usize, usize); 20] = [
    (7, 1),
    (10, 1),
    (15, 1),
    (20, 1),
    (26, 1),
    (18, 2),
    (20, 2),
    (24, 2),
    (30, 2),
    (18, 4),
    (20, 4),
    (24, 4),
    (26, 4),
    (30, 4),
    (22, 6),
    (24, 6),
    (28, 6),
    (30, 6),
    (28, 7),
    (28, 8),
];
/// The empty squares a reader needs on each side.
const BORDER: usize = 4;

impl Squares {
    /// None: the text is longer than the largest of these codes holds.
    pub fn of(text: &str) -> Option<Squares> {
        let version = (1..=LEVEL_L.len()).find(|v| text.len() + head(*v) <= data_bytes(*v))?;
        let words = corrected(version, &data(version, text.as_bytes()));
        let mut plain = Grid::new(version);
        plain.fill(&words);
        let masked = (0..8).map(|m| plain.masked(m));
        masked.min_by_key(Grid::penalty).map(|g| Squares { size: g.size, dark: g.dark })
    }

    /// Row by row a sign for each square, `1` for a dark one: how the window's dialog is given them.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub fn signs(&self) -> String {
        self.dark.iter().map(|d| if *d { '1' } else { '0' }).collect()
    }

    /// The columns a terminal needs for [`Squares::blocks`].
    pub fn columns(&self) -> usize {
        self.size + 2 * BORDER
    }

    /// Drawn for a terminal, two rows of squares a line, in black and white whatever the terminal's own colours are:
    /// a code with its colours turned round is read by some cameras only.
    pub fn blocks(&self) -> String {
        let dark = |x: usize, y: usize| {
            let at = |v: usize| v.checked_sub(BORDER).filter(|v| *v < self.size);
            at(x).zip(at(y)).is_some_and(|(x, y)| self.dark[y * self.size + x])
        };
        let side = self.columns();
        let mut out = String::new();
        for y in (0..side).step_by(2) {
            let mut last = None;
            for x in 0..side {
                let (over, under) = (dark(x, y), dark(x, y + 1));
                if last != Some((over, under)) {
                    let color = |d: bool| if d { 16 } else { 231 };
                    out += &format!("\x1b[38;5;{};48;5;{}m", color(over), color(under));
                    last = Some((over, under));
                }
                out.push('▀');
            }
            out += "\x1b[0m\n";
        }
        out
    }
}

/// The squares left for data and correction, in bits.
fn bits(version: usize) -> usize {
    let mut n = (16 * version + 128) * version + 64;
    if version >= 2 {
        let align = version / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if version >= 7 {
            n -= 36;
        }
    }
    n
}

fn data_bytes(version: usize) -> usize {
    let (each, blocks) = LEVEL_L[version - 1];
    bits(version) / 8 - each * blocks
}

/// The bytes that say what follows and how long it is, the four bits of the end among them.
fn head(version: usize) -> usize {
    if version < 10 { 2 } else { 3 }
}

/// The text with its head and end, filled up to the version's size.
fn data(version: usize, text: &[u8]) -> Vec<u8> {
    let length = text.len();
    // Four bits that say "bytes", the length in 8 or 16 bits, the text, four bits of nothing: so everything after the
    // head is moved by half a byte.
    let mut half = vec![4u8];
    let mut put = |b: u8| half.extend([b >> 4, b & 15]);
    if version >= 10 {
        put((length >> 8) as u8);
    }
    put(length as u8);
    text.iter().for_each(|b| put(*b));
    half.push(0);
    let mut out: Vec<u8> = half.chunks(2).map(|p| p[0] << 4 | p[1]).collect();
    let fill = [0xec, 0x11].into_iter().cycle();
    out.extend(fill.take(data_bytes(version) - out.len()));
    out
}

/// The product of two numbers of the field the correction is worked out in.
fn times(a: u8, b: u8) -> u8 {
    (0..8).rev().fold(0u8, |z, i| (z << 1) ^ ((z >> 7) * 0x1d) ^ ((b >> i & 1) * a))
}

/// The correction of one block.
fn correction(data: &[u8], count: usize) -> Vec<u8> {
    let mut divisor = vec![0u8; count];
    divisor[count - 1] = 1;
    let mut root = 1u8;
    for _ in 0..count {
        for j in 0..count {
            divisor[j] = times(divisor[j], root) ^ divisor.get(j + 1).copied().unwrap_or(0);
        }
        root = times(root, 2);
    }
    let mut rest = vec![0u8; count];
    for b in data {
        let factor = b ^ rest.remove(0);
        rest.push(0);
        rest.iter_mut().zip(&divisor).for_each(|(r, d)| *r ^= times(*d, factor));
    }
    rest
}

/// The data cut into blocks, each with its correction, and all of them mixed: the first byte of each, the second ...
fn corrected(version: usize, data: &[u8]) -> Vec<u8> {
    let (each, count) = LEVEL_L[version - 1];
    // The last blocks have one byte more where the data does not go into them evenly.
    let (short, long) = (data.len() / count, data.len() % count);
    let mut from = data;
    let mut blocks = Vec::new();
    for i in 0..count {
        let (block, rest) = from.split_at(short + usize::from(i >= count - long));
        blocks.push((block, correction(block, each)));
        from = rest;
    }
    let mut out = Vec::new();
    for i in 0..=short {
        out.extend(blocks.iter().filter_map(|(b, _)| b.get(i)));
    }
    for i in 0..each {
        out.extend(blocks.iter().map(|(_, c)| c[i]));
    }
    out
}

#[derive(Clone)]
struct Grid {
    version: usize,
    size: usize,
    dark: Vec<bool>,
    /// The squares that are the same in every code of this version, and those that say the mask.
    fixed: Vec<bool>,
}

impl Grid {
    fn new(version: usize) -> Grid {
        let size = 17 + 4 * version;
        let mut g = Grid { version, size, dark: vec![false; size * size], fixed: vec![false; size * size] };
        for i in 0..size {
            g.fix(6, i, i % 2 == 0);
            g.fix(i, 6, i % 2 == 0);
        }
        for (x, y) in [(3, 3), (size - 4, 3), (3, size - 4)] {
            g.rings(x, y, 4);
        }
        let at = aligned(version);
        for x in &at {
            for y in &at {
                let last = size - 7;
                if ![(6, 6), (6, last), (last, 6)].contains(&(*x, *y)) {
                    g.rings(*x, *y, 2);
                }
            }
        }
        g.says_mask(0);
        g.says_version();
        g
    }

    fn fix(&mut self, x: usize, y: usize, dark: bool) {
        (self.dark[y * self.size + x], self.fixed[y * self.size + x]) = (dark, true);
    }

    /// Squares within squares around (`x`, `y`): a corner's (4 from its middle to its light rim) or a small one (2).
    fn rings(&mut self, x: usize, y: usize, most: usize) {
        let size = self.size;
        for (px, py) in (0..size).flat_map(|y| (0..size).map(move |x| (x, y))) {
            let far = px.abs_diff(x).max(py.abs_diff(y));
            if far <= most {
                self.fix(px, py, if most == 4 { far != 2 && far != 4 } else { far != 1 });
            }
        }
    }

    /// The fifteen squares, twice, that say the level and the mask.
    fn says_mask(&mut self, mask: usize) {
        // The level L is 01.
        let data = 0b01 << 3 | mask;
        let rest = (0..10).fold(data, |r, _| (r << 1) ^ ((r >> 9) * 0x537));
        let all = (data << 10 | rest) ^ 0x5412;
        let bit = |i: usize| all >> i & 1 == 1;
        let last = self.size - 1;
        for i in 0..15 {
            let (x, y) = match i {
                0..=5 => (8, i),
                6 => (8, 7),
                7 => (8, 8),
                8 => (7, 8),
                _ => (14 - i, 8),
            };
            self.fix(x, y, bit(i));
            let (x, y) = if i < 8 { (last - i, 8) } else { (8, last + i - 14) };
            self.fix(x, y, bit(i));
        }
        self.fix(8, last - 7, true);
    }

    /// From version 7 on eighteen squares, twice, say the version.
    fn says_version(&mut self) {
        if self.version < 7 {
            return;
        }
        let rest = (0..12).fold(self.version, |r, _| (r << 1) ^ ((r >> 11) * 0x1f25));
        let all = self.version << 12 | rest;
        for i in 0..18 {
            let (a, b) = (self.size - 11 + i % 3, i / 3);
            self.fix(a, b, all >> i & 1 == 1);
            self.fix(b, a, all >> i & 1 == 1);
        }
    }

    /// The bytes laid down in the squares that are left: up and down in columns of two, from the right.
    fn fill(&mut self, words: &[u8]) {
        let mut all = words.iter().flat_map(|w| (0..8).rev().map(move |i| w >> i & 1 == 1));
        let columns = (0..self.size).rev().filter(|x| *x != 6).collect::<Vec<_>>();
        for (n, pair) in columns.chunks(2).enumerate() {
            for i in 0..self.size {
                let y = if n % 2 == 0 { self.size - 1 - i } else { i };
                for x in pair {
                    if !self.fixed[y * self.size + x] {
                        // The few squares that are over stay light.
                        self.dark[y * self.size + x] = all.next().unwrap_or(false);
                    }
                }
            }
        }
    }

    fn masked(&self, mask: usize) -> Grid {
        let mut g = self.clone();
        for (y, x) in (0..self.size).flat_map(|y| (0..self.size).map(move |x| (y, x))) {
            let turns = match mask {
                0 => (x + y).is_multiple_of(2),
                1 => y.is_multiple_of(2),
                2 => x.is_multiple_of(3),
                3 => (x + y).is_multiple_of(3),
                4 => (x / 3 + y / 2).is_multiple_of(2),
                5 => x * y % 2 + x * y % 3 == 0,
                6 => (x * y % 2 + x * y % 3).is_multiple_of(2),
                _ => ((x + y) % 2 + x * y % 3).is_multiple_of(2),
            };
            let at = y * self.size + x;
            g.dark[at] ^= turns && !self.fixed[at];
        }
        g.says_mask(mask);
        g
    }

    /// How hard it is to read: the mask with the lowest number is taken.
    fn penalty(&self) -> usize {
        let at = |x: usize, y: usize| self.dark[y * self.size + x];
        let mut sum = 0;
        for i in 0..self.size {
            let row: Vec<bool> = (0..self.size).map(|x| at(x, i)).collect();
            let column: Vec<bool> = (0..self.size).map(|y| at(i, y)).collect();
            sum += in_line(&row) + in_line(&column);
        }
        for y in 1..self.size {
            for x in 1..self.size {
                let same = [at(x - 1, y), at(x, y - 1), at(x - 1, y - 1)].iter().all(|d| *d == at(x, y));
                sum += if same { 3 } else { 0 };
            }
        }
        let dark = self.dark.iter().filter(|d| **d).count();
        // Ten for each whole twentieth the dark ones are away from half.
        sum + (dark * 20).abs_diff(self.dark.len() * 10) / self.dark.len() * 10
    }
}

/// The penalty of one row or column: squares of one colour side by side, and what looks like a corner's middle.
fn in_line(row: &[bool]) -> usize {
    let mut sum = 0;
    for run in row.chunk_by(|a, b| a == b) {
        if run.len() >= 5 {
            sum += run.len() - 2;
        }
    }
    const CORNER: [bool; 7] = [true, false, true, true, true, false, true];
    for (i, w) in row.windows(7).enumerate() {
        if w == CORNER {
            // Four light ones beside it; past the rim all is light.
            let light = |r: std::ops::Range<usize>| r.into_iter().all(|j| !row.get(j).copied().unwrap_or(false));
            let before = light(i.saturating_sub(4)..i);
            let after = light(i + 7..i + 11);
            sum += if before || after { 40 } else { 0 };
        }
    }
    sum
}

/// The rows and columns the small squares stand on.
fn aligned(version: usize) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let count = version / 7 + 2;
    let step = (version * 8 + count * 3 + 5) / (count * 4 - 4) * 2;
    let last = 10 + 4 * version;
    let mut at: Vec<usize> = (0..count - 1).map(|i| last - i * step).collect();
    at.push(6);
    at.reverse();
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn examples() -> Vec<(String, String, Vec<bool>)> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/phone_qr");
        let mut all = Vec::new();
        for f in std::fs::read_dir(dir).expect("the examples") {
            let path = f.expect("a file").path();
            if path.extension().is_none_or(|e| e != "txt") {
                continue;
            }
            let file = std::fs::read_to_string(&path).expect("read").replace('\r', "");
            let (text, squares) = file.split_once('\n').expect("the text, then its squares");
            let dark = squares.chars().filter(|c| *c != '\n').map(|c| c == '#').collect();
            all.push((path.file_name().expect("name").to_string_lossy().into_owned(), text.to_string(), dark));
        }
        assert!(all.len() >= 8, "{}", all.len());
        all
    }

    /// The mask a code says it has.
    fn mask(dark: &[bool], size: usize) -> usize {
        let bit = |x: usize, y: usize| usize::from(dark[y * size + x]);
        (bit(2, 8) << 2 | bit(3, 8) << 1 | bit(4, 8)) ^ 0b101
    }

    #[test]
    fn the_squares_are_those_another_program_draws_for_the_same_text() {
        for (name, text, dark) in examples() {
            let size = (1..200).find(|n| n * n == dark.len()).expect("a square");
            let version = (size - 17) / 4;
            assert!(text.len() + head(version) <= data_bytes(version), "{name}");
            assert!(version == 1 || text.len() + head(version - 1) > data_bytes(version - 1), "{name}: the smallest");
            // Which mask is taken is free: any is read. All else has to be as it is there.
            let mut plain = Grid::new(version);
            plain.fill(&corrected(version, &data(version, text.as_bytes())));
            assert!(plain.masked(mask(&dark, size)).dark == dark, "{name}");
            let ours = Squares::of(&text).expect("it fits");
            assert_eq!((ours.size, ours.dark.len()), (size, size * size), "{name}");
            assert!(plain.masked(mask(&ours.dark, size)).dark == ours.dark, "{name}");
        }
    }

    #[test]
    fn the_longest_pairing_code_has_its_squares_and_what_is_longer_than_all_has_none() {
        let code = ca_phone::wire::code::Code {
            computer: [0xff; 32],
            secret: Some([0xff; 16]),
            port: u16::MAX,
            addresses: vec![std::net::Ipv6Addr::from([0xfd; 16]).into(); 8],
            name: "x".repeat(64),
        };
        let text = code.text().expect("a code");
        let squares = Squares::of(&text).expect("drawn");
        assert_eq!(squares.signs().len(), squares.size * squares.size);
        assert!(Squares::of(&"x".repeat(858)).is_some() && Squares::of(&"x".repeat(859)).is_none());
    }

    #[test]
    fn a_terminal_gets_two_rows_a_line_with_the_empty_border() {
        let squares = Squares::of("a").expect("drawn");
        let text = squares.blocks();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!((squares.size, squares.columns(), lines.len()), (21, 29, 15));
        for line in &lines {
            assert_eq!(line.matches('▀').count(), 29);
        }
        // The first line is border alone: one colour for all of it.
        assert_eq!(lines[0].matches("\x1b[").count(), 2, "{:?}", lines[0]);
    }
}
