//! Where everything of a page is, in a window of some width.
//!
//! The usual ways of putting things are known: lines, blocks, lists, tables,
//! what floats to a side, rows and columns of `flex`, and even grids. What a
//! page places by coordinates stays where it is in the text instead.
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use crate::form;
use crate::html::{Document, Id, What};
use crate::style::{Align, BOTTOM, Blanks, Case, Display, Font, LEFT, Length, Marker, RIGHT, Style, TOP};

/// The most pieces of a page.
const MOST_PIECES: usize = 100_000;
/// The most columns of a table, and cells one may be over.
const MOST_COLUMNS: usize = 200;
/// The end of a page that never ends.
const LOWEST: i32 = 1 << 26;

/// Who knows how large letters are.
pub trait Letters {
    fn width(&mut self, font: Font, text: &str) -> i32;
    /// How far a line of them reaches above and below where they stand.
    fn height(&mut self, font: Font) -> (i32, i32);
}

/// What a page's machine knows beside the page itself.
pub trait Around {
    /// How large a picture is that has come.
    fn picture(&self, id: Id) -> Option<(i32, i32)>;
    /// Whether the person opened this `details`, or closed one that is open.
    fn turned(&self, id: Id) -> bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    /// This part of `Layout::text`.
    Text { from: u32, to: u32, font: Font, colour: u32, under: bool, struck: bool },
    Fill(u32),
    /// The picture of `node`; without it, its place.
    Picture,
    /// A field or button, in this font.
    Control(Font),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub node: Id,
    /// The `a` or `summary` it is in.
    pub link: Option<Id>,
    pub show: Show,
}

#[derive(Debug, Default)]
pub struct Layout {
    pub pieces: Vec<Piece>,
    pub text: String,
    pub width: i32,
    pub height: i32,
    /// What is behind all.
    pub ground: u32,
    /// Which piece was next when a named part began.
    names: Vec<(Id, u32)>,
}

impl Layout {
    pub fn text(&self, piece: &Piece) -> &str {
        match piece.show {
            Show::Text { from, to, .. } => &self.text[from as usize..to as usize],
            _ => "",
        }
    }

    /// How far down the part called `name` is.
    pub fn place(&self, document: &Document, name: &str) -> Option<i32> {
        if name.is_empty() || name.eq_ignore_ascii_case("top") {
            return Some(0);
        }
        let named = |id: Id| document.attribute(id, "id") == Some(name) || document.attribute(id, "name") == Some(name);
        let (_, piece) = self.names.iter().find(|(id, _)| named(*id))?;
        Some(self.pieces.get(*piece as usize).map_or(self.height, |piece| piece.y))
    }

    /// The piece at a place, the one on top first.
    pub fn at(&self, x: i32, y: i32) -> Option<&Piece> {
        self.pieces.iter().rev().find(|p| !matches!(p.show, Show::Fill(_)) && (p.x..p.x + p.w).contains(&x) && (p.y..p.y + p.h).contains(&y))
    }
}

#[derive(Clone, Copy, Debug)]
enum Thing {
    Text { from: u32, to: u32, font: Font, colour: u32, under: bool, struck: bool, ground: Option<u32> },
    /// Pieces laid out already, from the top left.
    Pieces { from: u32, to: u32 },
    Nothing,
}

/// Something in a line.
#[derive(Clone, Copy, Debug)]
struct Item {
    /// Room before it: a blank's, which a line does not begin with, and its own.
    blank: i32,
    lead: i32,
    w: i32,
    up: i32,
    down: i32,
    /// Whether a line may begin with it.
    breaks: bool,
    node: Id,
    link: Option<Id>,
    thing: Thing,
}

/// A column of text being filled.
struct Flow {
    x: i32,
    width: i32,
    y: i32,
    /// Space that is wanted before what comes next.
    gap: i32,
    line: Vec<Item>,
    /// A blank came since the last item; a line may be broken here.
    blank: bool,
    breaks: bool,
    lead: i32,
    align: Align,
    /// The mark of a list's item, until its first line.
    marker: Option<Item>,
}

impl Flow {
    fn new(x: i32, y: i32, width: i32, align: Align) -> Self {
        Self { x, width: width.max(1), y, gap: 0, line: Vec::new(), blank: false, breaks: true, lead: 0, align, marker: None }
    }

    fn settle(&mut self) {
        self.y = (self.y + self.gap).min(LOWEST);
        self.gap = 0;
    }
}

/// Two spaces on each other are the larger one.
fn join(a: i32, b: i32) -> i32 {
    if a >= 0 && b >= 0 { a.max(b) } else if a < 0 && b < 0 { a.min(b) } else { a + b }
}

#[derive(Clone, Copy, Default)]
struct In {
    link: Option<Id>,
    ground: Option<u32>,
}

/// What floats: its side, its edges.
#[derive(Clone, Copy)]
struct Float {
    end: bool,
    x: (i32, i32),
    y: (i32, i32),
}

/// The least and most a part wants to be wide.
#[derive(Clone, Copy, Default)]
struct Run {
    least: i32,
    most: i32,
    line: i32,
    word: i32,
}

impl Run {
    fn end(&mut self) {
        self.most = self.most.max(self.line);
        self.least = self.least.max(self.word);
        (self.line, self.word) = (0, 0);
    }
    fn add(&mut self, blank: i32, width: i32, breaks: bool) {
        self.line = (self.line + blank + width).min(LOWEST);
        if breaks {
            self.least = self.least.max(self.word);
            self.word = width;
        } else {
            self.word = (self.word + blank + width).min(LOWEST);
        }
    }
    fn block(&mut self, (least, most): (i32, i32)) {
        self.end();
        self.least = self.least.max(least);
        self.most = self.most.max(most);
    }
}

struct Engine<'a> {
    document: &'a Document,
    styles: &'a [Style],
    letters: &'a mut dyn Letters,
    around: &'a dyn Around,
    page: Layout,
    floats: Vec<Float>,
    /// The first of `floats` that counts here.
    since: usize,
    wide: Vec<Option<(i32, i32)>>,
    turkish: bool,
}

/// One or more blanks, but no `&nbsp;`.
fn blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')
}

/// Letters that stand alone: a line may be broken beside each.
fn alone(c: char) -> bool {
    matches!(u32::from(c), 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef | 0x20000..=0x3ffff)
}

/// Where a line may be broken in a word: the ends of its parts.
fn parts(word: &str) -> impl Iterator<Item = &str> {
    let mut rest = word;
    core::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let mut letters = rest.char_indices().peekable();
        let mut end = rest.len();
        while let Some((_, c)) = letters.next() {
            let Some(&(at, next)) = letters.peek() else { break };
            if c == '\u{200b}' || alone(c) || alone(next) || (matches!(c, '-' | '–' | '—') && next.is_alphabetic() && at > 1) {
                end = at;
                break;
            }
        }
        let (part, more) = rest.split_at(end);
        rest = more;
        Some(part)
    })
}

fn cased(text: &str, case: Case, turkish: bool, out: &mut String) {
    let upper = |c: char, out: &mut String| if turkish && c == 'i' { out.push('İ') } else { out.extend(c.to_uppercase()) };
    match case {
        Case::As => out.extend(text.chars().filter(|c| *c != '\u{ad}' && *c != '\u{200b}')),
        Case::Upper => text.chars().for_each(|c| upper(c, out)),
        Case::Lower => text.chars().for_each(|c| if turkish && c == 'I' { out.push('ı') } else { out.extend(c.to_lowercase()) }),
        Case::First => {
            let mut letters = text.chars();
            if let Some(first) = letters.next() {
                upper(first, out);
            }
            out.push_str(letters.as_str());
        }
    }
}

/// `n` as a list counts it.
fn count(n: i32, marker: Marker) -> String {
    let small = |large: bool, text: String| if large { text.to_ascii_uppercase() } else { text };
    match marker {
        Marker::None => String::new(),
        Marker::Disc => "•".into(),
        Marker::Circle => "◦".into(),
        Marker::Square => "▪".into(),
        Marker::Letter { large } if n > 0 => {
            let (mut n, mut text) = (n, String::new());
            while n > 0 {
                text.insert(0, char::from(b'a' + ((n - 1) % 26) as u8));
                n = (n - 1) / 26;
            }
            small(large, text) + "."
        }
        Marker::Roman { large } if (1..4000).contains(&n) => {
            let mut n = n;
            let mut text = String::new();
            for (value, letters) in [(1000, "m"), (900, "cm"), (500, "d"), (400, "cd"), (100, "c"), (90, "xc"), (50, "l"), (40, "xl"), (10, "x"), (9, "ix"), (5, "v"), (4, "iv"), (1, "i")] {
                while n >= value {
                    text.push_str(letters);
                    n -= value;
                }
            }
            small(large, text) + "."
        }
        _ => alloc::format!("{n}."),
    }
}

/// `total` shared by `most`, none below its `least`.
fn share(least: &[i32], most: &[i32], total: i32) -> Vec<i32> {
    let (low, high): (i64, i64) = (least.iter().map(|w| i64::from(*w)).sum(), most.iter().map(|w| i64::from(*w)).sum());
    let total = i64::from(total);
    if total >= high {
        return most.to_vec();
    }
    if total <= low || high == low {
        return least.to_vec();
    }
    least.iter().zip(most).map(|(least, most)| least + (i64::from(most - least) * (total - low) / (high - low)) as i32).collect()
}

