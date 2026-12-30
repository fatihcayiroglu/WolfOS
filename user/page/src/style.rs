//! How each part of a page looks: what browsers do by themselves, then what
//! old attributes say, then the page's sheets.
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;

use crate::css::{self, Css, Declaration, Media};
use crate::html::{Document, Id, What};

/// The largest size or space in pixels: sums of a page's stay far from the
/// end of `i32`.
const MOST: i32 = 20_000;
/// How long a value may get when its variables are put in, and a length may be.
const MOST_VALUE: usize = 2048;
/// How many variables are put into one value: those that hold nothing do not
/// make it longer.
const MOST_PUT_IN: u32 = 1000;
/// How deep brackets and functions of a length may lie in each other. Each takes
/// some of a program's small stack, whatever a page says.
const DEEPEST: u32 = 16;
const MOST_VARIABLES: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Display {
    None,
    Inline,
    Block,
    InlineBlock,
    ListItem,
    Table,
    Rows,
    Row,
    Cell,
    Caption,
    Flex,
    Grid,
    /// Only what is in it counts.
    Contents,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blanks {
    Normal,
    NoWrap,
    /// As they are, and lines only where they end.
    Pre,
    PreWrap,
    PreLine,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Marker {
    None,
    Disc,
    Circle,
    Square,
    Number,
    Letter { large: bool },
    Roman { large: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Case {
    As,
    Upper,
    Lower,
    First,
}

/// Pixels and thousandths of the room there is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Length {
    pub px: i32,
    pub part: i32,
}

impl Length {
    pub const fn px(px: i32) -> Self {
        Self { px, part: 0 }
    }

    pub fn of(self, room: i32) -> i32 {
        (self.px + (i64::from(room) * i64::from(self.part) / 100_000) as i32).clamp(-MOST, MOST)
    }
}

/// Letters of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Font {
    /// Pixels to an em.
    pub size: u16,
    pub bold: bool,
    pub italic: bool,
    /// Every one as wide as the others.
    pub mono: bool,
}

/// The four sides, from the top as a clock goes.
pub const TOP: usize = 0;
pub const RIGHT: usize = 1;
pub const BOTTOM: usize = 2;
pub const LEFT: usize = 3;

#[derive(Clone, Debug)]
pub struct Style {
    pub display: Display,
    /// 64 to a pixel.
    size: i32,
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub colour: u32,
    /// Its own ground, and the one that is seen behind it.
    pub ground: Option<u32>,
    pub on: u32,
    pub align: Align,
    pub blanks: Blanks,
    pub case: Case,
    pub under: bool,
    pub struck: bool,
    pub hidden: bool,
    pub marker: Marker,
    /// Thousandths of the size; 0 is as the letters want it.
    line: i32,
    /// `None` is `auto`.
    pub margin: [Option<Length>; 4],
    pub padding: [Length; 4],
    pub border: [i32; 4],
    pub border_colour: Option<u32>,
    pub width: Option<Length>,
    pub height: Option<Length>,
    pub most_width: Option<Length>,
    pub least_width: Option<Length>,
    /// Higher and lower than the line, in pixels.
    pub raised: i32,
    /// Flex and grid.
    pub column: bool,
    pub wrap: bool,
    pub grow: bool,
    pub gap: i32,
    pub between: bool,
    /// Between the cells of a table.
    pub spacing: i32,
    /// Where something lower than its row is.
    pub upright: Align,
    pub clear: bool,
    /// How many columns a grid has; 0 if it does not say so.
    pub columns: u16,
    /// Taken out to a side, on which text flows past it elsewhere.
    pub float: Option<Align>,
    variables: Option<Rc<BTreeMap<String, String>>>,
}

/// How pages look where they do not say.
#[derive(Clone, Copy, Debug)]
pub struct Base {
    pub ground: u32,
    pub text: u32,
    pub link: u32,
    /// Pixels to an em.
    pub size: u16,
    /// Whether what pages say of colours counts.
    pub colours: bool,
}

impl Base {
    pub const LIGHT: Self = Self { ground: 0xffff_ffff, text: 0xff1a_1a1a, link: 0xff1a_4fb4, size: 16, colours: true };
    pub const DARK: Self = Self { ground: 0xff16_1a22, text: 0xffe6_e6e6, link: 0xff8a_b4f8, size: 16, colours: true };
}

impl Style {
    fn first(base: &Base) -> Self {
        Self {
            display: Display::Block, size: i32::from(base.size.clamp(6, 96)) * 64, bold: false, italic: false, mono: false, colour: base.text, ground: None,
            on: base.ground, align: Align::Start, blanks: Blanks::Normal, case: Case::As, under: false, struck: false, hidden: false, marker: Marker::Disc,
            line: 0, margin: [Some(Length::px(0)); 4], padding: [Length::px(0); 4], border: [0; 4], border_colour: None, width: None, height: None,
            most_width: None, least_width: None, raised: 0, column: false, wrap: false, grow: false, gap: 0, between: false, columns: 0, float: None,
            spacing: 2, upright: Align::Start, clear: false, variables: None,
        }
    }

    /// What of its parent's is its own too.
    fn below(&self) -> Self {
        Self {
            display: Display::Inline, ground: None, margin: [Some(Length::px(0)); 4], padding: [Length::px(0); 4], border: [0; 4], border_colour: None,
            width: None, height: None, most_width: None, least_width: None, column: false, wrap: false, grow: false, gap: 0, between: false, columns: 0,
            float: None, upright: Align::Start, clear: false, variables: self.variables.clone(), ..*self
        }
    }

    pub fn font(&self) -> Font {
        Font { size: ((self.size + 32) / 64) as u16, bold: self.bold, italic: self.italic, mono: self.mono }
    }

    /// How high a line is, if the page says so.
    pub fn line(&self) -> Option<i32> {
        (self.line > 0).then(|| (i64::from(self.size) * i64::from(self.line) / 64_000) as i32)
    }

    pub fn is_inline(&self) -> bool {
        matches!(self.display, Display::Inline | Display::InlineBlock | Display::Contents)
    }
}

/// Names of colours, in order.
const COLOURS: &str = include_str!("colours.txt");

fn named(name: &str) -> Option<u32> {
    COLOURS.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')).and_then(|hex| u32::from_str_radix(hex, 16).ok())
}

/// A number in thousandths at the start of `text`, and the rest.
fn number(text: &str) -> Option<(i64, &str)> {
    let (no, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let whole = digits.bytes().take_while(u8::is_ascii_digit).count();
    let mut value = digits[..whole].bytes().fold(0i64, |n, b| (n * 10 + i64::from(b - b'0')).min(1 << 40)) * 1000;
    let mut rest = &digits[whole..];
    let mut parts = 0;
    if let Some(after) = rest.strip_prefix('.') {
        parts = after.bytes().take_while(u8::is_ascii_digit).count();
        value += after.bytes().take(parts).take(3).zip([100, 10, 1]).map(|(b, of)| i64::from(b - b'0') * of).sum::<i64>();
        if parts > 0 {
            rest = &after[parts..];
        }
    }
    (whole + parts > 0).then_some((if no { -value } else { value }, rest))
}

fn channel(text: &str) -> Option<u32> {
    let (value, rest) = number(text.trim())?;
    let value = match rest.trim() {
        "" => value / 1000,
        "%" => value * 255 / 100_000,
        _ => return None,
    };
    Some(value.clamp(0, 255) as u32)
}

/// A hue of 360 (in thousandths) and two parts of a hundred.
fn from_hue(hue: i64, full: i64, light: i64) -> u32 {
    let (full, light) = (full.clamp(0, 100_000), light.clamp(0, 100_000));
    let hue = hue.rem_euclid(360_000);
    let strong = full * light.min(100_000 - light) / 100_000;
    let one = |n: i64| {
        let k = (n * 30_000 + hue).rem_euclid(360_000) / 30;
        let at = (k - 3000).min(9000 - k).clamp(-1000, 1000);
        ((light - strong * at / 1000) * 255 / 100_000).clamp(0, 255) as u32
    };
    0xff00_0000 | one(0) << 16 | one(8) << 8 | one(4)
}

/// `colour` with `alpha` of 255 over `on`.
fn over(colour: u32, alpha: u32, on: u32) -> u32 {
    let mix = |shift: u32| ((colour >> shift & 255) * alpha + (on >> shift & 255) * (255 - alpha)) / 255;
    0xff00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0)
}

/// A colour as it is over `on`: `Some(None)` if it is not seen.
fn colour(text: &str, on: u32) -> Option<Option<u32>> {
    let text = text.trim().to_ascii_lowercase();
    let seen = |colour: u32, alpha: u32| match alpha {
        0 => None,
        255 => Some(colour | 0xff00_0000),
        alpha => Some(over(colour, alpha, on)),
    };
    if text == "transparent" {
        return Some(None);
    }
    if let Some(hex) = text.strip_prefix('#') {
        let n = u32::from_str_radix(hex, 16).ok().filter(|_| !hex.starts_with('+'))?;
        let double = |n: u32| (0..4).fold(0, |all, at| all | (n >> (4 * at) & 15) * 17 << (8 * at));
        return Some(match hex.len() {
            3 => seen(double(n), 255),
            4 => seen(double(n) >> 8, double(n) & 255),
            6 => seen(n, 255),
            8 => seen(n >> 8, n & 255),
            _ => return None,
        });
    }
    if let Some((name, words)) = text.split_once('(') {
        let words = words.strip_suffix(')')?;
        let parts: Vec<&str> = words.split([',', '/', ' ']).filter(|part| !part.is_empty()).collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let alpha = match parts.get(3) {
            Some(part) => {
                let (value, rest) = number(part)?;
                (if rest == "%" { value * 255 / 100_000 } else { value * 255 / 1000 }).clamp(0, 255) as u32
            }
            None => 255,
        };
        let colour = match name {
            "rgb" | "rgba" => channel(parts[0])? << 16 | channel(parts[1])? << 8 | channel(parts[2])?,
            "hsl" | "hsla" => from_hue(number(parts[0])?.0, number(parts[1])?.0, number(parts[2])?.0),
            _ => return None,
        };
        return Some(seen(colour, alpha));
    }
    named(&text).map(|colour| seen(colour, 255))
}

/// A length: `em` and `rem` are in 64ths of a pixel.
pub fn length(text: &str, em: i32, rem: i32, media: Media) -> Option<Length> {
    if text.len() > MOST_VALUE {
        return None;
    }
    length_in(text, em, rem, media, DEEPEST)
}

/// A length that may have functions `deep` in each other.
fn length_in(text: &str, em: i32, rem: i32, media: Media, deep: u32) -> Option<Length> {
    let text = text.trim();
    let small = |value: i64| value.clamp(-i64::from(MOST), i64::from(MOST)) as i32;
    if let Some(inner) = text.strip_suffix(')') {
        let (name, inner) = inner.split_once('(')?;
        let deep = deep.checked_sub(1)?;
        return match name.trim() {
            "calc" | "" | "-webkit-calc" => sum(inner, em, rem, media, deep),
            "min" | "max" | "clamp" => {
                let mut all = Vec::new();
                for part in inner.split(',') {
                    all.push(sum(part, em, rem, media, deep)?);
                }
                // How wide the room is, is not known yet: the window stands
                // for it.
                let of = |length: &Length| length.of(media.width);
                match (name.trim(), &*all) {
                    ("clamp", [least, wanted, most]) => Some(if of(wanted) > of(most) { *most } else if of(wanted) < of(least) { *least } else { *wanted }),
                    ("min", all) => all.iter().min_by_key(|length| of(length)).copied(),
                    ("max", all) => all.iter().max_by_key(|length| of(length)).copied(),
                    _ => None,
                }
            }
            _ => None,
        };
    }
    let (value, unit) = number(text)?;
    let px = |num: i64, den: i64| {
        let px = value * num / den;
        // Something is not nothing.
        let px = if px == 0 && value > 0 && num > 0 { 1 } else { px };
        Some(Length::px(small(px)))
    };
    match &*unit.to_ascii_lowercase() {
        "%" => Some(Length { px: 0, part: value.clamp(-1_000_000, 1_000_000) as i32 }),
        "" if value == 0 => px(0, 1),
        "px" => px(1, 1000),
        "em" => px(em.into(), 64_000),
        "rem" => px(rem.into(), 64_000),
        "ch" | "ex" => px(em.into(), 128_000),
        "pt" => px(4, 3000),
        "pc" => px(16, 1000),
        "in" => px(96, 1000),
        "cm" => px(9600, 254_000),
        "mm" => px(960, 254_000),
        "vw" | "dvw" | "svw" => px(media.width.into(), 100_000),
        "vh" | "dvh" | "svh" => px(media.height.into(), 100_000),
        _ => None,
    }
}

/// `100% - 2 * 1em`: what is in a `calc()`.
fn sum(text: &str, em: i32, rem: i32, media: Media, deep: u32) -> Option<Length> {
    let mut total = Length::default();
    let (mut rest, mut sign) = (text.trim(), 1);
    loop {
        // To the next + or - that has blanks around it, outside of brackets.
        let (mut end, mut deeper) = (rest.len(), 0i32);
        let bytes = rest.as_bytes();
        for (at, b) in bytes.iter().enumerate() {
            match b {
                b'(' => deeper += 1,
                b')' => deeper -= 1,
                b'+' | b'-' if deeper == 0 && at > 0 && bytes[at - 1] == b' ' && bytes.get(at + 1) == Some(&b' ') => {
                    end = at;
                    break;
                }
                _ => {}
            }
        }
        let part = product(&rest[..end], em, rem, media, deep)?;
        total.px = (total.px + sign * part.px).clamp(-MOST, MOST);
        total.part = (total.part + sign * part.part).clamp(-1_000_000, 1_000_000);
        if end == rest.len() {
            return Some(total);
        }
        sign = if bytes[end] == b'-' { -1 } else { 1 };
        rest = rest[end + 1..].trim();
    }
}

/// `2 * 1em / 3`: a sheet says how many factors there are, so none of them may
/// take from the stack.
fn product(text: &str, em: i32, rem: i32, media: Media, deep: u32) -> Option<Length> {
    let plain = |text: &str| number(text.trim()).filter(|(_, rest)| rest.is_empty()).map(|(value, _)| value);
    let mut text = text.trim();
    // What the length is multiplied with and divided by, in thousandths; the
    // last ones are about it first.
    let mut factors = Vec::new();
    loop {
        if let Some((left, right)) = text.split_once('*').filter(|_| !text.starts_with('(')) {
            let (by, what) = match (plain(left), plain(right)) {
                (Some(by), _) => (by, right),
                (_, Some(by)) => (by, left),
                _ => return None,
            };
            factors.push((by, 1000));
            text = what.trim();
        } else if let Some((left, right)) = text.rsplit_once('/').filter(|_| !text.ends_with(')')) {
            factors.push((1000, plain(right).filter(|by| *by != 0)?));
            text = left.trim();
        } else {
            break;
        }
    }
    let one = match text.strip_prefix('(').and_then(|text| text.strip_suffix(')')) {
        Some(inner) => sum(inner, em, rem, media, deep.checked_sub(1)?)?,
        None => length_in(text, em, rem, media, deep)?,
    };
    Some(factors.into_iter().rev().fold(one, |one, (times, by)| {
        let part = |n: i32| (i64::from(n) * times / by).clamp(-1_000_000, 1_000_000) as i32;
        Length { px: part(one.px).clamp(-MOST, MOST), part: part(one.part) }
    }))
}

struct Maker<'a> {
    document: &'a Document,
    css: &'a Css,
    base: &'a Base,
    /// The size the root's `rem` is.
    rem: i32,
}

/// The value with each `var(--name, else)` replaced; `None` if one is missing.
/// `left` is how many more may be.
fn put_in(value: &str, variables: Option<&BTreeMap<String, String>>, deep: u32, left: &mut u32) -> Option<String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(at) = rest.find("var(") {
        out.push_str(&rest[..at]);
        let inner = &rest[at + 4..];
        let mut open = 1;
        let end = inner.bytes().position(|b| {
            open += i32::from(b == b'(') - i32::from(b == b')');
            open == 0
        })?;
        let (name, other) = match inner[..end].split_once(',') {
            Some((name, other)) => (name.trim(), Some(other)),
            None => (inner[..end].trim(), None),
        };
        let found = variables.and_then(|all| all.get(name)).map(String::as_str).or(other)?;
        if deep == 0 || out.len() + found.len() > MOST_VALUE {
            return None;
        }
        *left = left.checked_sub(1)?;
        out.push_str(&put_in(found.trim(), variables, deep - 1, left)?);
        rest = &inner[end + 1..];
    }
    out.push_str(rest);
    (out.len() <= MOST_VALUE).then_some(out)
}

