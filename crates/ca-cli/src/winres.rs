//! A Windows resource file (`.res`) holding the program's icon, written by hand: the build script gives it to the
//! linker (so no resource compiler is needed with MSVC), and the tests read it back.
//!
//! The layout: an empty entry that marks a 32-bit file, then one `RT_ICON` per picture of the `.ico` (ids 1..n) and
//! the `RT_GROUP_ICON` 1 that lists them. Every entry is a 32-byte header and its data, padded to four bytes.

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn word(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn dword(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)).ok()
}

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, language: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    // The type and the name, each a number (0xFFFF before it).
    for w in [0xFFFF, kind, 0xFFFF, id] {
        out.extend(w.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes()); // DataVersion
    out.extend(flags.to_le_bytes());
    out.extend(language.to_le_bytes());
    out.extend([0; 8]); // Version, Characteristics
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// The `.res` for the pictures of an `.ico` file; None when it is not one.
pub fn from_ico(ico: &[u8]) -> Option<Vec<u8>> {
    let count = word(ico, 4)?;
    if word(ico, 0)? != 0 || word(ico, 2)? != 1 || count == 0 {
        return None;
    }
    let mut out = Vec::new();
    entry(&mut out, 0, 0, 0, 0, &[]);
    // The group: the .ico's own directory, each entry ending in the picture's id in place of its place in the file.
    let mut group = ico.get(..6)?.to_vec();
    for i in 0..count {
        let at = 6 + 16 * usize::from(i);
        let (size, offset) = (dword(ico, at + 8)?, dword(ico, at + 12)?);
        let picture = ico.get(offset..offset.checked_add(size)?)?;
        entry(&mut out, RT_ICON, i + 1, 0x1010, 0x0409, picture);
        group.extend(ico.get(at..at + 12)?);
        group.extend((i + 1).to_le_bytes());
    }
    entry(&mut out, RT_GROUP_ICON, 1, 0x1030, 0x0409, &group);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The entries of a `.res`: type, id and data.
    fn entries(res: &[u8]) -> Vec<(u16, u16, Vec<u8>)> {
        let mut at = 0;
        let mut found = Vec::new();
        while at < res.len() {
            assert_eq!(at % 4, 0, "every entry starts on a DWORD");
            let size = dword(res, at).expect("size");
            assert_eq!(dword(res, at + 4), Some(32));
            let kind = word(res, at + 10).expect("type");
            let id = word(res, at + 14).expect("name");
            found.push((kind, id, res[at + 32..at + 32 + size].to_vec()));
            at += 32 + size.next_multiple_of(4);
        }
        assert_eq!(at, res.len());
        found
    }

    #[test]
    fn the_resource_file_holds_every_picture_and_the_group_that_lists_them() {
        let ico = include_bytes!("../../../assets/icon/code-arena.ico");
        let count = word(ico, 4).expect("count");
        let all = entries(&from_ico(ico).expect("an .ico"));
        assert_eq!(all[0], (0, 0, Vec::new()), "the empty first entry");
        assert_eq!(all.len(), usize::from(count) + 2);
        let (kind, id, group) = all.last().expect("group");
        assert_eq!((*kind, *id, group.len()), (RT_GROUP_ICON, 1, 6 + 14 * usize::from(count)));
        for i in 0..usize::from(count) {
            let (kind, id, picture) = &all[i + 1];
            assert_eq!((*kind, usize::from(*id)), (RT_ICON, i + 1));
            let listed = &group[6 + 14 * i..6 + 14 * (i + 1)];
            assert_eq!(dword(listed, 8), Some(picture.len()));
            assert_eq!(word(listed, 12), Some(*id));
            let offset = dword(ico, 6 + 16 * i + 12).expect("offset");
            assert_eq!(picture, &ico[offset..offset + picture.len()]);
        }
        assert_eq!(from_ico(b"not an icon"), None);
        assert_eq!(from_ico(&ico[..100]), None, "cut short");
    }

    #[test]
    fn every_picture_is_a_png_or_a_bmp_with_its_mask_and_the_group_copies_what_the_file_says() {
        let ico = include_bytes!("../../../assets/icon/code-arena.ico");
        for i in 0..usize::from(word(ico, 4).expect("count")) {
            let at = 6 + 16 * i;
            let side = match ico[at] {
                0 => 256,
                n => usize::from(n),
            };
            let (size, offset) = (dword(ico, at + 8).expect("size"), dword(ico, at + 12).expect("offset"));
            let picture = &ico[offset..offset + size];
            if picture.starts_with(b"\x89PNG") {
                assert_eq!(side, 256, "only the largest is a PNG");
            } else {
                assert_eq!(dword(picture, 0), Some(40));
                assert_eq!(dword(picture, 4), Some(side));
                assert_eq!(dword(picture, 8), Some(2 * side), "the height counts the mask");
                assert_eq!(word(picture, 14), Some(32));
                let mask = side.div_ceil(32) * 4 * side;
                assert_eq!(size, 40 + side * side * 4 + mask, "pixels, then a 1-bit mask");
            }
        }
    }
}