struct Cell {
    id: Id,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

struct Table {
    rows: Vec<Id>,
    cells: Vec<Cell>,
    columns: usize,
    captions: Vec<Id>,
}

impl Engine<'_> {
    fn style(&self, id: Id) -> &Style {
        &self.styles[id as usize]
    }

    fn put(&mut self, piece: Piece) {
        if self.page.pieces.len() < MOST_PIECES {
            self.page.width = self.page.width.max(piece.x + piece.w);
            self.page.pieces.push(piece);
        }
    }

    fn shift(&mut self, from: usize, dx: i32, dy: i32) {
        let to = self.page.pieces.len();
        for piece in &mut self.page.pieces[from.min(to)..] {
            piece.x += dx;
            piece.y += dy;
        }
    }

    /// The room of a line at `y`: its ends.
    fn room(&self, flow: &Flow, y: i32) -> (i32, i32) {
        let (mut left, mut right) = (flow.x, flow.x + flow.width);
        for float in self.floats[self.since..].iter().filter(|float| (float.y.0..float.y.1).contains(&y)) {
            if float.end { right = right.min(float.x.0) } else { left = left.max(float.x.1) }
        }
        (left, right.max(left))
    }

    /// Below what floats, or only its next end.
    fn below(&self, y: i32, all: bool) -> i32 {
        let ends = self.floats[self.since..].iter().map(|float| float.y.1).filter(|end| *end > y);
        if all { ends.max() } else { ends.min() }.unwrap_or(y)
    }

    // Lines.

    /// Put what waits into lines.
    fn end_line(&mut self, flow: &mut Flow) {
        let mut items = core::mem::take(&mut flow.line);
        flow.blank = false;
        flow.breaks = true;
        flow.lead = 0;
        let mut from = 0;
        while from < items.len() {
            flow.settle();
            let (mut left, mut right) = self.room(flow, flow.y);
            // A line that has no room beside what floats goes below it.
            while right - left < flow.width && items[from].w + items[from].lead > right - left {
                let next = self.below(flow.y, false);
                if next <= flow.y {
                    break;
                }
                flow.y = next;
                (left, right) = self.room(flow, flow.y);
            }
            let room = right - left;
            let (mut to, mut used, mut fits) = (from, 0, from);
            while to < items.len() {
                let item = &items[to];
                if to > from && item.breaks {
                    fits = to;
                }
                let width = item.lead + item.w + if to > from { item.blank } else { 0 };
                if used + width > room && (fits > from || to == from) {
                    break;
                }
                used += width;
                to += 1;
            }
            if to < items.len() {
                if fits > from {
                    to = fits;
                } else {
                    // One word alone is wider: it is cut.
                    if let Some((first, rest)) = self.cut(&items[from], room) {
                        items[from] = first;
                        items.insert(from + 1, rest);
                    }
                    to = from + 1;
                }
            }
            self.line(flow, &items[from..to], left, right);
            from = to;
        }
    }

    /// The part of a word that fits, and the rest.
    fn cut(&mut self, item: &Item, room: i32) -> Option<(Item, Item)> {
        let Thing::Text { from, to, font, colour, under, struck, ground } = item.thing else { return None };
        let text = &self.page.text[from as usize..to as usize];
        let mut end = 0;
        for (at, c) in text.char_indices() {
            let next = at + c.len_utf8();
            if at > 0 && self.letters.width(font, &text[..next]) > room - item.lead {
                break;
            }
            end = next;
        }
        if end >= text.len() {
            return None;
        }
        let part = |from, to, w| Item { w, thing: Thing::Text { from, to, font, colour, under, struck, ground }, ..*item };
        let (w, rest) = (self.letters.width(font, &text[..end]), self.letters.width(font, &text[end..]));
        let middle = from + end as u32;
        Some((part(from, middle, w), Item { blank: 0, lead: 0, breaks: true, ..part(middle, to, rest) }))
    }

    fn line(&mut self, flow: &mut Flow, items: &[Item], left: i32, right: i32) {
        let marker = flow.marker.take();
        let (up, down) = items.iter().chain(&marker).fold((0, 0), |(up, down), item| (up.max(item.up), down.max(item.down)));
        let used: i32 = items.iter().enumerate().map(|(n, item)| item.w + item.lead + if n > 0 { item.blank } else { 0 }).sum();
        let mut x = left + match flow.align {
            Align::Start => 0,
            Align::Middle => ((right - left - used) / 2).max(0),
            Align::End => (right - left - used).max(0),
        };
        let base = flow.y + up;
        if let Some(marker) = marker {
            self.item(&marker, left - marker.w - 7, base, 0);
        }
        for (n, item) in items.iter().enumerate() {
            let before = if n > 0 { item.blank } else { 0 };
            x += before + item.lead;
            self.item(item, x, base, before);
            x += item.w;
        }
        flow.y = (base + down).min(LOWEST);
    }

    /// One item with its letters standing on `base`.
    fn item(&mut self, item: &Item, x: i32, base: i32, before: i32) {
        match item.thing {
            Thing::Nothing => {}
            Thing::Pieces { from, to } => {
                for piece in &mut self.page.pieces[from as usize..to as usize] {
                    piece.x += x;
                    piece.y += base - item.up;
                }
                self.page.width = self.page.width.max(x + item.w);
            }
            Thing::Text { from, to, font, colour, under, struck, ground } => {
                let (up, down) = self.letters.height(font);
                let y = base - up - self.style(item.node).raised;
                let piece = Piece { x, y, w: item.w, h: up + down, node: item.node, link: item.link, show: Show::Text { from, to, font, colour, under, struck } };
                if let Some(ground) = ground {
                    let wide = if item.lead == 0 { before } else { 0 };
                    self.put(Piece { x: x - wide, w: item.w + wide, show: Show::Fill(ground), ..piece });
                }
                // Words of one kind beside each other are one piece.
                let space = self.letters.width(font, " ").max(1);
                if ground.is_none()
                    && (before == 0 || before == space)
                    && let Some(last) = self.page.pieces.last_mut()
                    && let Show::Text { from: first, to: end, .. } = last.show
                    && last.show == (Show::Text { from: first, to: end, font, colour, under, struck })
                    && (last.y, last.node, last.link, last.x + last.w + before) == (y, item.node, item.link, x)
                    && item.lead == 0
                    && self.page.text.get(end as usize..from as usize) == Some(if before > 0 { " " } else { "" })
                {
                    last.w += before + item.w;
                    last.show = Show::Text { from: first, to, font, colour, under, struck };
                    self.page.width = self.page.width.max(x + item.w);
                    return;
                }
                self.put(piece);
            }
        }
    }

    /// How far a line with these letters reaches.
    fn reach(&mut self, id: Id) -> (i32, i32) {
        let style = &self.styles[id as usize];
        let (mut up, mut down) = self.letters.height(style.font());
        if let Some(line) = style.line() {
            let more = line - up - down;
            (up, down) = ((up + more / 2).max(1), (down + more - more / 2).max(0));
        }
        (up + style.raised, (down - style.raised).max(0))
    }

    fn push(&mut self, flow: &mut Flow, blank: i32, mut item: Item) {
        item.blank = if flow.line.is_empty() { 0 } else { blank };
        item.lead = core::mem::take(&mut flow.lead);
        item.breaks = item.breaks && (flow.blank || flow.breaks);
        flow.blank = false;
        flow.breaks = false;
        flow.line.push(item);
    }

    /// Text of `id`: in the page's own characters, and its item.
    fn word(&mut self, flow: &mut Flow, id: Id, word: &str, blanks: i32, within: In, breaks: bool) {
        let style = &self.styles[id as usize];
        let (font, colour, under, struck, hidden) = (style.font(), style.colour, style.under, style.struck, style.hidden);
        if blanks > 0 {
            self.page.text.push(' ');
        }
        let from = self.page.text.len() as u32;
        cased(word, style.case, self.turkish, &mut self.page.text);
        let to = self.page.text.len() as u32;
        let w = self.letters.width(font, &self.page.text[from as usize..to as usize]);
        let (up, down) = self.reach(id);
        let thing = if hidden { Thing::Nothing } else { Thing::Text { from, to, font, colour, under, struck, ground: within.ground } };
        self.push(flow, blanks, Item { blank: 0, lead: 0, w, up, down, breaks, node: id, link: within.link, thing });
    }