fn words(value: &str) -> Vec<&str> {
    let (mut out, mut from, mut deep) = (Vec::new(), None, 0i32);
    for (at, b) in value.bytes().enumerate() {
        deep += i32::from(b == b'(') - i32::from(b == b')');
        match (b.is_ascii_whitespace() && deep <= 0, from) {
            (false, None) => from = Some(at),
            (true, Some(start)) => {
                out.push(&value[start..at]);
                from = None;
            }
            _ => {}
        }
    }
    out.extend(from.map(|start| &value[start..]));
    out
}

impl Maker<'_> {
    fn is_heading(name: &str) -> Option<usize> {
        ["h1", "h2", "h3", "h4", "h5", "h6"].iter().position(|h| *h == name)
    }

    /// What browsers do with this element by themselves.
    fn default(&self, id: Id, style: &mut Style) {
        let name = self.document.name(id);
        let em = |style: &Style, thousandths: i32| Some(Length::px((i64::from(style.size) * i64::from(thousandths) / 64_000) as i32));
        let around = |style: &mut Style, thousandths| {
            let space = em(style, thousandths);
            (style.margin[TOP], style.margin[BOTTOM]) = (space, space);
        };
        style.display = match name {
            "head" | "script" | "style" | "title" | "meta" | "link" | "base" | "template" | "param" | "source" | "track" | "area" | "map" | "datalist" | "svg"
            | "math" | "noembed" | "noframes" | "colgroup" | "col" | "iframe" | "frame" | "embed" | "dialog" => Display::None,
            "html" | "body" | "div" | "p" | "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dir" | "dl" | "dt" | "dd" | "fieldset"
            | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "legend" | "listing"
            | "main" | "menu" | "nav" | "ol" | "pre" | "search" | "section" | "summary" | "ul" | "xmp" | "plaintext" => Display::Block,
            "li" => Display::ListItem,
            "table" => Display::Table,
            "thead" | "tbody" | "tfoot" => Display::Rows,
            "tr" => Display::Row,
            "td" | "th" => Display::Cell,
            "caption" => Display::Caption,
            "img" | "input" | "button" | "select" | "textarea" => Display::InlineBlock,
            _ => Display::Inline,
        };
        if let Some(n) = Self::is_heading(name) {
            style.size = (i64::from(style.size) * [2000, 1500, 1170, 1000, 830, 670][n] / 1000) as i32;
            style.bold = true;
            around(style, [670, 830, 1000, 1330, 1670, 2330][n]);
        }
        match name {
            "body" => style.margin = [Some(Length::px(8)); 4],
            "p" | "dl" | "ul" | "ol" | "menu" | "dir" | "figure" | "blockquote" | "pre" | "listing" | "xmp" => {
                let list = matches!(name, "ul" | "ol" | "menu" | "dir");
                // Lists in lists are not set off.
                if !(list && self.document.around(id).any(|id| matches!(self.document.name(id), "ul" | "ol" | "menu" | "dir"))) {
                    around(style, 1000);
                }
                if list {
                    style.padding[LEFT] = Length::px((style.size / 64 * 2).min(40));
                    style.marker = if name == "ol" { Marker::Number } else {
                        match self.document.around(id).filter(|id| matches!(self.document.name(*id), "ul" | "ol")).count() {
                            0 => Marker::Disc,
                            1 => Marker::Circle,
                            _ => Marker::Square,
                        }
                    };
                }
                if matches!(name, "figure" | "blockquote") {
                    (style.margin[LEFT], style.margin[RIGHT]) = (Some(Length::px(32)), Some(Length::px(32)));
                }
                if matches!(name, "pre" | "listing" | "xmp") {
                    (style.mono, style.blanks) = (true, Blanks::Pre);
                    style.size = style.size * 13 / 16;
                }
            }
            "dd" => style.margin[LEFT] = Some(Length::px(32)),
            "hr" => {
                around(style, 500);
                style.border[TOP] = 1;
            }
            "center" => style.align = Align::Middle,
            "th" => (style.bold, style.align) = (true, Align::Middle),
            "table" => {
                style.spacing = 2;
                // Tables are set anew, but for their letters' kind.
                style.align = Align::Start;
                style.blanks = Blanks::Normal;
            }
            "caption" | "legend" => style.align = if name == "caption" { Align::Middle } else { Align::Start },
            "fieldset" => {
                style.border = [1; 4];
                style.padding = [Length::px(8); 4];
            }
            "b" | "strong" => style.bold = true,
            "i" | "em" | "cite" | "dfn" | "var" | "address" => style.italic = true,
            "u" | "ins" => style.under = true,
            "s" | "strike" | "del" => style.struck = true,
            "code" | "kbd" | "samp" | "tt" => {
                if !style.mono {
                    style.size = style.size * 14 / 16;
                }
                style.mono = true;
            }
            "small" => style.size = style.size * 5 / 6,
            "big" => style.size = style.size * 6 / 5,
            "sub" | "sup" => {
                let size = style.size / 64;
                style.raised += if name == "sup" { size * 35 / 100 } else { -size * 15 / 100 };
                style.size = style.size * 3 / 4;
            }
            "mark" => {
                style.ground = Some(0xffff_e066);
                style.colour = 0xff00_0000;
            }
            "a" if self.document.attribute(id, "href").is_some() => {
                style.colour = self.base.link;
                style.under = true;
            }
            "input" | "button" | "select" | "textarea" => {
                style.size = i32::from(self.base.size) * 64 * 14 / 16;
                (style.bold, style.italic, style.under, style.struck, style.align, style.case) = (false, false, false, false, Align::Start, Case::As);
                style.blanks = Blanks::Normal;
                if name == "input" && self.document.attribute(id, "type").is_some_and(|kind| kind.eq_ignore_ascii_case("hidden")) {
                    style.display = Display::None;
                }
            }
            _ => {}
        }
        if matches!(name, "td" | "th") {
            style.upright = Align::Middle;
        }
    }

    /// What attributes of old say.
    fn attributes(&self, id: Id, style: &mut Style) {
        let Some(element) = self.document.element(id) else { return };
        let name = &*element.name;
        let size = |text: &str| {
            let (value, unit) = number(text.trim())?;
            match unit.trim_start().starts_with('%') {
                true => Some(Length { px: 0, part: value.clamp(0, 1_000_000) as i32 }),
                false => Some(Length::px((value / 1000).clamp(0, MOST.into()) as i32)),
            }
        };
        if element.attribute("hidden").is_some() {
            style.display = Display::None;
        }
        let parent = |names: &[&str]| self.document.around(id).find(|id| names.contains(&self.document.name(*id)));
        if matches!(name, "table" | "td" | "th" | "hr" | "img")
            && let Some(width) = element.attribute("width").and_then(size)
        {
            style.width = Some(width);
        }
        if matches!(name, "img" | "td" | "th")
            && let Some(height) = element.attribute("height").and_then(size)
        {
            style.height = Some(height);
        }
        if self.base.colours
            && let Some(ground) = element.attribute("bgcolor").and_then(|text| colour(text, style.on).or_else(|| colour(&alloc::format!("#{text}"), style.on)))
        {
            style.ground = ground;
        }
        if let Some(align) = element.attribute("align") {
            let align = match &*align.to_ascii_lowercase() {
                "left" => Some(Align::Start),
                "center" | "middle" => Some(Align::Middle),
                "right" => Some(Align::End),
                _ => None,
            };
            match (name, align) {
                (_, None) => {}
                ("img", Some(Align::Middle)) => {}
                ("table", Some(Align::Middle)) => (style.margin[LEFT], style.margin[RIGHT]) = (None, None),
                ("img" | "table", Some(side)) => style.float = Some(side),
                (_, Some(align)) => style.align = align,
            }
        }
        match name {
            "font" => {
                if self.base.colours && let Some(Some(ink)) = element.attribute("color").and_then(|text| colour(text, style.on)) {
                    style.colour = ink;
                }
                if let Some(size) = element.attribute("size") {
                    let n = match (size.trim().parse::<i32>().ok(), size.trim().starts_with(['+', '-'])) {
                        (Some(n), true) => 3 + n,
                        (Some(n), false) => n,
                        _ => 3,
                    };
                    style.size = i32::from(self.base.size) * 64 * [10, 13, 16, 18, 24, 32, 48][n.clamp(1, 7) as usize - 1] / 16;
                }
            }
            "body" if self.base.colours => {
                if let Some(Some(ink)) = element.attribute("text").and_then(|text| colour(text, style.on)) {
                    style.colour = ink;
                }
            }
            "td" | "th" => {
                let table = parent(&["table"]);
                let told = |name| table.and_then(|table| self.document.attribute(table, name)).and_then(size);
                style.padding = [told("cellpadding").unwrap_or(Length::px(2)); 4];
                if told("border").is_some_and(|border| border.px > 0) {
                    style.border = [1; 4];
                }
                let told = [Some(id), parent(&["tr"])].into_iter().flatten().find_map(|id| self.document.attribute(id, "valign"));
                if let Some(told) = told {
                    style.upright = upright(&told.to_ascii_lowercase()).unwrap_or(style.upright);
                }
                if element.attribute("nowrap").is_some() {
                    style.blanks = Blanks::NoWrap;
                }
                if let Some(row) = parent(&["tr"]).filter(|_| element.attribute("align").is_none())
                    && let Some(align) = self.document.attribute(row, "align")
                {
                    style.align = match &*align.to_ascii_lowercase() { "center" => Align::Middle, "right" => Align::End, _ => Align::Start };
                }
            }
            "table" => {
                if element.attribute("border").and_then(size).is_some_and(|border| border.px > 0) {
                    style.border = [1; 4];
                }
                if let Some(space) = element.attribute("cellspacing").and_then(size) {
                    style.spacing = space.px.min(100);
                }
            }
            "ol" | "ul" | "li" => {
                style.marker = match element.attribute("type") {
                    Some("1") => Marker::Number,
                    Some("a") => Marker::Letter { large: false },
                    Some("A") => Marker::Letter { large: true },
                    Some("i") => Marker::Roman { large: false },
                    Some("I") => Marker::Roman { large: true },
                    _ => style.marker,
                };
            }
            _ => {}
        }
    }

    fn length(&self, value: &str, style: &Style) -> Option<Length> {
        length(value, style.size, self.rem, self.css.media())
    }

    /// One to four lengths for the sides.
    fn sides<T: Copy>(value: &str, one: impl Fn(&str) -> Option<T>) -> Option<[T; 4]> {
        let all: Vec<T> = words(value).into_iter().map(one).collect::<Option<_>>()?;
        Some(match *all {
            [a] => [a; 4],
            [a, b] => [a, b, a, b],
            [a, b, c] => [a, b, c, b],
            [a, b, c, d] => [a, b, c, d],
            _ => return None,
        })
    }

    fn border_width(&self, word: &str, style: &Style) -> Option<i32> {
        match word {
            "thin" => Some(1),
            "medium" => Some(3),
            "thick" => Some(5),
            "none" | "hidden" => Some(0),
            _ => self.length(word, style).map(|width| width.px.clamp(0, 100)),
        }
    }

    fn border(&self, value: &str, style: &mut Style, sides: &[usize]) {
        let (mut width, mut shown) = (3, false);
        for word in words(value) {
            if matches!(word, "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset") {
                shown = true;
            } else if let Some(told) = self.border_width(word, style) {
                width = told;
                shown |= told == 0;
            } else if let Some(ink) = colour(word, style.on) {
                match ink {
                    Some(ink) if self.base.colours => style.border_colour = Some(ink),
                    None => width = 0,
                    _ => {}
                }
            }
        }
        for side in sides {
            style.border[*side] = if shown { width } else { 0 };
        }
    }

    fn put(&self, name: &str, value: &str, style: &mut Style, parent: &Style) {
        let lower = value.to_ascii_lowercase();
        let value = lower.trim();
        let again = matches!(value, "inherit" | "unset" | "revert" | "initial");
        let side = |name: &str| match name.rsplit('-').next() {
            Some("top" | "start") if !name.ends_with("inline-start") => Some(TOP),
            Some("right" | "end") if !name.ends_with("block-end") => Some(RIGHT),
            Some("bottom" | "end") => Some(BOTTOM),
            Some("left" | "start") => Some(LEFT),
            _ => None,
        };
        match name {
            "display" => {
                style.display = match value.split_ascii_whitespace().next().unwrap_or("") {
                    "none" => Display::None,
                    "inline" => Display::Inline,
                    "block" | "flow-root" => Display::Block,
                    "inline-block" | "inline-table" => Display::InlineBlock,
                    // Beside others it is as wide as what is in it.
                    "inline-flex" | "inline-grid" => Display::InlineBlock,
                    "list-item" => Display::ListItem,
                    "table" => Display::Table,
                    "table-row-group" | "table-header-group" | "table-footer-group" => Display::Rows,
                    "table-row" => Display::Row,
                    "table-cell" => Display::Cell,
                    "table-caption" => Display::Caption,
                    "flex" | "-webkit-flex" | "-webkit-box" => Display::Flex,
                    "grid" => Display::Grid,
                    "contents" => Display::Contents,
                    _ => return,
                };
            }
            "visibility" => style.hidden = matches!(value, "hidden" | "collapse"),
            "opacity" => {
                if number(value).is_some_and(|(value, _)| value < 50) {
                    style.hidden = true;
                }
            }
            "color" if self.base.colours => {
                if again {
                    style.colour = parent.colour;
                } else if let Some(Some(ink)) = colour(value, style.on) {
                    style.colour = ink;
                }
            }
            "background" | "background-color" if self.base.colours => {
                if again || value == "none" {
                    style.ground = None;
                    return;
                }
                if let Some(ground) = words(value).into_iter().find_map(|word| colour(word, style.on)) {
                    style.ground = ground;
                }
            }
            "font-size" => {
                let base = i32::from(self.base.size) * 64;
                let size = match value {
                    "xx-small" => base * 9 / 16,
                    "x-small" => base * 10 / 16,
                    "small" => base * 13 / 16,
                    "medium" | "initial" => base,
                    "large" => base * 18 / 16,
                    "x-large" => base * 24 / 16,
                    "xx-large" => base * 32 / 16,
                    "smaller" => parent.size * 5 / 6,
                    "larger" => parent.size * 6 / 5,
                    "inherit" | "unset" => parent.size,
                    // To the 64th, as sizes of sizes add up.
                    _ => match number(value) {
                        Some((n, "em")) => (n * i64::from(parent.size) / 1000).clamp(0, 1 << 20) as i32,
                        Some((n, "rem")) => (n * i64::from(self.rem) / 1000).clamp(0, 1 << 20) as i32,
                        Some((n, "%")) => (n * i64::from(parent.size) / 100_000).clamp(0, 1 << 20) as i32,
                        _ => match length(value, parent.size, self.rem, self.css.media()) {
                            // Pages mean 16 pixels by the normal size.
                            Some(size) => ((i64::from(size.of(parent.size / 64)) * i64::from(base)) / 16).clamp(0, 1 << 20) as i32,
                            None => return,
                        },
                    },
                };
                style.size = size.clamp(6 * 64, 200 * 64);
            }
            "font-weight" => {
                style.bold = match value {
                    "bold" | "bolder" => true,
                    "inherit" | "unset" => parent.bold,
                    _ => number(value).is_some_and(|(weight, _)| weight >= 600_000),
                };
            }
            "font-style" => style.italic = value.starts_with("italic") || value.starts_with("oblique") || (value == "inherit" && parent.italic),
            "font-family" => style.mono = mono(value) || (again && parent.mono),
            "font" => {
                let all = words(value);
                let Some(at) = all.iter().position(|word| number(word).is_some_and(|(_, rest)| !rest.is_empty())) else { return };
                (style.bold, style.italic) = (all[..at].iter().any(|word| matches!(*word, "bold" | "600" | "700" | "800" | "900")), all[..at].contains(&"italic"));
                let (size, line) = all[at].split_once('/').unwrap_or((all[at], ""));
                self.put("font-size", size, style, parent);
                if !line.is_empty() {
                    self.put("line-height", line, style, parent);
                }
                style.mono = all[at..].iter().any(|word| mono(word));
            }
            "line-height" => {
                style.line = match number(value) {
                    Some((times, "")) => times.clamp(500, 4000) as i32,
                    Some((part, "%")) => (part / 100).clamp(500, 4000) as i32,
                    _ => match self.length(value, style) {
                        Some(height) => (i64::from(height.px) * 64_000 / i64::from(style.size.max(64))).clamp(500, 4000) as i32,
                        None => if value == "inherit" { parent.line } else { 0 },
                    },
                };
            }
            "text-align" => {
                style.align = match value {
                    "center" | "-webkit-center" => Align::Middle,
                    "right" | "end" => Align::End,
                    "inherit" => parent.align,
                    _ => Align::Start,
                };
            }
            "text-decoration" | "text-decoration-line" => {
                style.under = value.contains("underline") || (value == "inherit" && parent.under);
                style.struck = value.contains("line-through");
            }
            "text-transform" => {
                style.case = match value {
                    "uppercase" => Case::Upper,
                    "lowercase" => Case::Lower,
                    "capitalize" => Case::First,
                    _ => Case::As,
                };
            }
            "white-space" => {
                style.blanks = match value {
                    "nowrap" => Blanks::NoWrap,
                    "pre" => Blanks::Pre,
                    "pre-wrap" | "break-spaces" => Blanks::PreWrap,
                    "pre-line" => Blanks::PreLine,
                    "inherit" => parent.blanks,
                    _ => Blanks::Normal,
                };
            }
            "vertical-align" => {
                style.upright = upright(value).unwrap_or(style.upright);
                let size = parent.size / 64;
                style.raised = parent.raised + match value { "super" => size * 35 / 100, "sub" => -size * 15 / 100, _ => 0 };
            }
            "list-style" | "list-style-type" => {
                for word in words(value) {
                    style.marker = match word {
                        "none" => Marker::None,
                        "disc" => Marker::Disc,
                        "circle" => Marker::Circle,
                        "square" => Marker::Square,
                        "decimal" | "decimal-leading-zero" => Marker::Number,
                        "lower-alpha" | "lower-latin" => Marker::Letter { large: false },
                        "upper-alpha" | "upper-latin" => Marker::Letter { large: true },
                        "lower-roman" => Marker::Roman { large: false },
                        "upper-roman" => Marker::Roman { large: true },
                        _ => continue,
                    };
                }
            }
            "margin" => {
                if let Some(sides) = Self::sides(value, |word| if word == "auto" { Some(None) } else { self.length(word, style).map(Some) }) {
                    style.margin = sides;
                }
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" | "margin-block-start" | "margin-block-end" | "margin-inline-start" | "margin-inline-end" => {
                let told = if value == "auto" { Some(None) } else { self.length(value, style).map(Some) };
                if let (Some(side), Some(told)) = (side(name), told) {
                    style.margin[side] = told;
                }
            }
            "margin-inline" | "margin-block" | "padding-inline" | "padding-block" => {
                let all: Vec<&str> = words(value);
                let (Some(first), Some(last)) = (all.first(), all.last()) else { return };
                let (kind, sides) = name.split_once('-').unwrap_or((name, ""));
                let (from, to) = if sides == "inline" { ("left", "right") } else { ("top", "bottom") };
                self.put(&alloc::format!("{kind}-{from}"), first, style, parent);
                self.put(&alloc::format!("{kind}-{to}"), last, style, parent);
            }
            "padding" => {
                if let Some(sides) = Self::sides(value, |word| self.length(word, style)) {
                    style.padding = sides;
                }
            }
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" | "padding-inline-start" | "padding-inline-end" | "padding-block-start"
            | "padding-block-end" => {
                if let (Some(side), Some(told)) = (side(name), self.length(value, style)) {
                    style.padding[side] = told;
                }
            }
            "border" => self.border(value, style, &[TOP, RIGHT, BOTTOM, LEFT]),
            "border-top" | "border-right" | "border-bottom" | "border-left" => {
                if let Some(side) = side(name) {
                    self.border(value, style, &[side]);
                }
            }
            "border-width" => {
                if let Some(widths) = Self::sides(value, |word| self.border_width(word, style)) {
                    style.border = widths;
                }
            }
            "border-style" if matches!(value, "none" | "hidden") => style.border = [0; 4],
            "border-style" if style.border == [0; 4] => style.border = [3; 4],
            "border-color" if self.base.colours => {
                if let Some(ink) = words(value).first().and_then(|word| colour(word, style.on)) {
                    style.border_colour = ink;
                    if ink.is_none() {
                        style.border = [0; 4];
                    }
                }
            }
            "width" | "inline-size" => style.width = self.length(value, style),
            "height" => style.height = self.length(value, style),
            "max-width" => style.most_width = self.length(value, style),
            "min-width" => style.least_width = self.length(value, style),
            "flex-direction" => style.column = value.starts_with("column"),
            "flex-wrap" => style.wrap = value.starts_with("wrap"),
            "flex-flow" => (style.column, style.wrap) = (value.contains("column"), value.contains("wrap") && !value.contains("nowrap")),
            "flex" => {
                style.grow = value == "auto" || number(value).is_some_and(|(grow, _)| grow > 0);
                if let Some(basis) = words(value).get(2).and_then(|word| self.length(word, style)).filter(|basis| *basis != Length::default()) {
                    style.width = Some(basis);
                }
            }
            "flex-grow" => style.grow = number(value).is_some_and(|(grow, _)| grow > 0),
            "flex-basis" => {
                if let Some(basis) = self.length(value, style) {
                    style.width = Some(basis);
                }
            }
            "justify-content" => {
                style.between = value.contains("space-");
                style.align = match value { "center" => Align::Middle, "flex-end" | "end" | "right" => Align::End, _ => style.align };
            }
            "gap" | "grid-gap" | "column-gap" => {
                if let Some(gap) = words(value).last().and_then(|word| self.length(word, style)) {
                    style.gap = gap.px.max(0);
                }
            }
            "grid-template-columns" => style.columns = columns(value, self.css.media(), style.size, self.rem),
            "align-items" => style.upright = match value { "center" => Align::Middle, "end" | "flex-end" => Align::End, _ => Align::Start },
            "border-collapse" => style.spacing = if value == "collapse" { 0 } else { 2 },
            "border-spacing" => {
                if let Some(space) = words(value).first().and_then(|word| self.length(word, style)) {
                    style.spacing = space.px.clamp(0, 100);
                }
            }
            "clear" => style.clear = value != "none",
            "float" => {
                style.float = match value {
                    "left" | "inline-start" => Some(Align::Start),
                    "right" | "inline-end" => Some(Align::End),
                    _ => None,
                };
            }
            _ => {}
        }
    }

    fn style(&self, id: Id, parent: &Style) -> Style {
        let mut style = parent.below();
        self.default(id, &mut style);
        self.attributes(id, &mut style);
        let told = self.document.attribute(id, "style").map(css::declarations).unwrap_or_default();
        let blocks = self.css.blocks(self.document, id);
        let hides = style.display == Display::None && matches!(self.document.name(id), "head" | "script" | "style" | "title" | "template" | "link" | "meta");
        if hides || (blocks.is_empty() && told.is_empty()) {
            return style;
        }
        // Weaker ones first; what is marked important comes after all.
        let all = || {
            let rules = |important| blocks.iter().flat_map(|block| block.iter()).filter(move |d| d.important == important);
            let own = |important| told.iter().filter(move |d| d.important == important);
            rules(false).chain(own(false)).chain(rules(true)).chain(own(true))
        };
        let mut variables: Option<BTreeMap<String, String>> = None;
        for Declaration { name, value, .. } in all().filter(|d| d.name.starts_with("--")) {
            let own = variables.get_or_insert_with(|| style.variables.as_deref().cloned().unwrap_or_default());
            if own.len() < MOST_VARIABLES || own.contains_key(name) {
                own.insert(name.clone(), value.clone());
            }
        }
        if let Some(own) = variables {
            style.variables = Some(Rc::new(own));
        }
        // Sizes in `em` are of the letters' size, and colours over the ground.
        let order = |name: &str| match name {
            "font" => 0,
            "font-size" => 1,
            "background" | "background-color" => 2,
            _ => 3,
        };
        for step in 0..4 {
            for Declaration { name, value, .. } in all().filter(|d| order(&d.name) == step) {
                let value = if value.contains("var(") { put_in(value, style.variables.as_deref(), 6, &mut { MOST_PUT_IN }) } else { Some(value.clone()) };
                if let Some(value) = value {
                    self.put(name, &value, &mut style, parent);
                }
            }
            if step == 2 {
                style.on = style.ground.unwrap_or(style.on);
            }
        }
        // Words for screen readers alone, as pages hide them.
        let dot = |size: Option<Length>| size.is_some_and(|size| size.part == 0 && size.px <= 1);
        if dot(style.width) && dot(style.height) && self.document.name(id) != "img" {
            style.display = Display::None;
        }
        // What floats is a block.
        if style.float.is_some() && style.display == Display::Inline {
            style.display = Display::Block;
        }
        style
    }
}

