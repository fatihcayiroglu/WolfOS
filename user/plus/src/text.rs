//! Where the letters of a text go, in a rectangle or from a place on.

use alloc::vec::Vec;

/// Flags of a `StringFormat`.
pub const RIGHT_TO_LEFT: u32 = 1;
pub const UPRIGHT: u32 = 2;
pub const TIGHT: u32 = 4;
pub const TRAILING: u32 = 0x800;
pub const NO_WRAP: u32 = 0x1000;
pub const WHOLE_LINES: u32 = 0x2000;
pub const NO_CLIP: u32 = 0x4000;

/// How it is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Format {
    pub flags: u32,
    /// Along a line and down the lines: 0 near, 1 in the middle, 2 far.
    pub align: u32,
    pub down: u32,
    /// What becomes of a text that has no room: 0 none, 1 cut, 2 at a word,
    /// 3 and 4 the same with an ellipsis, 5 an ellipsis in the middle.
    pub trimming: u32,
    /// `&` before a letter: 0 is one, 1 underlines it, 2 is left out.
    pub hotkey: u32,
    pub tabs: (f32, Vec<f32>),
    pub ranges: Vec<(i32, i32)>,
    pub language: u16,
    pub digits: (u16, u32),
    /// Without the room beside a text that others leave.
    pub typographic: bool,
}

/// A font in the size it is drawn in.
pub trait Letters {
    fn advance(&mut self, ch: char) -> f32;
    fn em(&self) -> f32;
    /// Above and below the line letters stand on, and from line to line.
    fn up(&self) -> f32;
    fn down(&self) -> f32;
    fn line(&self) -> f32;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub ch: char,
    /// Which unit of the text it is; the ellipsis is where it cuts.
    pub at: usize,
    /// Where it begins, on the line it stands on.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub underlined: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub letters: core::ops::Range<usize>,
    pub x: f32,
    pub top: f32,
    pub width: f32,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    pub letters: Vec<Placed>,
    pub rows: Vec<Row>,
    pub width: f32,
    pub height: f32,
    /// How many units of the text are there.
    pub units: usize,
}

struct One {
    ch: char,
    at: usize,
    width: f32,
    underlined: bool,
}
fn sum(all: &[One]) -> f32 {
    all.iter().map(|one| one.width).sum()
}
/// A row without the spaces at its end.
fn shown(row: &[One]) -> &[One] {
    let end = row.iter().rposition(|one| !one.ch.is_whitespace()).map_or(0, |n| n + 1);
    &row[..end]
}