    fn text(&mut self, flow: &mut Flow, id: Id, text: &str, within: In) {
        let style = &self.styles[id as usize];
        let (blanks, font) = (style.blanks, style.font());
        let space = self.letters.width(font, " ").max(1);
        if matches!(blanks, Blanks::Pre | Blanks::PreWrap) {
            for (n, line) in text.split('\n').enumerate() {
                if n > 0 {
                    self.new_line(flow, id);
                }
                let line = line.strip_suffix('\r').unwrap_or(line);
                if line.is_empty() {
                    continue;
                }
                let mut whole = String::new();
                for c in line.chars() {
                    if c == '\t' {
                        let at = whole.chars().count() % 8;
                        whole.extend(core::iter::repeat_n(' ', 8 - at));
                    } else {
                        whole.push(c);
                    }
                }
                if blanks == Blanks::Pre {
                    self.word(flow, id, &whole, 0, within, false);
                    continue;
                }
                let mut rest = &*whole;
                while !rest.is_empty() {
                    let blanks = rest.len() - rest.trim_start_matches(' ').len();
                    let word = &rest[blanks..];
                    let end = word.find(' ').unwrap_or(word.len());
                    if blanks > 0 {
                        flow.lead += if flow.line.is_empty() { blanks as i32 * space } else { 0 };
                    }
                    flow.blank |= blanks > 0;
                    self.word(flow, id, &word[..end], blanks as i32 * space, within, true);
                    rest = &word[end..];
                }
            }
            return;
        }
        let wraps = blanks != Blanks::NoWrap;
        for (n, line) in text.split(|c| blanks == Blanks::PreLine && c == '\n').enumerate() {
            if n > 0 {
                self.new_line(flow, id);
            }
            if line.starts_with(blank) {
                flow.blank = true;
            }
            for (n, word) in line.split(blank).filter(|word| !word.is_empty()).enumerate() {
                flow.blank |= n > 0;
                for part in parts(word) {
                    let before = if flow.blank { space } else { 0 };
                    self.word(flow, id, part, before, within, wraps);
                    flow.breaks = part.len() < word.len();
                }
                flow.breaks = false;
            }
            if line.ends_with(blank) {
                flow.blank = true;
            }
        }
    }

    /// The line ends here, also an empty one.
    fn new_line(&mut self, flow: &mut Flow, id: Id) {
        if flow.line.is_empty() {
            let (up, down) = self.reach(id);
            flow.settle();
            flow.y = (flow.y + up + down).min(LOWEST);
            flow.blank = false;
        } else {
            self.end_line(flow);
        }
    }

    // What is in lines.

    /// A picture's size, if there is one or a place for it.
    fn picture(&self, id: Id, room: i32) -> Option<(i32, i32)> {
        let style = self.style(id);
        let own = self.around.picture(id);
        let told = (style.width.map(|w| w.of(room)), style.height.filter(|h| h.part == 0).map(|h| h.px));
        let scaled = |n: i32, by: i32, of: i32| (i64::from(n) * i64::from(by) / i64::from(of.max(1))).clamp(1, 1 << 20) as i32;
        let (mut w, mut h) = match (told, own) {
            ((Some(w), Some(h)), _) => (w, h),
            ((Some(w), None), Some((ow, oh))) => (w, scaled(oh, w, ow)),
            ((None, Some(h)), Some((ow, oh))) => (scaled(ow, h, oh), h),
            ((None, None), Some(own)) => own,
            _ => return None,
        };
        let most = style.most_width.map_or(room, |most| most.of(room)).min(room).max(1);
        if w > most {
            (w, h) = (most, scaled(h, most, w));
        }
        (w > 0 && h > 0).then_some((w, h))
    }

    /// A field's or button's size.
    fn control(&mut self, id: Id, room: i32) -> (i32, i32) {
        let style = &self.styles[id as usize];
        let font = style.font();
        let (up, down) = self.letters.height(font);
        let line = up + down;
        let letter = self.letters.width(font, "n").max(1);
        let number = |name: &str, other: i32| self.document.attribute(id, name).and_then(|n| n.trim().parse::<i32>().ok()).unwrap_or(other).clamp(1, 200);
        let (mut w, mut h) = match form::Kind::of(self.document, id) {
            form::Kind::Check | form::Kind::Choice => return (line * 4 / 5, line * 4 / 5),
            form::Kind::Button(_) => (self.letters.width(font, &form::label(self.document, id)) + 20, line + 10),
            form::Kind::List => {
                let widest = form::options(self.document, id).iter().map(|(_, label, _)| self.letters.width(font, label)).max().unwrap_or(0);
                (widest + 30, line + 8)
            }
            form::Kind::Words => (number("cols", 40) * letter + 12, number("rows", 3) * line + 8),
            _ => (number("size", 22) * letter + 12, line + 8),
        };
        let style = &self.styles[id as usize];
        if let Some(width) = style.width {
            w = width.of(room);
        }
        if let Some(height) = style.height.filter(|height| height.part == 0) {
            h = height.px.max(line + 2);
        }
        (w.clamp(16, room.max(16)), h.min(2000))
    }

    /// Put pieces that were laid out from the top left into the line.
    fn boxed(&mut self, flow: &mut Flow, id: Id, within: In, from: usize, (w, h): (i32, i32)) {
        // Words in it stand on the line; what has none stands there itself.
        let stands = self.page.pieces[from.min(self.page.pieces.len())..].iter().rev().find_map(|piece| match piece.show {
            Show::Text { font, .. } => Some((piece.y, font)),
            _ => None,
        });
        let descent = match (stands, self.document.name(id)) {
            (Some((y, font)), _) => (h - y - self.letters.height(font).0).clamp(0, h),
            (None, "input" | "button" | "select") => h * 3 / 10,
            _ => 0,
        };
        let blank = if flow.blank { self.letters.width(self.style(id).font(), " ") } else { 0 };
        let thing = Thing::Pieces { from: from as u32, to: self.page.pieces.len() as u32 };
        let margin = |side: usize, style: &Style| style.margin[side].map_or(0, |margin| margin.px);
        let style = self.style(id);
        let (left, right, top, bottom) = (margin(LEFT, style), margin(RIGHT, style), margin(TOP, style), margin(BOTTOM, style));
        flow.lead += left;
        // A line may be broken on both sides.
        flow.breaks = true;
        self.push(flow, blank, Item {
            blank: 0, lead: 0, w, up: h - descent + top.max(0), down: descent + bottom.max(0), breaks: true, node: id, link: within.link, thing,
        });
        if top > 0 {
            self.shift(from, 0, top);
        }
        flow.breaks = true;
        flow.lead += right;
    }

    fn one(&mut self, flow: &mut Flow, id: Id, show: Show, (w, h): (i32, i32), within: In) {
        let from = self.page.pieces.len();
        if !self.style(id).hidden && from < MOST_PIECES {
            // Its width counts when it has its place.
            self.page.pieces.push(Piece { x: 0, y: 0, w, h, node: id, link: within.link, show });
        }
        self.boxed(flow, id, within, from, (w, h));
    }

    fn name(&mut self, id: Id) {
        if let Some(element) = self.document.element(id)
            && (element.attribute("id").is_some() || (element.name == "a" && element.attribute("name").is_some()))
        {
            self.page.names.push((id, self.page.pieces.len() as u32));
        }
    }

    fn inside(&mut self, flow: &mut Flow, id: Id, within: In) {
        let document = self.document;
        for child in document.children(id) {
            self.node(flow, child, within);
        }
    }

    /// Whether what is in a `details` is not shown, but for its summary.
    fn closed(&self, id: Id) -> bool {
        self.document.name(id) == "details" && self.document.attribute(id, "open").is_some() == self.around.turned(id)
    }

    /// Whether a part is not there at all.
    fn missing(&self, id: Id) -> bool {
        self.style(id).display == Display::None
            || (self.document.name(id) != "summary" && self.document.parent(id).is_some_and(|parent| self.closed(parent)))
    }

    fn node(&mut self, flow: &mut Flow, id: Id, within: In) {
        if self.missing(id) {
            return;
        }
        let document = self.document;
        let element = match document.what(id) {
            What::Text(text) => {
                // Blanks between blocks are nothing.
                if !(flow.line.is_empty() && self.style(id).blanks == Blanks::Normal && text.chars().all(blank)) {
                    self.text(flow, id, text, within);
                }
                return;
            }
            What::Element(element) => element,
        };
        let display = self.style(id).display;
        let within = match &*element.name {
            "a" if element.attribute("href").is_some() => In { link: Some(id), ..within },
            "summary" => In { link: Some(id), ..within },
            _ => within,
        };
        let floats = self.style(id).float.is_some();
        match &*element.name {
            "br" => return self.new_line(flow, id),
            "wbr" => return flow.breaks = true,
            "img" => {
                if floats || display != Display::InlineBlock {
                    self.block(flow, id, within);
                } else {
                    self.name(id);
                    self.replaced(flow, id, within);
                }
                return;
            }
            "input" | "button" | "select" | "textarea" => {
                self.name(id);
                return self.replaced(flow, id, within);
            }
            _ => {}
        }
        match display {
            Display::Inline | Display::Contents if !floats => {
                self.name(id);
                let style = self.style(id);
                let side = |side: usize| style.margin[side].map_or(0, |margin| margin.px) + style.padding[side].px + style.border[side];
                let (left, right) = if display == Display::Inline { (side(LEFT), side(RIGHT)) } else { (0, 0) };
                let within = In { ground: style.ground.or(within.ground), ..within };
                flow.lead += left;
                if element.name == "q" {
                    self.word(flow, id, "“", 0, within, true);
                }
                self.inside(flow, id, within);
                if element.name == "q" {
                    self.word(flow, id, "”", 0, within, false);
                }
                flow.lead += right;
            }
            Display::InlineBlock => {
                self.name(id);
                let (least, most) = self.wants(id);
                let style = self.style(id);
                let sides = |side: usize| style.margin[side].map_or(0, |margin| margin.of(flow.width));
                let margins = sides(LEFT) + sides(RIGHT);
                let width = (most - margins).min(flow.width).max((least - margins).min(flow.width)).max(1);
                let from = self.page.pieces.len();
                let height = self.apart(id, 0, 0, width, within);
                self.boxed(flow, id, within, from, (width, height));
            }
            _ => self.block(flow, id, within),
        }
    }