fn upright(value: &str) -> Option<Align> {
    match value {
        "top" | "baseline" => Some(Align::Start),
        "middle" => Some(Align::Middle),
        "bottom" => Some(Align::End),
        _ => None,
    }
}

fn mono(family: &str) -> bool {
    family.contains("mono") || family.contains("courier") || family.contains("consolas") || family.contains("menlo")
}

/// How many columns `grid-template-columns` gives, about.
fn columns(value: &str, media: Media, em: i32, rem: i32) -> u16 {
    let mut count = 0u16;
    for word in words(value) {
        count = count.saturating_add(match word.strip_prefix("repeat(").and_then(|inner| inner.strip_suffix(')')).and_then(|inner| inner.split_once(',')) {
            Some((times, tracks)) => {
                let tracks = tracks.trim();
                let one = words(tracks).len() as u16;
                match times.trim().parse::<u16>() {
                    Ok(times) => times.saturating_mul(one),
                    // As many as the window has room for.
                    Err(_) => {
                        let least = tracks.strip_prefix("minmax(").and_then(|inner| inner.split(',').next()).unwrap_or(tracks);
                        let least = length(least, em, rem, media).map_or(200, |least| least.of(media.width)).max(40);
                        (media.width / least).clamp(1, 12) as u16
                    }
                }
            }
            None if word.starts_with('[') => 0,
            None => 1,
        });
    }
    count.min(24)
}

