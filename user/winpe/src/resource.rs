//! What a Windows image carries besides its code: dialogs, menus, texts, keys,
//! pictures, each found by its kind and its name or number.

use alloc::{string::String, vec::Vec};

/// A name or a number: MAKEINTRESOURCE.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Name {
    #[default]
    None,
    Number(u16),
    Text(String),
}
impl Name {
    fn is(&self, other: &Self) -> bool {
        match (self, other) {
            // `"#12"` is the number.
            (Self::Text(a), Self::Text(b)) => a.eq_ignore_ascii_case(b) || a.to_uppercase() == b.to_uppercase(),
            (Self::Number(n), Self::Text(text)) | (Self::Text(text), Self::Number(n)) => {
                text.strip_prefix('#').and_then(|n| n.parse().ok()) == Some(*n)
            }
            (a, b) => a == b,
        }
    }
}

pub const CURSOR: u16 = 1;
pub const BITMAP: u16 = 2;
pub const ICON: u16 = 3;
pub const MENU: u16 = 4;
pub const DIALOG: u16 = 5;
pub const STRING: u16 = 6;
pub const ACCELERATOR: u16 = 9;
pub const GROUP_CURSOR: u16 = 12;
pub const GROUP_ICON: u16 = 14;

fn half(from: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(from.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn word(from: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(from.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The entries of one folder of the tree: name and where it leads.
fn entries(tree: &[u8], at: usize) -> impl Iterator<Item = (Name, u32)> {
    let count = usize::from(half(tree, at + 12).unwrap_or(0)) + usize::from(half(tree, at + 14).unwrap_or(0));
    (0..count).map_while(move |n| {
        let (name, to) = (word(tree, at + 16 + n * 8)?, word(tree, at + 20 + n * 8)?);
        let name = if name >> 31 == 0 {
            Name::Number(name as u16)
        } else {
            let at = (name & 0x7fff_ffff) as usize;
            let units: Vec<u16> = (0..usize::from(half(tree, at)?)).map_while(|n| half(tree, at + 2 + n * 2)).collect();
            Name::Text(String::from_utf16_lossy(&units))
        };
        Some((name, to))
    })
}
fn folder(to: u32) -> Option<usize> {
    (to >> 31 != 0).then_some((to & 0x7fff_ffff) as usize)
}

/// Where in the image a resource is, and its size. `tree` is the resource
/// directory. Of several languages it is `language`'s, or else the first that
/// is neutral or English, or else the first.
pub fn find(tree: &[u8], kind: &Name, name: &Name, language: u16) -> Option<(usize, usize)> {
    let inside = |at: usize, wanted: &Name| entries(tree, at).find(|(name, _)| name.is(wanted)).and_then(|(_, to)| folder(to));
    let languages = inside(inside(0, kind)?, name)?;
    let by = |wanted: &dyn Fn(u16) -> bool| {
        entries(tree, languages).find(|(name, _)| matches!(name, Name::Number(n) if wanted(*n))).map(|(_, to)| to)
    };
    let to = by(&|n| n == language)
        .or_else(|| by(&|n| n & 0x3ff == language & 0x3ff))
        .or_else(|| by(&|n| n & 0x3ff == 0))
        .or_else(|| by(&|n| n & 0x3ff == 9))
        .or_else(|| by(&|_| true))?;
    let at = to as usize;
    Some((word(tree, at)? as usize, word(tree, at + 4)? as usize))
}

/// The names there are of a kind.
pub fn names(tree: &[u8], kind: &Name) -> Vec<Name> {
    let inside = entries(tree, 0).find(|(name, _)| name.is(kind)).and_then(|(_, to)| folder(to));
    inside.map(|at| entries(tree, at).map(|(name, _)| name).collect()).unwrap_or_default()
}

/// Text `number` out of the block of 16 it is in: RT_STRING `number / 16 + 1`.
pub fn string(block: &[u8], number: u16) -> Option<Vec<u16>> {
    let mut at = 0;
    for _ in 0..number % 16 {
        at += 2 + 2 * usize::from(half(block, at)?);
    }
    (0..usize::from(half(block, at)?)).map(|n| half(block, at + 2 + 2 * n)).collect()
}

/// Reads one number after the other; a DWORD where they begin at one.
struct Reader<'a> {
    from: &'a dyn Fn(usize) -> Option<u16>,
    /// In halves of a DWORD.
    at: usize,
}
impl Reader<'_> {
    fn half(&mut self) -> Option<u16> {
        self.at += 1;
        (self.from)(self.at - 1)
    }
    fn word(&mut self) -> Option<u32> {
        Some(u32::from(self.half()?) | u32::from(self.half()?) << 16)
    }
    fn text(&mut self) -> Option<String> {
        let mut units = Vec::new();
        loop {
            match self.half()? {
                0 => return Some(String::from_utf16_lossy(&units)),
                unit if units.len() < 0x8000 => units.push(unit),
                _ => return None,
            }
        }
    }
    /// 0 for none, 0xffff and a number, or a text.
    fn name(&mut self) -> Option<Name> {
        match (self.from)(self.at)? {
            0 => {
                self.at += 1;
                Some(Name::None)
            }
            0xffff => {
                self.at += 1;
                Some(Name::Number(self.half()?))
            }
            _ => Some(Name::Text(self.text()?)),
        }
    }
    fn even(&mut self) {
        self.at = self.at.next_multiple_of(2);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Item {
    pub ex_style: u32,
    pub style: u32,
    /// Left, top, width, height in dialog units.
    pub place: [i16; 4],
    pub id: u32,
    pub class: Name,
    pub title: Name,
    /// What its window gets when it is made, by where it is: the halves from
    /// the beginning of the template.
    pub data: Option<usize>,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dialog {
    pub ex_style: u32,
    pub style: u32,
    pub place: [i16; 4],
    pub menu: Name,
    pub class: Name,
    pub title: String,
    /// Points, weight, italic, face.
    pub font: Option<(u16, u16, bool, String)>,
    pub items: Vec<Item>,
}

/// A dialog's template, old or new, read half by half.
pub fn dialog(from: &dyn Fn(usize) -> Option<u16>) -> Option<Dialog> {
    let mut r = Reader { from, at: 0 };
    let new = from(0)? == 1 && from(1)? == 0xffff;
    let mut dialog = Dialog::default();
    if new {
        // Version, signature, help.
        r.at = 4;
        dialog.ex_style = r.word()?;
        dialog.style = r.word()?;
    } else {
        dialog.style = r.word()?;
        dialog.ex_style = r.word()?;
    }
    let count = r.half()?;
    for part in &mut dialog.place {
        *part = r.half()? as i16;
    }
    dialog.menu = r.name()?;
    dialog.class = r.name()?;
    dialog.title = r.text()?;
    // DS_SETFONT
    if dialog.style & 0x40 != 0 {
        let points = r.half()?;
        let (weight, italic) = if new { (r.half()?, r.half()? & 0xff != 0) } else { (400, false) };
        dialog.font = Some((points, weight, italic, r.text()?));
    }
    for _ in 0..count {
        r.even();
        let mut item = Item::default();
        if new {
            r.word()?;
            item.ex_style = r.word()?;
            item.style = r.word()?;
        } else {
            item.style = r.word()?;
            item.ex_style = r.word()?;
        }
        for part in &mut item.place {
            *part = r.half()? as i16;
        }
        item.id = if new { r.word()? } else { r.half()?.into() };
        item.class = r.name()?;
        item.title = r.name()?;
        let extra = usize::from(r.half()?);
        if extra != 0 {
            item.data = Some(r.at - 1);
            // Old templates count the size itself, new ones do not.
            r.at += if new { extra.div_ceil(2) } else { extra.saturating_sub(2).div_ceil(2) };
            from(r.at - 1)?;
        }
        dialog.items.push(item);
    }
    Some(dialog)
}

/// A line of a menu, and what opens from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    /// MF_*: grayed 1, disabled 2, checked 8, separator 0x800, a new column.
    pub flags: u32,
    pub id: u32,
    pub text: String,
    pub inside: Option<Vec<Line>>,
}

/// A menu's template, old or new.
pub fn menu(from: &dyn Fn(usize) -> Option<u16>) -> Option<Vec<Line>> {
    let new = match from(0)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let mut r = Reader { from, at: 2 + usize::from(from(1)?) / 2 };
    if new {
        r.even();
    }
    lines(&mut r, new, 0)
}
fn lines(r: &mut Reader<'_>, new: bool, depth: u32) -> Option<Vec<Line>> {
    const POPUP: u16 = 0x10;
    const LAST: u16 = 0x80;
    if depth > 8 {
        return None;
    }
    let mut lines = Vec::new();
    loop {
        let mut line = Line::default();
        let (last, opens);
        if new {
            r.even();
            let (kind, state) = (r.word()?, r.word()?);
            line.id = r.word()?;
            let more = r.half()?;
            (last, opens) = (more & LAST != 0, more & 1 != 0);
            line.flags = kind | state;
            line.text = r.text()?;
            r.even();
            if opens {
                // Help.
                r.word()?;
            }
        } else {
            let flags = r.half()?;
            (last, opens) = (flags & LAST != 0, flags & POPUP != 0);
            if !opens {
                line.id = r.half()?.into();
            }
            line.flags = u32::from(flags & !(POPUP | LAST));
            line.text = r.text()?;
            if !opens && line.text.is_empty() && line.id == 0 {
                line.flags |= 0x800;
            }
        }
        if opens {
            line.inside = Some(self::lines(r, new, depth + 1)?);
        }
        lines.push(line);
        if last {
            return Some(lines);
        }
        if lines.len() > 1000 {
            return None;
        }
    }
}

/// Keys that stand for commands: FVIRTKEY 1, shift 4, control 8, alt 16; the
/// key; the command.
pub fn accelerators(table: &[u8]) -> Vec<(u8, u16, u16)> {
    let mut all = Vec::new();
    for entry in table.chunks_exact(8) {
        all.push((entry[0], u16::from_le_bytes([entry[2], entry[3]]), u16::from_le_bytes([entry[4], entry[5]])));
        if entry[0] & 0x80 != 0 {
            break;
        }
    }
    all
}

/// Of the signs in a group the one that fits `size` best: its number.
pub fn best_sign(group: &[u8], size: i32, cursor: bool) -> Option<u16> {
    let count = usize::from(half(group, 4)?);
    let signs = (0..count).filter_map(|n| {
        let at = 6 + n * 14;
        let width = if cursor { i32::from(half(group, at)?) } else { i32::from(*group.get(at)?) };
        let bits = half(group, at + 6)?;
        Some((if width == 0 { 256 } else { width }, bits, half(group, at + 12)?))
    });
    // Rather a larger one, then the one with most colours.
    signs.min_by_key(|&(width, bits, _)| (if width >= size { width - size } else { 1000 + size - width }, u16::MAX - bits)).map(|s| s.2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    fn halves(from: &[u16]) -> impl Fn(usize) -> Option<u16> + '_ {
        |n| from.get(n).copied()
    }
    fn text(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    #[test]
    fn resources_are_found_by_kind_name_and_language() {
        let mut tree = vec![0u8; 0x100];
        let mut put = |at: usize, words: &[u32]| words.iter().enumerate().for_each(|(n, w)| tree[at + n * 4..][..4].copy_from_slice(&w.to_le_bytes()));
        // Kind 6; in it "Ab" and 3; in 3 English and Turkish.
        put(12, &[1 << 16, 6, 0x8000_0018]);
        put(0x18 + 12, &[1 | 1 << 16, 0x8000_0080, 0x8000_0038, 3, 0x8000_0038]);
        put(0x38 + 12, &[2 << 16, 0x409, 0x60, 0x41f, 0x70]);
        put(0x60, &[0x1000, 10]);
        put(0x70, &[0x2000, 20]);
        put(0x80, &[2 | 0x41 << 16, 0x62]);
        let find = |name: Name, language| find(&tree, &Name::Number(6), &name, language);
        assert_eq!(find(Name::Number(3), 0x41f), Some((0x2000, 20)));
        assert_eq!(find(Name::Number(3), 0x407), Some((0x1000, 10)));
        assert_eq!(find(Name::Text("AB".into()), 0x809), Some((0x1000, 10)));
        assert_eq!(find(Name::Text("#3".into()), 0x409), Some((0x1000, 10)));
        assert_eq!(find(Name::Number(4), 0), None);
        assert_eq!(names(&tree, &Name::Number(6)), [Name::Text("Ab".into()), Name::Number(3)]);
        for cut in 0..0x80 {
            super::find(&tree[..cut], &Name::Number(6), &Name::Number(3), 0);
        }
    }

    #[test]
    fn a_text_is_one_of_sixteen() {
        let block: Vec<u8> = [0u16, 2, 65, 66, 1, 67].iter().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(string(&block, 17), Some(vec![65, 66]));
        assert_eq!(string(&block, 34), Some(vec![67]));
        assert_eq!(string(&block, 0), Some(vec![]));
        assert_eq!(string(&block, 3), None);
    }

    #[test]
    fn old_and_new_dialogs_are_read() {
        // DS_SETFONT | WS_POPUP; one button of its own class number.
        let mut old = vec![0x40, 0x8000, 0, 0, 1, 1, 2, 30, 40, 0, 0];
        old.extend(text("Hi"));
        old.push(8);
        old.extend(text("Font"));
        while old.len() % 2 != 0 { old.push(0); }
        old.extend([1, 0x5001, 0, 0, 5, 6, 7, 8, 9, 0xffff, 0x80]);
        old.extend(text("&OK"));
        old.push(0);
        let dialog = dialog(&halves(&old)).unwrap();
        assert_eq!((dialog.style, dialog.place, dialog.title.as_str()), (0x8000_0040, [1, 2, 30, 40], "Hi"));
        assert_eq!(dialog.font, Some((8, 400, false, "Font".into())));
        let item = &dialog.items[0];
        assert_eq!((item.style, item.place, item.id), (0x5001_0001, [5, 6, 7, 8], 9));
        assert_eq!((&item.class, &item.title), (&Name::Number(0x80), &Name::Text("&OK".into())));

        let mut new = vec![1, 0xffff, 0, 0, 0, 0, 0x40, 0x8000, 1, 1, 2, 30, 40, 0, 0, 0, 9, 700, 1];
        new.extend(text("F"));
        while new.len() % 2 != 0 { new.push(0); }
        new.extend([0, 0, 0, 0, 1, 0x5000, 5, 6, 7, 8, 9, 1]);
        new.extend(text("Edit"));
        new.extend([0, 4, 7, 7]);
        let dialog = super::dialog(&halves(&new)).unwrap();
        assert_eq!(dialog.font, Some((9, 700, true, "F".into())));
        let item = &dialog.items[0];
        assert_eq!((item.id, &item.class, &item.title), (0x1_0009, &Name::Text("Edit".into()), &Name::None));
        assert!(item.data.is_some());
        for cut in 0..new.len() {
            assert!(super::dialog(&halves(&new[..cut])).is_none(), "cut at {cut}");
        }
    }

    #[test]
    fn menus_open_in_each_other() {
        let mut from = vec![0, 0, 0x10];
        from.extend(text("&File"));
        from.extend([0, 5]);
        from.extend(text("&Open\tCtrl+O"));
        from.extend([0, 0, 0]);
        from.extend([0x80 | 8, 6]);
        from.extend(text("E&xit"));
        from.extend([0x81, 7]);
        from.extend(text("Help"));
        let lines = menu(&halves(&from)).unwrap();
        let inside = lines[0].inside.as_ref().unwrap();
        assert_eq!((lines.len(), inside.len(), lines[0].text.as_str()), (2, 3, "&File"));
        assert_eq!((inside[0].id, inside[1].flags, inside[2].flags), (5, 0x800, 8));
        assert_eq!((lines[1].id, lines[1].flags), (7, 1));
        let mut from = vec![1, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0x81];
        from.extend(text("A"));
        from.push(0);
        while from.len() % 2 != 0 { from.push(0); }
        from.extend([0, 0, 0, 0, 8, 0, 3, 0, 0x80]);
        from.extend(text("B"));
        let lines = menu(&halves(&from)).unwrap();
        assert_eq!(lines[0].inside.as_ref().unwrap()[0], Line { flags: 8, id: 3, text: "B".into(), inside: None });
        assert!(menu(&halves(&[0, 0, 0x10, 0])).is_none());
    }

    #[test]
    fn keys_and_signs() {
        let table = [9, 0, b'O', 0, 5, 0, 0, 0, 0x81, 0, 0x70, 0, 6, 0, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0];
        assert_eq!(accelerators(&table), [(9, 79, 5), (0x81, 0x70, 6)]);
        let mut group = vec![0, 0, 1, 0, 3, 0];
        for (width, bits, id) in [(16u8, 32u8, 1u8), (32, 4, 2), (32, 32, 3)] {
            group.extend([width, width, 0, 0, 1, 0, bits, 0, 0, 0, 0, 0, id, 0]);
        }
        assert_eq!([16, 32, 24, 48].map(|size| best_sign(&group, size, false)), [Some(1), Some(3), Some(3), Some(3)]);
    }
}