    /// A picture or a control, in a line.
    fn replaced(&mut self, flow: &mut Flow, id: Id, within: In) {
        let document = self.document;
        if document.name(id) != "img" {
            let size = self.control(id, flow.width);
            let font = self.style(id).font();
            return self.one(flow, id, Show::Control(font), size, within);
        }
        if let Some(size) = self.picture(id, flow.width) {
            return self.one(flow, id, Show::Picture, size, within);
        }
        // Without the picture, its words.
        let words = document.attribute(id, "alt").unwrap_or("");
        if !words.trim().is_empty() {
            self.text(flow, id, words, within);
        }
    }

    // Blocks.

    /// A part on its own at a place: nothing floats into or out of it. Its
    /// margins are not seen. Returns its height.
    fn apart(&mut self, id: Id, x: i32, y: i32, width: i32, within: In) -> i32 {
        let (since, floats) = (self.since, self.floats.len());
        self.since = floats;
        let mut flow = Flow::new(x, y, width, self.style(id).align);
        self.body(&mut flow, id, x, width, within);
        self.end_line(&mut flow);
        flow.settle();
        let bottom = self.below(flow.y, true);
        self.floats.truncate(floats);
        self.since = since;
        bottom - y
    }

    fn block(&mut self, flow: &mut Flow, id: Id, within: In) {
        self.end_line(flow);
        let style = self.style(id);
        let (margin, float, clear, display) = (style.margin, style.float, style.clear, style.display);
        let whole = flow.width;
        let side = |side: usize| margin[side].map_or(0, |margin| margin.of(whole));
        let (left, right) = (side(LEFT), side(RIGHT));
        if clear {
            flow.settle();
            flow.y = self.below(flow.y, true);
        }
        let room = (flow.width - left - right).max(1);
        let own = self.outer(id, flow.width);
        if let Some(float) = float {
            flow.settle();
            let (least, most) = self.wants(id);
            let width = own.unwrap_or((most - left - right).min(room).max((least - left - right).min(flow.width))).max(1);
            let whole = width + left + right;
            let mut y = flow.y;
            let mut ends = self.room(flow, y);
            while ends.1 - ends.0 < whole {
                let next = self.below(y, false);
                if next <= y {
                    break;
                }
                y = next;
                ends = self.room(flow, y);
            }
            let end = float != Align::Start;
            let x = if end { (ends.1 - whole).max(flow.x) } else { ends.0 };
            let height = self.apart(id, x + left, y + side(TOP), width, within) + side(TOP) + side(BOTTOM);
            self.floats.push(Float { end, x: (x, x + whole), y: (y, y + height.max(0)) });
            return;
        }
        flow.gap = join(flow.gap, side(TOP));
        let mut width = own.unwrap_or(room);
        if own.is_none() && display == Display::Table {
            width = self.wants(id).1 - left - right;
            width = width.min(room).max(1);
        }
        // `margin: auto` takes what is left.
        let free = flow.width - width - left - right;
        let x = flow.x + left + match (margin[LEFT], margin[RIGHT]) {
            _ if free <= 0 => 0,
            (None, None) => free / 2,
            (None, _) => free,
            _ => 0,
        };
        self.body(flow, id, x, width, within);
        flow.gap = join(flow.gap, side(BOTTOM));
    }

    /// The width a block says it has, with padding and border.
    fn outer(&self, id: Id, room: i32) -> Option<i32> {
        let style = self.style(id);
        let around = [LEFT, RIGHT].map(|side| style.padding[side].of(room) + style.border[side]).iter().sum::<i32>();
        // A part of the room is meant to be all of it, a size without.
        let of = |length: Length| if length.part != 0 { length.of(room) } else { length.px + around };
        let mut width = style.width.map(of);
        if let Some(most) = style.most_width.map(of) {
            let now = width.unwrap_or(room);
            if now > most {
                width = Some(most);
            }
        }
        if let Some(least) = style.least_width.map(of)
            && width.is_some_and(|width| width < least)
        {
            width = Some(least.min(room));
        }
        width.map(|width| width.max(around + 1))
    }

    /// The border and what is in it, from `x`, `width` wide; the space before
    /// it is still `flow`'s.
    fn body(&mut self, flow: &mut Flow, id: Id, x: i32, width: i32, within: In) {
        let style = self.style(id);
        let (border, ground, hidden, display, align, height, marker) =
            (style.border, style.ground, style.hidden, style.display, style.align, style.height, style.marker);
        let ink = style.border_colour.unwrap_or(if self.document.name(id) == "hr" { 0xff80_8080 } else { style.colour });
        let padding = [TOP, RIGHT, BOTTOM, LEFT].map(|side| style.padding[side].of(flow.width).max(0));
        if ground.is_some() || border[TOP] + padding[TOP] > 0 {
            flow.settle();
        }
        self.name(id);
        let filled = self.page.pieces.len();
        let empty = Piece { x, y: flow.y, w: width, h: 0, node: id, link: within.link, show: Show::Fill(ground.unwrap_or(0)) };
        if ground.is_some() && !hidden {
            self.put(empty);
        }
        let inner = (width - padding[LEFT] - padding[RIGHT] - border[LEFT] - border[RIGHT]).max(1);
        let top = flow.y;
        let mut now = Flow::new(x + border[LEFT] + padding[LEFT], top + border[TOP] + padding[TOP], inner, align);
        now.gap = flow.gap;
        now.marker = flow.marker.take();
        if display == Display::ListItem && marker != Marker::None {
            now.marker = self.marker(id, marker);
        }
        let first = now.y;
        if self.document.name(id) == "img" {
            self.replaced(&mut now, id, within);
        } else {
            match display {
                Display::Table => self.table(&mut now, id, within),
                Display::Flex => self.flex(&mut now, id, within),
                Display::Grid => self.grid(&mut now, id, within),
                _ => {
                    if self.document.name(id) == "summary" {
                        let open = self.document.parent(id).is_some_and(|details| !self.closed(details));
                        self.word(&mut now, id, if open { "▾" } else { "▸" }, 0, within, true);
                        now.blank = true;
                    }
                    self.inside(&mut now, id, within);
                }
            }
        }
        self.end_line(&mut now);
        // An item without a line has its mark all the same.
        if let Some(marker) = now.marker.take() {
            if display == Display::ListItem {
                now.marker = Some(marker);
                self.line(&mut now, &[], x + border[LEFT] + padding[LEFT], x + width);
            } else {
                flow.marker = Some(marker);
            }
        }
        if let Some(height) = height.filter(|height| height.part == 0 && height.px > 0) {
            // At least: nothing is cut off here.
            if now.y + now.gap < first + height.px.min(4000) {
                now.settle();
                now.y = first + height.px.min(4000);
            }
        }
        if ground.is_some() || border[BOTTOM] + padding[BOTTOM] > 0 {
            now.settle();
        }
        flow.y = (now.y + padding[BOTTOM] + border[BOTTOM]).min(LOWEST);
        flow.gap = now.gap;
        self.frame(filled, ground.is_some() && !hidden, empty, flow.y - top, border, ink, hidden);
    }

    /// Now that it is known how high it is, the ground and the border.
    #[allow(clippy::too_many_arguments, reason = "the parts of one box")]
    fn frame(&mut self, filled: usize, ground: bool, empty: Piece, h: i32, border: [i32; 4], ink: u32, hidden: bool) {
        if ground && let Some(piece) = self.page.pieces.get_mut(filled) {
            piece.h = h;
        }
        if hidden {
            return;
        }
        let Piece { x, y, w, .. } = empty;
        for (side, thick) in border.into_iter().enumerate().filter(|(_, thick)| *thick > 0) {
            let (x, y, w, h) = match side {
                TOP => (x, y, w, thick),
                RIGHT => (x + w - thick, y, thick, h),
                BOTTOM => (x, y + h - thick, w, thick),
                _ => (x, y, thick, h),
            };
            self.put(Piece { x, y, w, h, show: Show::Fill(ink), ..empty });
        }
    }

    fn marker(&mut self, id: Id, marker: Marker) -> Option<Item> {
        let document = self.document;
        let number = |id: Id, name: &str| document.attribute(id, name).and_then(|n| n.trim().parse::<i32>().ok());
        let mut n = 0;
        if !matches!(marker, Marker::Disc | Marker::Circle | Marker::Square) {
            let mut at = Some(id);
            n = loop {
                match at {
                    Some(item) if document.name(item) != "li" => {}
                    Some(item) => match number(item, "value") {
                        Some(value) => break value.saturating_add(n),
                        None => n += 1,
                    },
                    None => break n.saturating_add(document.parent(id).and_then(|list| number(list, "start")).unwrap_or(1).saturating_sub(1)),
                }
                at = at.and_then(|item| document.before(item));
            };
        }
        let style = self.style(id);
        let (font, colour, hidden) = (style.font(), style.colour, style.hidden);
        let from = self.page.text.len() as u32;
        self.page.text.push_str(&count(n, marker));
        let to = self.page.text.len() as u32;
        let w = self.letters.width(font, &self.page.text[from as usize..]);
        let (up, down) = self.reach(id);
        let thing = Thing::Text { from, to, font, colour, under: false, struck: false, ground: None };
        (!hidden).then_some(Item { blank: 0, lead: 0, w, up, down, breaks: false, node: id, link: None, thing })
    }