/// How each part looks, text as what it is in.
pub fn styles(document: &Document, css: &Css, base: &Base) -> Vec<Style> {
    let first = Style::first(base);
    let mut maker = Maker { document, css, base, rem: first.size };
    let mut styles: Vec<Style> = alloc::vec![Style { display: Display::None, ..first.clone() }; document.len()];
    for id in document.below(Document::ROOT) {
        let parent = document.parent(id).map_or(&first, |parent| &styles[parent as usize]);
        let style = match document.what(id) {
            What::Text(_) => parent.below(),
            // Nothing of it is seen, so nothing is asked.
            What::Element(_) if parent.display == Display::None => Style { display: Display::None, ..parent.below() },
            What::Element(element) if element.name.starts_with('#') || (document.live && element.name == "noscript") => Style { display: Display::None, ..parent.below() },
            What::Element(_) => maker.style(id, parent),
        };
        if id == Document::ROOT {
            maker.rem = style.size;
        }
        styles[id as usize] = style;
    }
    styles
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Media = Media { width: 800, height: 600, dark: false };

    fn look(css: &str, html: &str, id: &str) -> Style {
        let document = Document::parse(html);
        let mut sheet = Css::new(WINDOW);
        sheet.add(css);
        let at = document.elements().find(|(_, element)| element.attribute("id") == Some(id)).unwrap().0;
        styles(&document, &sheet, &Base::LIGHT).swap_remove(at as usize)
    }

    #[test]
    fn colours_however_they_are_written() {
        let on = 0xff00_0000;
        for (text, wanted) in [
            ("#fff", 0xffff_ffff), ("#12aBcf", 0xff12_abcf), ("Red", 0xffff_0000), ("rebeccapurple", 0xff66_3399), ("rgb(1, 2,3)", 0xff01_0203),
            ("rgba(255 255 255 / 50%)", 0xff7f_7f7f), ("#ffffff80", 0xff80_8080), ("rgb(100%,0%,0%)", 0xffff_0000), ("hsl(120, 100%, 50%)", 0xff00_ff00),
            ("hsl(0deg 0% 100%)", 0xffff_ffff), ("yellowgreen", 0xff9a_cd32),
        ] {
            assert_eq!(colour(text, on), Some(Some(wanted)), "{text}");
        }
        assert_eq!([colour("transparent", on), colour("#0000", on), colour("rgba(1,2,3,0)", on)], [Some(None); 3]);
        assert_eq!(["", "#12", "reddish", "rgb(1,2)", "url(x)", "#ggg", "rgb(", "#+ff"].map(|text| colour(text, on)), [None; 8]);
    }

    #[test]
    fn lengths_and_sums_of_them() {
        let one = |text| length(text, 20 * 64, 16 * 64, WINDOW).map(|length| length.of(400));
        for (text, wanted) in [
            ("12px", 12), ("1.5em", 30), ("2rem", 32), ("50%", 200), ("0", 0), ("0.3px", 1), ("-5px", -5), ("12pt", 16), ("10vw", 80), (".5em", 10),
            ("calc(100% - 2em)", 360), ("calc( (100% - 40px) / 2 )", 180), ("calc(2 * 1em + 5px)", 45), ("min(100%, 300px)", 300), ("clamp(1rem, 2vw, 3rem)", 16),
            ("calc(1px - -2px)", 3), ("999999999999px", MOST),
        ] {
            assert_eq!(one(text), Some(wanted), "{text}");
        }
        assert_eq!(["12", "px", "auto", "calc(", "calc()", "calc(1 / 0)", "1furlong", "", "calc(1px +)", "min()"].map(one), [None; 10]);
        assert_eq!(one(&std::format!("calc({}1px{})", "(".repeat(500), ")".repeat(500))), None);
    }

    #[test]
    fn factors_are_counted_however_many() {
        let one = |text| length(text, 20 * 64, 16 * 64, WINDOW).map(|length| length.of(400));
        for (text, wanted) in [
            ("calc(2*3*4px)", 24), ("calc(2 * 6px / 3)", 4), ("calc(96px / 2 / 3 / 4)", 4), ("calc(2px * 3 * (1px + 1px))", -1), ("calc(3 * (1px + 1px))", 6),
            ("calc((1px + 1px) / 2)", 1), ("calc(calc(1px + 1px) + min(3px, 4px))", 5), ("calc(1px * calc(2px))", -1), ("calc(10px / 4 * 2)", 4),
        ] {
            assert_eq!(one(text), (wanted >= 0).then_some(wanted), "{text}");
        }
    }

    /// What a program has for its stack (ADR-0438).
    fn on_a_small_stack(test: impl FnOnce() + Send + 'static) {
        std::thread::Builder::new().stack_size(64 << 10).spawn(test).unwrap().join().unwrap();
    }

    /// `n` of `open`, then `1px`, then `n` of `close`.
    fn nested(open: &str, close: &str, n: usize) -> String {
        std::format!("calc({}1px{})", open.repeat(n), close.repeat(n))
    }

    #[test]
    fn no_sum_takes_the_whole_stack() {
        on_a_small_stack(|| {
            for n in [500, 100_000] {
                for (open, close) in [("1*", ""), ("", "*1"), ("", "/1"), ("(", ")"), ("calc(", ")"), ("min(", ")"), ("1*(", ")"), ("(", ")/1"), ("1*calc(1px + ", ")"), ("1*", "/1")] {
                    let text = nested(open, close, n);
                    let found = length(&text, 1024, 1024, WINDOW);
                    // Factors alone need no stack: they count up to a value's length. That
                    // the length comes before several of them is not understood yet.
                    let counts = text.len() <= MOST_VALUE && !text[5..].contains('(') && close != "*1";
                    assert_eq!(found, counts.then(|| Length::px(1)), "{n} of {open:?} and {close:?}");
                }
            }
            // As deep as it may be, and one more.
            for open in ["(", "calc(", "min(", "1px - calc("] {
                assert!(length(&nested(open, ")", DEEPEST as usize - 1), 1024, 1024, WINDOW).is_some(), "{open}");
                assert_eq!(length(&nested(open, ")", DEEPEST as usize), 1024, 1024, WINDOW), None, "{open}");
            }
        });
    }

    #[test]
    fn a_page_with_endless_factors_is_still_shown() {
        for value in [nested("1*", "", 1000), nested("calc(", ")", 1000)] {
            for html in [std::format!("<p id=a style='width:{value};color:red'>"), std::format!("<style>p{{width:{value};color:red}}</style><p id=a>")] {
                let css = std::format!("p{{width:{value};margin:{value};color:red}} @media (min-width:{value}){{p{{color:red}}}}");
                on_a_small_stack(move || assert_eq!(look(&css, &html, "a").colour, 0xffff_0000));
            }
        }
    }

    #[test]
    fn variables_of_nothing_do_not_take_forever() {
        let mut css = String::from("p{--v0:;");
        for n in 1..=5 {
            css += &std::format!("--v{n}:{};", std::format!("var(--v{})", n - 1).repeat(200));
        }
        css += "color:var(--v5) red;background:var(--v1) blue}";
        let a = look(&css, "<p id=a>", "a");
        assert_eq!((a.colour, a.ground), (Base::LIGHT.text, Some(0xff00_00ff)));
    }

    #[test]
    fn what_browsers_do_by_themselves() {
        let html = "<h1 id=a>x</h1><p id=b><b id=c>y<code id=d>z</code></b><a id=e href=x>l</a><a id=f>m</a><ul><li id=g>1<ul id=h><li>2</ul></ul><script id=i>x</script>";
        let a = look("", html, "a");
        assert_eq!((a.font(), a.display, a.margin[TOP]), (Font { size: 32, bold: true, italic: false, mono: false }, Display::Block, Some(Length::px(21))));
        assert_eq!((look("", html, "b").margin[BOTTOM], look("", html, "c").font().bold), (Some(Length::px(16)), true));
        assert_eq!(look("", html, "d").font(), Font { size: 14, bold: true, italic: false, mono: true });
        assert_eq!((look("", html, "e").under, look("", html, "f").under, look("", html, "e").colour), (true, false, Base::LIGHT.link));
        assert_eq!((look("", html, "g").display, look("", html, "h").marker, look("", html, "h").margin[TOP]), (Display::ListItem, Marker::Circle, Some(Length::px(0))));
        assert_eq!(look("script{display:block}", html, "i").display, Display::None);
    }

    #[test]
    fn a_page_says_how_it_wants_to_look() {
        let html = "<body><div id=a class=x style='color:blue'><span id=b>t</span></div>";
        let css = "#a{color:red;font-size:20px;padding:1em 5%} .x{font-weight:bold;background:#eee url(x) no-repeat;margin:0 auto} div{color:green!important}";
        let a = look(css, html, "a");
        assert_eq!((a.colour, a.ground, a.margin), (0xff00_8000, Some(0xffee_eeee), [Some(Length::px(0)), None, Some(Length::px(0)), None]));
        assert_eq!((a.padding[TOP], a.padding[LEFT].of(400), a.font().size), (Length::px(20), 20, 20));
        let b = look(css, html, "b");
        assert_eq!((b.colour, b.ground, b.on, b.font().bold, b.display), (0xff00_8000, None, 0xffee_eeee, true, Display::Inline));
        assert_eq!(look("#b{font-size:150%} div{font-size:50%}", html, "b").font().size, 12);
        assert_eq!(look("html{font-size:10px} #b{font-size:2rem}", html, "b").font().size, 20);
        let b = look("#b{border:1px solid #ccc;border-left:none;width:calc(50% - 2px);display:flex;flex-direction:column;line-height:1.5}", html, "b");
        assert_eq!((b.border, b.border_colour, b.width.unwrap().of(100), b.column, b.line()), ([1, 1, 1, 0], Some(0xffcc_cccc), 48, true, Some(24)));
        assert_eq!(look("#b{grid-template-columns:repeat(3, 1fr) 200px [end]}", html, "b").columns, 4);
        assert_eq!(look("#b{grid-template-columns:repeat(auto-fill, minmax(200px, 1fr))}", html, "b").columns, 4);
    }

    #[test]
    fn variables_are_put_in_and_never_forever() {
        let html = "<div id=a><p id=b>";
        assert_eq!(look(":root{--c:#123456;--d:var(--c)} p{color:var(--d)}", html, "b").colour, 0xff12_3456);
        assert_eq!(look("div{--c:red} p{color:var(--c)} p{color:var(--no)}", html, "b").colour, 0xffff_0000);
        assert_eq!(look("p{color:var(--no, var(--also, blue))}", html, "b").colour, 0xff00_00ff);
        assert_eq!(look("p{--a:var(--b);--b:var(--a);color:var(--a)}", html, "b").colour, Base::LIGHT.text);
        let much: String = (0..20).map(|n| std::format!("--v{}:var(--v{n}) var(--v{n});", n + 1)).collect();
        assert_eq!(look(&std::format!("p{{--v0:x;{much}color:var(--v20)}}"), html, "b").colour, Base::LIGHT.text);
    }

    #[test]
    fn old_attributes_count_less_than_sheets() {
        let html = "<table id=t border=1 cellpadding=5 align=center><tr align=right><td id=a width=50% bgcolor=ff0000>x</table><font id=f color=#00f size=+2>";
        let a = look("", html, "a");
        assert_eq!((a.width.unwrap().of(300), a.ground, a.padding[LEFT], a.border, a.align), (150, Some(0xffff_0000), Length::px(5), [1; 4], Align::End));
        assert_eq!((look("", html, "t").margin[LEFT], look("", html, "f").colour, look("", html, "f").font().size), (None, 0xff00_00ff, 24));
        assert_eq!(look("td{background:transparent;text-align:left}", html, "a").ground, None);
    }

    #[test]
    fn a_person_can_keep_their_own_colours() {
        let document = Document::parse("<body bgcolor=red text=blue><p style='color:red;background:blue;border:1px solid red'><font color=red>x");
        let base = Base { colours: false, ..Base::DARK };
        for style in styles(&document, &Css::new(WINDOW), &base) {
            assert_eq!((style.colour, style.ground, style.border_colour), (Base::DARK.text, None, None));
        }
    }
}