/// Set `units` in a room of `size`; 0 is as much as it takes.
pub fn set(units: &[u16], size: (f32, f32), format: &Format, font: &mut dyn Letters) -> Laid {
    let room = |n: f32| if n > 0. { n } else { f32::MAX };
    let (most, high) = if format.flags & UPRIGHT != 0 { (room(size.1), room(size.0)) } else { (room(size.0), room(size.1)) };
    let margin = if format.typographic { 0. } else { font.em() / 6. };
    let inner = if most == f32::MAX { most } else { (most - 2. * margin).max(0.) };

    // Lines of the text itself, and in each its letters.
    let mut lines: Vec<Vec<One>> = Vec::from([Vec::new()]);
    let (mut at, mut mark, mut x) = (0, false, 0.);
    let mut chars = char::decode_utf16(units.iter().copied()).map(|c| c.unwrap_or('\u{fffd}')).peekable();
    while let Some(ch) = chars.next() {
        let from = at;
        at += ch.len_utf16();
        let last = lines.len() - 1;
        match ch {
            '\r' if chars.peek() == Some(&'\n') => continue,
            '\n' | '\r' => {
                lines.push(Vec::new());
                x = 0.;
                continue;
            }
            '&' if format.hotkey != 0 && !mark && chars.peek().is_some() => {
                mark = true;
                continue;
            }
            _ => {}
        }
        let width = if ch == '\t' {
            // To the next stop; then one after the other as far apart as the last ones.
            let (first, stops) = &format.tabs;
            let mut stop = *first;
            let step = stops.last().copied().filter(|&n| n > 0.).unwrap_or(font.em() * 4.);
            let mut n = 0;
            while stop <= x {
                stop += stops.get(n).copied().filter(|&n| n > 0.).unwrap_or(step);
                n += 1;
            }
            stop - x
        } else if ch < ' ' {
            0.
        } else {
            font.advance(ch)
        };
        x += width;
        lines[last].push(One { ch, at: from, width, underlined: core::mem::take(&mut mark) && format.hotkey == 1 });
    }

    // Broken where they are too long.
    let mut rows: Vec<Vec<One>> = Vec::new();
    for mut line in lines {
        while format.flags & NO_WRAP == 0 && sum(shown(&line)) > inner {
            let (mut sum, mut fits) = (0., 0);
            for one in &line {
                sum += one.width;
                if sum > inner {
                    break;
                }
                fits += 1;
            }
            // Behind the last space, or in a word that is longer than a row.
            let space = |n: usize| line[n - 1].ch.is_whitespace() || line[n - 1].ch == '-' && !line[n].ch.is_whitespace();
            let mut cut = (1..=fits.min(line.len() - 1)).rev().find(|&n| space(n)).unwrap_or(0);
            if line.get(fits).is_some_and(|one| one.ch.is_whitespace()) {
                cut = fits;
            }
            while cut > 0 && line.get(cut).is_some_and(|one| one.ch.is_whitespace()) {
                cut += 1;
            }
            let rest = line.split_off(if cut == 0 { fits.max(1) } else { cut });
            rows.push(core::mem::replace(&mut line, rest));
            if line.is_empty() {
                break;
            }
        }
        if !line.is_empty() || rows.is_empty() || rows.last().is_some_and(|row| row.is_empty()) || format.flags & NO_WRAP != 0 {
            rows.push(line);
        } else if rows.last().is_some_and(|row| sum(shown(row)) <= inner) {
            // An empty line is one too.
            rows.push(Vec::new());
        }
    }

    // As many as there is room for.
    let (tall, step) = (font.up() + font.down(), font.line());
    let whole = if format.flags & WHOLE_LINES != 0 || high == f32::MAX { tall - 0.01 } else { 0.01 };
    let fits = if high == f32::MAX { rows.len() } else { (0..rows.len()).take_while(|&n| n as f32 * step + whole <= high).count() };
    let cut = fits < rows.len();
    if fits == 0 {
        return Laid::default();
    }
    let rest = rows.split_off(fits);
    let long = |row: &[One]| sum(shown(row)) > inner + 0.01;
    let mut units_shown = 0;
    if cut || rows.iter().any(|row| long(row)) {
        let dots = font.advance('…');
        for n in 0..fits {
            let last = n + 1 == fits && cut;
            if format.trimming == 0 || !(last || long(&rows[n])) {
                continue;
            }
            let room = inner - if format.trimming >= 3 { dots } else { 0. };
            let row = &mut rows[n];
            let mut tail = Vec::new();
            if format.trimming == 5 && !last {
                // A path keeps its last name.
                let from = row.iter().rposition(|one| matches!(one.ch, '\\' | '/')).unwrap_or(row.len());
                if sum(&row[from..]) <= room {
                    tail = row.split_off(from);
                }
            }
            let room = room - sum(&tail);
            let mut keep = 0;
            let mut x = 0.;
            while let Some(one) = row.get(keep) && x + one.width <= room {
                x += one.width;
                keep += 1;
            }
            if matches!(format.trimming, 2 | 4) && keep < row.len() && let Some(space) = row[..keep].iter().rposition(|one| one.ch.is_whitespace()) {
                keep = space;
            }
            if keep < row.len() || last && !rest.is_empty() {
                let at = row.get(keep).or(row.last()).map_or(0, |one| one.at);
                row.truncate(keep);
                if format.trimming >= 3 {
                    row.push(One { ch: '…', at, width: dots, underlined: false });
                }
            }
            row.append(&mut tail);
        }
    }

    let mut laid = Laid::default();
    let height = (fits - 1) as f32 * step + tall;
    let top = if high == f32::MAX { match format.down { 1 => -height / 2., 2 => -height, _ => 0. } } else { match format.down { 1 => (high - height) / 2., 2 => high - height, _ => 0. } };
    let far = |align: u32| if format.flags & RIGHT_TO_LEFT != 0 { 2 - align.min(2) } else { align };
    for (n, row) in rows.iter().enumerate() {
        let width = sum(if format.flags & TRAILING != 0 { row } else { shown(row) });
        let start = match (far(format.align), most == f32::MAX) {
            (0, _) => margin,
            (1, true) => -width / 2.,
            (_, true) => -width - margin,
            (1, false) => (most - width) / 2.,
            (_, false) => most - width - margin,
        };
        let top = top + n as f32 * step;
        let first = laid.letters.len();
        let mut x = start;
        for one in row {
            laid.letters.push(Placed { ch: one.ch, at: one.at, x, y: top + font.up(), width: one.width, underlined: one.underlined });
            units_shown = units_shown.max(one.at + if one.ch == '…' { 0 } else { one.ch.len_utf16() });
            x += one.width;
        }
        laid.width = laid.width.max(width + if width > 0. { 2. * margin } else { 0. });
        laid.rows.push(Row { letters: first..laid.letters.len(), x: start, top, width });
    }
    laid.height = height;
    laid.units = if cut { units_shown } else { units.len() };
    laid
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every letter is 6 wide, on lines of 10 with 12 to an em.
    struct Plain;
    impl Letters for Plain {
        fn advance(&mut self, _: char) -> f32 { 6. }
        fn em(&self) -> f32 { 12. }
        fn up(&self) -> f32 { 8. }
        fn down(&self) -> f32 { 2. }
        fn line(&self) -> f32 { 10. }
    }
    fn lay(text: &str, size: (f32, f32), format: Format) -> (Vec<alloc::string::String>, Laid) {
        let units: Vec<u16> = text.encode_utf16().collect();
        let laid = set(&units, size, &format, &mut Plain);
        (laid.rows.iter().map(|row| laid.letters[row.letters.clone()].iter().map(|l| l.ch).collect()).collect(), laid)
    }
    const TIGHTLY: Format = Format { flags: 0, align: 0, down: 0, trimming: 0, hotkey: 0, tabs: (0., Vec::new()), ranges: Vec::new(), language: 0, digits: (0, 0), typographic: true };

    #[test]
    fn a_text_is_measured() {
        let (_, laid) = lay("abc ", (0., 0.), Format::default());
        assert_eq!((laid.width, laid.height, laid.units, laid.letters[0].x), (22., 10., 4, 2.));
        let (_, laid) = lay("abc ", (0., 0.), Format { flags: TRAILING, ..TIGHTLY });
        assert_eq!(laid.width, 24.);
        let (rows, laid) = lay("ab\r\n\r\nc", (0., 0.), TIGHTLY);
        assert_eq!((rows, laid.height), ([ "ab", "", "c"].map(Into::into).to_vec(), 30.));
        assert_eq!(lay("", (0., 0.), Format::default()).1.width, 0.);
    }

    #[test]
    fn long_lines_are_broken() {
        let (rows, laid) = lay("one two three", (43., 100.), TIGHTLY);
        assert_eq!(rows, ["one two ", "three"]);
        assert_eq!(laid.width, 42.);
        assert_eq!(lay("abcdefghij kl", (30., 100.), TIGHTLY).0, ["abcde", "fghij ", "kl"]);
        assert_eq!(lay("one two", (20., 100.), Format { flags: NO_WRAP, ..TIGHTLY }).0, ["one two"]);
        assert_eq!(lay("a", (1., 100.), TIGHTLY).0, ["a"]);
        assert_eq!(lay("one two three", (18., 19.), TIGHTLY).0, ["one ", "two "]);
        let (rows, laid) = lay("one two three", (18., 19.), Format { flags: WHOLE_LINES, ..TIGHTLY });
        assert_eq!((rows, laid.units), (["one "].map(Into::into).to_vec(), 4));
        assert_eq!(lay("one\n\ntwo", (18., 0.), TIGHTLY).0, ["one", "", "two"]);
    }

    #[test]
    fn what_has_no_room_is_cut() {
        let cut = |trimming| lay("one two three", (54., 10.), Format { trimming, flags: NO_WRAP, ..TIGHTLY }).0[0].clone();
        assert_eq!([0, 1, 2, 3, 4].map(cut), ["one two three", "one two t", "one two", "one two …", "one two…"]);
        assert_eq!(lay("C:\\folder\\name", (54., 10.), Format { trimming: 5, flags: NO_WRAP, ..TIGHTLY }).0, ["C:\\…\\name"]);
        assert_eq!(lay("one two three", (42., 10.), Format { trimming: 3, ..TIGHTLY }).0, ["one tw…"]);
    }

    #[test]
    fn lines_go_where_they_are_wanted() {
        let at = |align, down, size| { let l = lay("ab", size, Format { align, down, ..TIGHTLY }).1.letters[0]; (l.x, l.y) };
        assert_eq!([at(0, 0, (100., 50.)), at(1, 1, (100., 50.)), at(2, 2, (100., 50.))], [(0., 8.), (44., 28.), (88., 48.)]);
        assert_eq!([at(1, 1, (0., 0.)), at(2, 2, (0., 0.))], [(-6., 3.), (-12., -2.)]);
        let (_, laid) = lay("&a&&b", (0., 0.), Format { hotkey: 1, ..TIGHTLY });
        assert_eq!(laid.letters.iter().map(|l| (l.ch, l.underlined)).collect::<Vec<_>>(), [('a', true), ('&', true), ('b', false)]);
        let (_, laid) = lay("a\tb\tc\td", (0., 0.), Format { tabs: (0., [20., 30.].to_vec()), ..TIGHTLY });
        assert_eq!([2, 4, 6].map(|n| laid.letters[n].x), [20., 50., 80.]);
    }
}