    // How wide a part wants to be.

    /// The least and the most, with its margins.
    fn wants(&mut self, id: Id) -> (i32, i32) {
        if let Some(known) = self.wide[id as usize] {
            return known;
        }
        let style = self.style(id);
        let (display, blanks) = (style.display, style.blanks);
        let px = |length: Length| length.px.max(0);
        let around = [LEFT, RIGHT].iter().map(|side| px(style.padding[*side]) + style.border[*side]).sum::<i32>();
        let margins = [LEFT, RIGHT].iter().map(|side| style.margin[*side].map_or(0, |margin| margin.px)).sum::<i32>();
        let told = style.width.filter(|width| width.part == 0).map(|width| width.px);
        let most_told = style.most_width.filter(|width| width.part == 0).map(|width| width.px);
        let gap = style.gap;
        let row = display == Display::Flex && !style.column;
        let (mut least, mut most) = if display == Display::Table {
            let table = self.rows(id);
            let (least, most) = self.columns(id, &table);
            let space = self.style(id).spacing * (table.columns as i32 + 1);
            (least.iter().sum::<i32>() + space, most.iter().sum::<i32>() + space)
        } else if row {
            let children: Vec<Id> = self.document.children(id).collect();
            let mut whole = (0, 0);
            for child in children {
                let (least, most) = self.child_wants(child);
                whole = (whole.0.max(least), whole.1 + most + if whole.1 > 0 && most > 0 { gap } else { 0 });
            }
            whole
        } else {
            let mut run = Run::default();
            let document = self.document;
            if document.name(id) == "img" {
                run.block(self.picture(id, 1 << 16).map_or((0, 0), |(w, _)| (w, w)));
            } else {
                for child in document.children(id) {
                    self.run(child, &mut run);
                }
            }
            run.end();
            (run.least, run.most)
        };
        if blanks == Blanks::NoWrap {
            least = most;
        }
        if let Some(told) = told {
            (least, most) = (told.min(least.max(told)), told);
        }
        if let Some(told) = most_told {
            (least, most) = (least.min(told), most.min(told));
        }
        let both = ((least + around + margins).clamp(0, LOWEST), (most.max(least) + around + margins).clamp(0, LOWEST));
        self.wide[id as usize] = Some(both);
        both
    }

    /// The same of a part that may be text.
    fn child_wants(&mut self, id: Id) -> (i32, i32) {
        if self.style(id).display == Display::None {
            return (0, 0);
        }
        if self.document.element(id).is_some() && !self.style(id).is_inline() {
            return self.wants(id);
        }
        let mut run = Run::default();
        self.run(id, &mut run);
        run.end();
        (run.least, run.most)
    }

    fn run(&mut self, id: Id, run: &mut Run) {
        if self.missing(id) {
            return;
        }
        let document = self.document;
        let style = &self.styles[id as usize];
        let (font, blanks, display) = (style.font(), style.blanks, style.display);
        let element = match document.what(id) {
            What::Text(text) => {
                let space = self.letters.width(font, " ").max(1);
                let lines = matches!(blanks, Blanks::Pre | Blanks::PreWrap | Blanks::PreLine);
                for (n, line) in text.split(|c| lines && c == '\n').enumerate() {
                    if n > 0 {
                        run.end();
                    }
                    if blanks == Blanks::Pre {
                        let width = self.letters.width(font, line);
                        run.add(0, width, false);
                        continue;
                    }
                    let mut before = line.starts_with(blank);
                    for word in line.split(blank).filter(|word| !word.is_empty()) {
                        for part in parts(word) {
                            let width = self.letters.width(font, part);
                            let fresh = run.line == 0;
                            run.add(if before && !fresh { space } else { 0 }, width, (before || part.len() < word.len()) && blanks != Blanks::NoWrap);
                            before = false;
                        }
                        before = true;
                    }
                    if line.ends_with(blank) && run.line > 0 {
                        // The blank that comes before the next word.
                        run.line += space;
                        run.least = run.least.max(run.word);
                        run.word = 0;
                    }
                }
                return;
            }
            What::Element(element) => element,
        };
        match &*element.name {
            "br" => return run.end(),
            "img" if display == Display::InlineBlock => {
                let style = self.style(id);
                let margins = [LEFT, RIGHT].iter().map(|side| style.margin[*side].map_or(0, |margin| margin.px)).sum::<i32>();
                match self.picture(id, 1 << 16) {
                    Some((w, _)) => run.add(0, w + margins, true),
                    None => {
                        let width = self.letters.width(font, element.attribute("alt").unwrap_or(""));
                        run.add(0, width.min(200), true);
                    }
                }
                return;
            }
            "input" | "button" | "select" | "textarea" => {
                let (w, _) = self.control(id, 1 << 16);
                return run.add(0, w, true);
            }
            _ => {}
        }
        match display {
            Display::Inline | Display::Contents => {
                let style = self.style(id);
                let side = |side: usize| style.margin[side].map_or(0, |margin| margin.px) + style.padding[side].px + style.border[side];
                let sides = side(LEFT) + side(RIGHT);
                for child in document.children(id) {
                    self.run(child, run);
                }
                run.line += sides;
                run.word += sides;
            }
            Display::InlineBlock => {
                let (least, most) = self.wants(id);
                run.add(0, most, true);
                run.word = least;
            }
            _ => {
                let both = self.wants(id);
                run.block(both);
            }
        }
    }

    // Tables.

    fn rows(&self, id: Id) -> Table {
        let mut table = Table { rows: Vec::new(), cells: Vec::new(), columns: 0, captions: Vec::new() };
        // Until which row each column is taken by a cell from above.
        let mut taken: Vec<usize> = Vec::new();
        let document = self.document;
        let row = |id: Id, cells: &mut dyn Iterator<Item = Id>, table: &mut Table, taken: &mut Vec<usize>| {
            let row = table.rows.len();
            table.rows.push(id);
            let mut column = 0;
            for cell in cells {
                let span = |name: &str| document.attribute(cell, name).and_then(|n| n.trim().parse::<usize>().ok()).unwrap_or(1).clamp(1, MOST_COLUMNS);
                while taken.get(column).is_some_and(|until| *until > row) {
                    column += 1;
                }
                if column >= MOST_COLUMNS {
                    break;
                }
                let (columns, rows) = (span("colspan").min(MOST_COLUMNS - column), span("rowspan"));
                if taken.len() < column + columns {
                    taken.resize(column + columns, 0);
                }
                taken[column..column + columns].fill(row + rows);
                table.cells.push(Cell { id: cell, row, column, rows, columns });
                column += columns;
            }
        };
        let shown = |id: &Id| document.element(*id).is_some() && self.style(*id).display != Display::None;
        // Rows may be in groups, and cells may lack a row.
        let mut groups: Vec<Id> = alloc::vec![id];
        while let Some(group) = groups.pop() {
            let mut loose: Vec<Id> = Vec::new();
            let mut inner: Vec<Id> = Vec::new();
            for child in document.children(group).filter(shown) {
                match self.style(child).display {
                    Display::Rows if group == id => inner.push(child),
                    Display::Caption if group == id => table.captions.push(child),
                    Display::Row => {
                        for group in inner.drain(..) {
                            for child in document.children(group).filter(shown) {
                                row(child, &mut document.children(child).filter(shown), &mut table, &mut taken);
                            }
                        }
                        row(child, &mut document.children(child).filter(shown), &mut table, &mut taken);
                    }
                    _ => loose.push(child),
                }
            }
            for group in inner {
                for child in document.children(group).filter(shown) {
                    row(child, &mut document.children(child).filter(shown), &mut table, &mut taken);
                }
            }
            if !loose.is_empty() {
                row(group, &mut loose.into_iter(), &mut table, &mut taken);
            }
        }
        table.columns = taken.len();
        let rows = table.rows.len();
        for cell in &mut table.cells {
            cell.rows = cell.rows.min(rows - cell.row);
        }
        table
    }

    /// The least and most of each column.
    fn columns(&mut self, id: Id, table: &Table) -> (Vec<i32>, Vec<i32>) {
        let space = self.style(id).spacing;
        let (mut least, mut most) = (alloc::vec![0; table.columns], alloc::vec![0; table.columns]);
        for wide in [false, true] {
            for cell in table.cells.iter().filter(|cell| (cell.columns > 1) == wide) {
                let (low, high) = self.wants(cell.id);
                let columns = cell.column..cell.column + cell.columns;
                for (sizes, wanted) in [(&mut least, low), (&mut most, high)] {
                    let has = sizes[columns.clone()].iter().sum::<i32>() + space * (cell.columns as i32 - 1);
                    let more = wanted - has;
                    if more > 0 {
                        // Shared by all it is over.
                        let part = more / cell.columns as i32;
                        for size in &mut sizes[columns.clone()] {
                            *size += part;
                        }
                        sizes[cell.column] += more - part * cell.columns as i32;
                    }
                }
            }
        }
        for (least, most) in least.iter().zip(&mut most) {
            *most = (*most).max(*least);
        }
        (least, most)
    }

    fn table(&mut self, flow: &mut Flow, id: Id, within: In) {
        let table = self.rows(id);
        for caption in &table.captions {
            self.block(flow, *caption, within);
        }
        if table.columns == 0 {
            return;
        }
        let space = self.style(id).spacing;
        let (least, mut most) = self.columns(id, &table);
        let room = (flow.width - space * (table.columns as i32 + 1)).max(table.columns as i32);
        // Columns that want a part of the table get it if they can.
        for cell in table.cells.iter().filter(|cell| cell.columns == 1) {
            if let Some(width) = self.style(cell.id).width.filter(|width| width.part > 0) {
                most[cell.column] = most[cell.column].max(width.of(room)).max(least[cell.column]);
            }
        }
        let mut widths = share(&least, &most, room);
        let told = self.style(id).width.is_some();
        let free = room - widths.iter().sum::<i32>();
        if told && free > 0 {
            let whole: i64 = widths.iter().map(|w| i64::from(*w).max(1)).sum();
            let mut left = free;
            for width in &mut widths {
                let more = (i64::from(free) * i64::from(*width).max(1) / whole) as i32;
                *width += more;
                left -= more;
            }
            if let Some(last) = widths.last_mut() {
                *last += left;
            }
        }
        flow.settle();
        let mut y = flow.y + space;
        // Cells over many rows end later: their first piece, content's height
        // and top.
        struct Open {
            cell: usize,
            filled: usize,
            to: usize,
            top: i32,
            height: i32,
            empty: Piece,
        }
        let mut open: Vec<Open> = Vec::new();
        let mut next = 0;
        for (n, row) in table.rows.iter().enumerate() {
            let top = y;
            let ground = self.style(*row).ground.filter(|_| *row != id);
            let behind = self.page.pieces.len();
            let across = Piece { x: flow.x, y: top, w: widths.iter().sum::<i32>() + space * (table.columns as i32 + 1), h: 0, node: *row, link: None, show: Show::Fill(ground.unwrap_or(0)) };
            if ground.is_some() {
                self.put(across);
            }
            while let Some(cell) = table.cells.get(next).filter(|cell| cell.row == n) {
                let columns = cell.column..cell.column + cell.columns;
                let x = flow.x + space * (cell.column as i32 + 1) + widths[..cell.column].iter().sum::<i32>();
                let width = (widths[columns].iter().sum::<i32>() + space * (cell.columns as i32 - 1)).max(1);
                let style = self.style(cell.id);
                let empty = Piece { x, y: top, w: width, h: 0, node: cell.id, link: None, show: Show::Fill(style.ground.unwrap_or(0)) };
                let filled = self.page.pieces.len();
                if style.ground.is_some() && !style.hidden {
                    self.put(empty);
                }
                let height = self.cell(cell.id, x, top, width, within);
                open.push(Open { cell: next, filled, to: self.page.pieces.len(), top, height, empty });
                next += 1;
            }
            // As high as the highest cell that ends here.
            let ends = |open: &Open| table.cells[open.cell].row + table.cells[open.cell].rows == n + 1;
            let low = self.style(*row).height.map_or(0, |height| height.px.clamp(0, 4000));
            let bottom = open.iter().filter(|open| ends(open)).map(|open| open.top + open.height).max().unwrap_or(top).max(top + low);
            for done in open.extract_if(.., |open| ends(open)) {
                let style = self.style(table.cells[done.cell].id);
                let (border, hidden, upright, ground) = (style.border, style.hidden, style.upright, style.ground.is_some() && !style.hidden);
                let ink = style.border_colour.unwrap_or(0xff80_8080);
                let down = bottom - done.top - done.height;
                let down = match upright { Align::Start => 0, Align::Middle => down / 2, Align::End => down };
                for piece in &mut self.page.pieces[done.filled + usize::from(ground)..done.to] {
                    piece.y += down;
                }
                self.frame(done.filled, ground, done.empty, bottom - done.top, border, ink, hidden);
            }
            if ground.is_some() && let Some(piece) = self.page.pieces.get_mut(behind) {
                piece.h = bottom - top;
            }
            y = (bottom + space).min(LOWEST);
        }
        flow.y = y;
    }

    /// What is in a cell, within its border and padding; its whole height.
    fn cell(&mut self, id: Id, x: i32, y: i32, width: i32, within: In) -> i32 {
        let (since, floats) = (self.since, self.floats.len());
        self.since = floats;
        self.name(id);
        let style = self.style(id);
        let (border, align, height) = (style.border, style.align, style.height);
        let padding = [TOP, RIGHT, BOTTOM, LEFT].map(|side| style.padding[side].of(width).max(0));
        let inner = width - padding[LEFT] - padding[RIGHT] - border[LEFT] - border[RIGHT];
        let mut flow = Flow::new(x + border[LEFT] + padding[LEFT], y + border[TOP] + padding[TOP], inner, align);
        self.inside(&mut flow, id, within);
        self.end_line(&mut flow);
        flow.settle();
        let bottom = self.below(flow.y, true) + padding[BOTTOM] + border[BOTTOM];
        self.floats.truncate(floats);
        self.since = since;
        (bottom - y).max(height.map_or(0, |height| height.px.clamp(0, 4000)))
    }

    // Rows and columns of boxes.

    /// The children that are boxes: elements, and text that says something.
    fn boxes(&self, id: Id) -> Vec<Id> {
        self.document.children(id).filter(|id| match self.document.what(*id) {
            What::Text(text) => !text.chars().all(blank),
            What::Element(_) => self.style(*id).display != Display::None,
        }).collect()
    }

    /// One of them at its place; its height.
    fn child(&mut self, id: Id, x: i32, y: i32, width: i32, within: In) -> i32 {
        let is_block = self.document.element(id).is_some() && !self.style(id).is_inline();
        if !is_block {
            let (since, floats) = (self.since, self.floats.len());
            self.since = floats;
            let mut flow = Flow::new(x, y, width, self.style(id).align);
            self.node(&mut flow, id, within);
            self.end_line(&mut flow);
            self.since = since;
            self.floats.truncate(floats);
            return flow.y - y;
        }
        let within = if self.document.name(id) == "summary" { In { link: Some(id), ..within } } else { within };
        let margin = self.style(id).margin;
        let side = |side: usize| margin[side].map_or(0, |margin| margin.of(width));
        let inner = (width - side(LEFT) - side(RIGHT)).max(1);
        let own = self.outer(id, width).filter(|_| self.style(id).most_width.is_some()).unwrap_or(inner).min(inner);
        self.apart(id, x + side(LEFT), y + side(TOP), own, within) + side(TOP) + side(BOTTOM)
    }

    /// Boxes beside each other: each with its place, and all as high as the
    /// highest one.
    fn beside(&mut self, y: i32, boxes: &[(Id, i32, i32)], upright: Align, within: In) -> i32 {
        let mut heights = Vec::with_capacity(boxes.len());
        for (id, x, width) in boxes {
            let from = self.page.pieces.len();
            let height = self.child(*id, *x, y, *width, within);
            heights.push((from, self.page.pieces.len(), height));
        }
        let highest = heights.iter().map(|(_, _, height)| *height).max().unwrap_or(0).max(0);
        if upright != Align::Start {
            for (from, to, height) in heights {
                let down = if upright == Align::Middle { (highest - height) / 2 } else { highest - height };
                for piece in &mut self.page.pieces[from..to] {
                    piece.y += down;
                }
            }
        }
        highest
    }

    fn flex(&mut self, flow: &mut Flow, id: Id, within: In) {
        let style = self.style(id);
        let (column, wrap, gap, between, align, upright) = (style.column, style.wrap, style.gap, style.between, style.align, style.upright);
        let boxes = self.boxes(id);
        if column {
            for (n, child) in boxes.into_iter().enumerate() {
                if n > 0 {
                    flow.gap += gap;
                }
                self.node(flow, child, within);
                self.end_line(flow);
            }
            return;
        }
        let mut wants: Vec<(Id, i32, i32)> = Vec::new();
        for child in boxes {
            let (mut least, mut most) = self.child_wants(child);
            if let Some(width) = self.style(child).width.filter(|width| width.part > 0 && self.document.element(child).is_some()) {
                most = width.of(flow.width).max(1);
                least = least.min(most);
            }
            if self.document.name(child) == "img" {
                least = least.min(most);
            }
            wants.push((child, least.min(flow.width), most.min(flow.width)));
        }
        let mut from = 0;
        while from < wants.len() {
            // Those that go into one row.
            let (mut to, mut low, mut high) = (from, 0, 0);
            while to < wants.len() {
                let space = if to > from { gap } else { 0 };
                let (_, least, most) = wants[to];
                if to > from && (low + least + space > flow.width || (wrap && high + most + space > flow.width)) {
                    break;
                }
                (low, high) = (low + least + space, high + most + space);
                to += 1;
            }
            let row = &wants[from..to];
            let room = flow.width - gap * (row.len() as i32 - 1);
            let least: Vec<i32> = row.iter().map(|(_, least, _)| *least).collect();
            let most: Vec<i32> = row.iter().map(|(_, _, most)| *most).collect();
            let mut widths = share(&least, &most, room);
            let mut free = (room - widths.iter().sum::<i32>()).max(0);
            let growing: Vec<usize> = (0..row.len()).filter(|n| self.document.element(row[*n].0).is_some() && self.style(row[*n].0).grow).collect();
            for (n, place) in growing.iter().enumerate() {
                let more = free / (growing.len() - n) as i32;
                widths[*place] += more;
                free -= more;
            }
            // `margin-left: auto` pushes the rest away.
            let pushes = row.iter().position(|(child, ..)| self.document.element(*child).is_some() && self.style(*child).margin[LEFT].is_none());
            let mut x = flow.x + match align {
                _ if between || pushes.is_some() => 0,
                Align::Start => 0,
                Align::Middle => free / 2,
                Align::End => free,
            };
            let mut places = Vec::with_capacity(row.len());
            for (n, ((child, ..), width)) in row.iter().zip(&widths).enumerate() {
                if pushes == Some(n) {
                    x += free;
                } else if between && n > 0 && pushes.is_none() {
                    x += free / (row.len() as i32 - 1);
                }
                places.push((*child, x, *width));
                x += width + gap;
            }
            flow.settle();
            flow.y = (flow.y + self.beside(flow.y, &places, upright, within)).min(LOWEST);
            from = to;
            if from < wants.len() {
                flow.y += gap;
            }
        }
    }

    fn grid(&mut self, flow: &mut Flow, id: Id, within: In) {
        let style = self.style(id);
        let (columns, gap, upright) = (i32::from(style.columns).max(1), style.gap, style.upright);
        let boxes = self.boxes(id);
        // No narrower than something can be read in.
        let columns = columns.min((flow.width + gap) / (80 + gap)).max(1);
        let width = ((flow.width - gap * (columns - 1)) / columns).max(1);
        for (n, row) in boxes.chunks(columns as usize).enumerate() {
            flow.settle();
            if n > 0 {
                flow.y += gap;
            }
            let places: Vec<(Id, i32, i32)> = (0..).zip(row).map(|(n, child)| (*child, flow.x + n * (width + gap), width)).collect();
            flow.y = (flow.y + self.beside(flow.y, &places, upright, within)).min(LOWEST);
        }
    }
}

/// Lay out a page `width` pixels wide.
pub fn layout(document: &Document, styles: &[Style], letters: &mut dyn Letters, around: &dyn Around, width: i32) -> Layout {
    let seen = |id: Option<Id>| id.and_then(|id| styles[id as usize].ground);
    let ground = seen(Some(Document::ROOT)).or_else(|| seen(document.first("body"))).unwrap_or_else(|| styles[0].on);
    let mut engine = Engine {
        document, styles, letters, around, page: Layout { ground, ..Layout::default() }, floats: Vec::new(), since: 0,
        wide: alloc::vec![None; document.len()],
        turkish: document.attribute(Document::ROOT, "lang").is_some_and(|lang| lang.get(..2).is_some_and(|lang| lang.eq_ignore_ascii_case("tr"))),
    };
    let mut flow = Flow::new(0, 0, width.clamp(40, 1 << 16), Align::Start);
    engine.block(&mut flow, Document::ROOT, In::default());
    engine.end_line(&mut flow);
    flow.settle();
    engine.page.height = engine.below(flow.y, true);
    engine.page
}

/// The page's own words, piece by piece: for finding, and for reading aloud.
pub fn find(page: &Layout, wanted: &str, after: usize) -> Option<usize> {
    let small = |text: &str| -> String { text.chars().flat_map(char::to_lowercase).collect() };
    let wanted = small(wanted);
    if wanted.is_empty() || page.pieces.is_empty() {
        return None;
    }
    let all = page.pieces.len();
    (0..all).map(|n| (after + n) % all).find(|n| small(page.text(&page.pieces[*n])).contains(&wanted))
}

/// `details` that were opened or closed.
pub type Turned = BTreeSet<Id>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::{Css, Media};
    use crate::style::{Base, styles};
    use std::format;

    /// Letters half as wide as their size, on a line of its size.
    struct Plain;
    impl Letters for Plain {
        fn width(&mut self, font: Font, text: &str) -> i32 {
            text.chars().count() as i32 * i32::from(font.size) / 2
        }
        fn height(&mut self, font: Font) -> (i32, i32) {
            (i32::from(font.size) * 3 / 4, i32::from(font.size) / 4)
        }
    }
    struct Known;
    impl Around for Known {
        fn picture(&self, _: Id) -> Option<(i32, i32)> {
            Some((200, 100))
        }
        fn turned(&self, _: Id) -> bool {
            false
        }
    }
    struct Nothing;
    impl Around for Nothing {
        fn picture(&self, _: Id) -> Option<(i32, i32)> {
            None
        }
        fn turned(&self, _: Id) -> bool {
            true
        }
    }

    fn page_with(css: &str, html: &str, width: i32, around: &dyn Around) -> Layout {
        let document = Document::parse(html);
        let mut sheet = Css::new(Media { width, height: 600, dark: false });
        sheet.add("body{margin:0}");
        sheet.add(css);
        let styles = styles(&document, &sheet, &Base::LIGHT);
        layout(&document, &styles, &mut Plain, around, width)
    }
    fn page(css: &str, html: &str, width: i32) -> Layout {
        page_with(css, html, width, &Known)
    }
    /// The words with their places: `x,y:text`, letters are 8 by 16.
    fn words(page: &Layout) -> String {
        let mut all: Vec<String> = Vec::new();
        for piece in &page.pieces {
            match piece.show {
                Show::Text { .. } => all.push(format!("{},{}:{}", piece.x, piece.y, page.text(piece))),
                Show::Picture => all.push(format!("{},{}[{}x{}]", piece.x, piece.y, piece.w, piece.h)),
                Show::Control(_) => all.push(format!("{},{}<{}x{}>", piece.x, piece.y, piece.w, piece.h)),
                Show::Fill(_) => {}
            }
        }
        all.join(" ")
    }
    fn fills(page: &Layout) -> Vec<(i32, i32, i32, i32, u32)> {
        page.pieces.iter().filter_map(|p| if let Show::Fill(ink) = p.show { Some((p.x, p.y, p.w, p.h, ink & 0xff_ffff)) } else { None }).collect()
    }

    #[test]
    fn words_go_into_lines() {
        assert_eq!(words(&page("", "one  two\n three", 80)), "0,0:one two 0,16:three");
        assert_eq!(words(&page("", "one<b>two</b> three", 80)), "0,0:one 24,0:two 0,16:three");
        assert_eq!(words(&page("", "a<br>b<br><br>c", 80)), "0,0:a 0,16:b 0,48:c");
        assert_eq!(words(&page("", "abcdefghijklmno pq", 80)), "0,0:abcdefghij 0,16:klmno pq");
        assert_eq!(words(&page("", "x abcdefghijkl", 80)), "0,0:x 0,16:abcdefghij 0,32:kl");
        assert_eq!(words(&page("", "a <i> b </i> c", 80)), "0,0:a 16,0:b 32,0:c");
        assert_eq!(words(&page("", "a&nbsp;b c-d", 32)), "0,0:a\u{a0}b 0,16:c-d");
        assert_eq!(words(&page("", "ab 漢字漢字", 40)), "0,0:ab 漢字 0,16:漢字");
        assert_eq!(words(&page("body{text-align:center}", "abcd", 80)), "24,0:abcd");
        assert_eq!(words(&page("body{text-align:right;white-space:nowrap}", "ab cd ef gh", 40)), "0,0:ab cd ef gh");
        assert_eq!(words(&page("body{text-transform:uppercase}", "<html lang=tr>ısı in", 80)), "0,0:ISI İN");
        assert_eq!(words(&page("", "a<span hidden>b</span>c<span style='visibility:hidden'>d</span>e", 80)), "0,0:a 8,0:c 24,0:e");
    }

    #[test]
    fn blanks_can_be_kept() {
        assert_eq!(words(&page("pre{font-size:16px;margin:0}", "<pre>a  b\n\n\tc</pre>", 300)), "0,0:a  b 0,32:        c");
        assert_eq!(words(&page("p{white-space:pre-wrap;margin:0}", "<p>a  b c", 32)), "0,0:a 24,0:b 0,16:c");
        assert_eq!(words(&page("p{white-space:pre-line;margin:0}", "<p>a  b\n c", 80)), "0,0:a b 0,16:c");
    }

    #[test]
    fn blocks_are_below_each_other_with_one_space() {
        assert_eq!(words(&page("", "<p>a<p>b<div>c</div>", 80)), "0,16:a 0,48:b 0,80:c");
        assert_eq!(words(&page("div{margin:10px;padding:5px;width:50px}", "<div>a</div><div>b</div>", 80)), "15,15:a 15,51:b");
        assert_eq!(words(&page("div{margin:0 auto;width:40px}", "<div>a</div>", 80)), "20,0:a");
        assert_eq!(words(&page("div{max-width:50%;margin-left:auto}", "<div>a</div>", 80)), "40,0:a");
        // The space of what is within is that of what is around.
        assert_eq!(words(&page("", "<div><p>a</p></div>b", 80)), "0,16:a 0,48:b");
        let page = page("div{background:#010203;border:2px solid #040506;height:30px;padding:3px}", "<div>a</div>b", 80);
        assert_eq!(words(&page), "5,5:a 0,40:b");
        assert_eq!(fills(&page), [(0, 0, 80, 40, 0x01_0203), (0, 0, 80, 2, 0x04_0506), (78, 0, 2, 40, 0x04_0506), (0, 38, 80, 2, 0x04_0506), (0, 0, 2, 40, 0x04_0506)]);
        assert_eq!((page.width, page.height), (80, 56));
    }

    #[test]
    fn lists_have_marks_and_count() {
        assert_eq!(words(&page("ul,ol{margin:0}", "<ul><li>a<li><p style='margin:0'>b</ul>", 200)), "17,0:• 32,0:a 17,16:• 32,16:b");
        assert_eq!(words(&page("ul,ol{margin:0}", "<ol start=9><li>a<li>b<li value=3>c</ol>", 200)), "9,0:9. 32,0:a 1,16:10. 32,16:b 9,32:3. 32,32:c");
        assert_eq!(words(&page("ul{margin:0;list-style:none}", "<ul><li>a", 200)), "32,0:a");
        assert_eq!([1, 4, 26, 27, 703, 1994].map(|n| count(n, Marker::Letter { large: false })), ["a.", "d.", "z.", "aa.", "aaa.", "bxr."]);
        assert_eq!([4, 1994, 4000, -3].map(|n| count(n, Marker::Roman { large: true })), ["IV.", "MCMXCIV.", "4000.", "-3."]);
    }

    #[test]
    fn tables_share_the_room() {
        let css = "table{border-spacing:0} td,th{padding:0}";
        assert_eq!(words(&page(css, "<table><tr><td>ab<td>c<tr><td>d<td>efg</table>", 200)), "0,0:ab 16,0:c 0,16:d 16,16:efg");
        assert_eq!(words(&page(css, "<table width=100%><tr><td>ab<td>cd</table>", 200)), "0,0:ab 100,0:cd");
        // Over two columns, over two rows.
        assert_eq!(words(&page(css, "<table><tr><td colspan=2>abcdef<td>g<tr><td>h<td>i</table>", 200)), "0,0:abcdef 48,0:g 0,16:h 24,16:i");
        assert_eq!(words(&page(css, "<table><tr><td rowspan=2 valign=top>a<td>b<tr><td>c</table>", 200)), "0,0:a 8,0:b 8,16:c");
        assert_eq!(words(&page(css, "<table><tr><td>a<td>b<br>c</table>", 200)), "0,8:a 8,0:b 8,16:c");
        // Too little room: the words are broken, or it is wider.
        assert_eq!(words(&page(css, "<table><tr><td>aa bb<td>cc</table>", 40)), "0,0:aa 0,16:bb 24,8:cc");
        assert_eq!(page(css, "<table><tr><td>aaaaaaaa<td>bbbbbbbb</table>", 64).width, 128);
        assert_eq!(words(&page(css, "<table><caption>t</caption><thead><tr><th>a</thead><tbody><tr><td>b</table>", 80)), "0,0:t 0,16:a 0,32:b");
        let page = page("table{border-collapse:collapse} td{border:1px solid #010101} tr{background:#020202}", "<table><tr><td>a</table>", 80);
        assert_eq!(fills(&page)[0], (0, 0, 14, 22, 0x02_0202));
        assert_eq!(fills(&page).len(), 5);
    }

    #[test]
    fn text_flows_past_what_floats() {
        let css = "i{float:left;width:32px;height:32px} b{float:right;font-weight:normal}";
        assert_eq!(words(&page(css, "<i>f</i>aa bb cc dd ee", 80)), "0,0:f 32,0:aa bb 32,16:cc dd 0,32:ee");
        assert_eq!(words(&page(css, "<b>f</b>aa bb cc dd", 64)), "56,0:f 0,0:aa bb 0,16:cc dd");
        assert_eq!(words(&page(&format!("{css} p{{clear:both;margin:0}}"), "<i>f</i>a<p>b", 80)), "0,0:f 32,0:a 0,32:b");
        assert_eq!(page(css, "<i>f</i>", 80).height, 32);
        // Two beside each other, and one that has no room any more.
        assert_eq!(words(&page(css, "<i>1</i><i>2</i><i>3</i>", 80)), "0,0:1 32,0:2 0,32:3");
    }

    #[test]
    fn pictures_and_controls_are_in_the_line() {
        assert_eq!(words(&page("", "a <img src=x> b", 400)), "16,0[200x100] 0,88:a 224,88:b");
        assert_eq!(words(&page("", "<img src=x>", 100)), "0,0[100x50]");
        assert_eq!(words(&page("", "<img src=x width=50><img src=x height=50><img src=x width=30 height=40>", 400)), "0,25[50x25] 50,0[100x50] 150,10[30x40]");
        assert_eq!(words(&page_with("", "<img src=x alt='a cat'><img src=y width=9 height=8><img>", 400, &Nothing)), "40,4[9x8] 0,0:a cat");
        assert_eq!(words(&page("", "<input size=4><button>ab</button><input type=hidden>", 400)), "0,2<40x21> 40,0<34x23>");
        assert_eq!(words(&page("span{display:inline-block;padding:4px;margin:2px}", "a<span>b c</span>d", 400)), "14,6:b c 0,6:a 44,6:d");
    }

    #[test]
    fn boxes_beside_each_other() {
        let css = "div{display:flex} p{margin:0}";
        assert_eq!(words(&page(css, "<div><p>ab</p> <p>cd</p>e</div>f", 200)), "0,0:ab 16,0:cd 32,0:e 0,16:f");
        assert_eq!(words(&page(&format!("{css} div{{gap:10px;justify-content:space-between}}"), "<div><p>ab<p>cd</div>", 200)), "0,0:ab 184,0:cd");
        assert_eq!(words(&page(&format!("{css} p{{flex:1}}"), "<div><p>ab<p>cd</div>", 200)), "0,0:ab 100,0:cd");
        assert_eq!(words(&page(&format!("{css} div{{flex-wrap:wrap}}"), "<div><p>abcd<p>efgh<p>ij</div>", 70)), "0,0:abcd 32,0:efgh 0,16:ij");
        assert_eq!(words(&page(&format!("{css} div{{align-items:center}}"), "<div><p>a<br>b<p>c</div>", 70)), "0,0:a 0,16:b 8,8:c");
        assert_eq!(words(&page(&format!("{css} div{{flex-direction:column;gap:4px}}"), "<div><p>a<p>b</div>", 70)), "0,0:a 0,20:b");
        assert_eq!(words(&page("div{display:grid;grid-template-columns:1fr 1fr;gap:10px} p{margin:0}", "<div><p>a<p>b<p>c</div>", 210)), "0,0:a 110,0:b 0,26:c");
        assert_eq!(words(&page(&format!("{css} b{{margin-left:auto;display:block}}"), "<div><p>ab</p><b>c</b></div>", 200)), "0,0:ab 192,0:c");
    }

    #[test]
    fn links_names_and_what_is_folded() {
        let document = Document::parse("<p>a<p id=there>b <a href=x>c d</a> e<details><summary>s</summary>t</details>");
        let styles = styles(&document, &Css::new(Media { width: 300, height: 300, dark: false }), &Base::LIGHT);
        let page = layout(&document, &styles, &mut Plain, &Known, 300);
        let link = document.first("a");
        let piece = page.pieces.iter().find(|p| p.link == link).unwrap();
        assert_eq!((page.text(piece), piece.w), ("c d", 24));
        assert_eq!(page.at(piece.x + 1, piece.y + 1), Some(piece));
        assert_eq!((page.place(&document, "there"), page.place(&document, "top"), page.place(&document, "no")), (Some(piece.y), Some(0), None));
        assert!(words(&page).contains(":▸ ") && words(&page).ends_with(":s"));
        let open = layout(&document, &styles, &mut Plain, &Nothing, 300);
        assert!(words(&open).contains(":▾ ") && words(&open).ends_with(":t"));
        assert_eq!(find(&page, "C D", 0).map(|n| page.pieces[n].link), Some(link));
        assert_eq!(find(&page, "nowhere", 0), None);
    }

    #[test]
    fn no_page_is_too_much() {
        let deep = "<table><tr><td>".repeat(60) + "x";
        assert_eq!(page("", &deep, 300).pieces.len(), 1);
        let deep = "<div style='display:flex;padding:3px'><div style='float:left'>".repeat(60) + "x y";
        assert!(!page("", &deep, 50).pieces.is_empty());
        let deep = "<span style='display:inline-block;margin:-9999px;padding:19999px'>".repeat(100) + "x";
        page("", &deep, 50);
        page("*{width:100%;margin:-50%;padding:1000%;border:99px solid;float:right}", &"<p>a<ul><li>b".repeat(50), 50);
        page("", "<table><tr><td colspan=9999 rowspan=9999>a<tr><td><tr></table><table></table><tr><td>x", 50);
        let long = page("", &"word ".repeat(60_000), 400);
        assert_eq!((long.pieces.len(), long.height), (6000, 96_000));
        page("p{height:99999px;line-height:99999px}", &"<p>".repeat(20_000), 400);
    }
}
