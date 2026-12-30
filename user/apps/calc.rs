//! WolfOS desktop application "calc" (ADR-0444, ADR-0527), in Rust: a
//! calculator.
//!
//!     calc                    a window with keys to click or type
//!     calc 2*(3+4)            prints the answer
//!     calc sqrt 2             the same, of a formula
//!     calc 0xff & 0x3c        the same, of whole numbers
//!     calc 5 km in mi         one unit in another
//!     calc -                  answers every line typed, until Ctrl-D, and ends
//!                             as for the last
//!     calc scientific         the window for formulas; so do programmer and
//!                             units, and
//!     calc graph sin x; x/2   graphs of up to three formulas
//!
//! The strip at the top, or Ctrl with 1 to 5, changes what the window does.
//! Enter puts the answer in place of the sum, Backspace takes the last key
//! back, Escape clears and the close button quits. Tab, Shift+Tab and the
//! arrows go to the window's keys, which Enter or Space then press; typing
//! goes back to the sum. A graph is dragged, and the wheel makes it larger.
//! The window tells the screen reader what is in it (ADR-0460). It exits 0,
//! or 1 if the sum it was given has no answer.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

#[path = "../../model/src/calculator.rs"]
mod calculator;
#[path = "../../model/src/formula.rs"]
mod formula;
#[path = "../../model/src/integers.rs"]
mod integers;
#[path = "../../model/src/real.rs"]
mod real;
#[path = "../../model/src/units.rs"]
mod units;

use formula::{Given, Plane};
use integers::Word;
use wolfos::access::{Access, Did, Focus, Role, DISABLED, LIVE, SELECTED};
use wolfos::look::{Colours, Look, Theme};
use wolfos::{Gfx, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_POINTER, EV_RESIZE, EV_SCALE, EV_WHEEL};

type Place = (i32, i32, i32, i32);

/// The standard keys, four to a row. C clears, < takes one key back.
const KEYS: &[u8; 20] = b"C()/789*456-123+0.%=";
const LONGEST: usize = 96;
/// One character of the font.
const CELL: (i32, i32) = (6, 10);
/// The strip with the kinds of calculator, and the end of the display below.
const STRIP: i32 = 16;
const TOP: i32 = STRIP + 76;
const GAP: i32 = 6;
/// Graphs in one picture.
const CURVES: usize = 3;

static mut LIST: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Standard,
    Scientific,
    Programmer,
    Units,
    Graph,
}

/// Each with its short name, its whole one, and how large its window is.
const MODES: [(Mode, &str, &str, (i32, i32)); 5] = [
    (Mode::Standard, "Plain", "standard", (232, 346)),
    (Mode::Scientific, "Sci", "scientific", (300, 380)),
    (Mode::Programmer, "Prog", "programmer", (424, 380)),
    (Mode::Units, "Units", "units", (330, 380)),
    (Mode::Graph, "Graph", "graph", (420, 400)),
];

/// What a part of the window does when it is pressed.
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Type(&'static str),
    Clear,
    Back,
    Equals,
    Degrees,
    Base(u32),
    Bits,
    Group(usize),
    Unit(usize),
    /// Left, right, up or down by so many eighths of the picture.
    Move(i32, i32),
    Zoom(bool),
    Home,
    Mode(usize),
}

/// A key: what is on it, what it is called, and what it does.
struct Key(&'static str, &'static str, Press);

const fn sign(text: &'static str, name: &'static str) -> Key {
    Key(text, name, Press::Type(text))
}

/// Six to a row.
const SCIENTIFIC: [Key; 42] = [
    Key("rad", "degrees", Press::Degrees), sign("(", "opening bracket"), sign(")", "closing bracket"), Key("C", "clear", Press::Clear),
    Key("<", "backspace", Press::Back), sign("/", "divided by"),
    Key("sin", "sine", Press::Type("sin ")), Key("asin", "arc sine", Press::Type("asin ")), sign("7", "7"), sign("8", "8"), sign("9", "9"), sign("*", "times"),
    Key("cos", "cosine", Press::Type("cos ")), Key("acos", "arc cosine", Press::Type("acos ")), sign("4", "4"), sign("5", "5"), sign("6", "6"), sign("-", "minus"),
    Key("tan", "tangent", Press::Type("tan ")), Key("atan", "arc tangent", Press::Type("atan ")), sign("1", "1"), sign("2", "2"), sign("3", "3"), sign("+", "plus"),
    Key("ln", "natural logarithm", Press::Type("ln ")), Key("exp", "e to the power", Press::Type("exp ")), sign("0", "0"), sign(".", "point"), sign("^", "to the power"),
    Key("=", "equals", Press::Equals),
    Key("log", "logarithm of ten", Press::Type("log ")), Key("log2", "logarithm of two", Press::Type("log2 ")), Key("sqrt", "square root", Press::Type("sqrt ")),
    Key("cbrt", "cube root", Press::Type("cbrt ")), sign("pi", "pi"), sign("e", "e"),
    Key("sinh", "hyperbolic sine", Press::Type("sinh ")), Key("cosh", "hyperbolic cosine", Press::Type("cosh ")), Key("tanh", "hyperbolic tangent", Press::Type("tanh ")),
    sign("!", "factorial"), sign("%", "percent"), Key("ans", "answer before", Press::Type("ans")),
];

const PROGRAMMER: [Key; 36] = [
    sign("A", "A"), sign("B", "B"), sign("C", "C"), sign("D", "D"), sign("E", "E"), sign("F", "F"),
    sign("7", "7"), sign("8", "8"), sign("9", "9"), sign("&", "and"), sign("|", "or"), sign("^", "exclusive or"),
    sign("4", "4"), sign("5", "5"), sign("6", "6"), sign("~", "not"), sign("<<", "shift left"), sign(">>", "shift right"),
    sign("1", "1"), sign("2", "2"), sign("3", "3"), sign("*", "times"), sign("/", "divided by"), sign("%", "remainder"),
    sign("0", "0"), sign("(", "opening bracket"), sign(")", "closing bracket"), sign("+", "plus"), sign("-", "minus"), Key("=", "equals", Press::Equals),
    Key("CLR", "clear", Press::Clear), Key("DEL", "backspace", Press::Back), sign("0x", "hexadecimal number"), sign("0b", "binary number"), sign(">>>", "shift right with zeros"),
    Key("64", "bits of a word", Press::Bits),
];

const NUMBERS: [Key; 14] = [
    sign("7", "7"), sign("8", "8"), sign("9", "9"), sign("4", "4"), sign("5", "5"), sign("6", "6"), sign("-", "minus"),
    sign("1", "1"), sign("2", "2"), sign("3", "3"), sign("0", "0"), sign(".", "point"), Key("<", "backspace", Press::Back), Key("C", "clear", Press::Clear),
];

const GRAPH: [Key; 9] = [
    Key("+", "larger", Press::Zoom(true)), Key("-", "smaller", Press::Zoom(false)), Key("<", "left", Press::Move(-1, 0)), Key(">", "right", Press::Move(1, 0)),
    Key("^", "up", Press::Move(0, -1)), Key("v", "down", Press::Move(0, 1)), Key("0", "back to the middle", Press::Home), Key("rad", "degrees", Press::Degrees),
    Key("C", "clear", Press::Clear),
];

const BASES: [(u32, &str, &str); 4] = [(16, "HEX", "hexadecimal"), (10, "DEC", "decimal"), (8, "OCT", "octal"), (2, "BIN", "binary")];
const HOME: Plane = Plane { middle: (0.0, 0.0), pixel: 0.05 };

/// A key's name, to be said.
fn name(key: &u8) -> &str {
    match key {
        b'C' => "clear",
        b'(' => "opening bracket",
        b')' => "closing bracket",
        b'/' => "divided by",
        b'*' => "times",
        b'+' => "plus",
        b'-' => "minus",
        b'.' => "point",
        b'%' => "percent",
        b'=' => "equals",
        _ => core::str::from_utf8(core::slice::from_ref(key)).unwrap_or("?"),
    }
}

/// A line being typed.
#[derive(Clone, Copy)]
struct Sum {
    text: [u8; LONGEST],
    len: usize,
    /// The sum is an answer: a digit starts a new one.
    answered: bool,
}

impl Sum {
    const fn new() -> Self { Self { text: [0; LONGEST], len: 0, answered: false } }

    fn text(&self) -> &str { core::str::from_utf8(&self.text[..self.len]).unwrap_or("") }

    fn put(&mut self, text: &str) {
        if self.len + text.len() <= LONGEST {
            self.text[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
            self.len += text.len();
        }
    }

    fn set(&mut self, text: &str) {
        self.len = 0;
        self.put(text);
    }

    /// A name with the space behind it goes as one.
    fn back(&mut self) {
        let text = &self.text[..self.len];
        let letters = |text: &[u8]| text.iter().rev().take_while(|byte| byte.is_ascii_alphabetic()).count();
        self.len -= match text {
            [name @ .., b' '] if letters(name) > 1 => letters(name) + 1,
            [] => 0,
            _ => 1,
        };
    }
}

struct Calculator {
    mode: Mode,
    /// What is typed in each of them.
    sums: [Sum; MODES.len()],
    given: Given,
    word: Word,
    group: usize,
    unit: usize,
    plane: Plane,
    /// Where the pointer is on the graph, and whether it drags it.
    trace: Option<(i32, i32)>,
    drags: bool,
}

/// A text on the stack, as long as a line of the window.
struct Line([u8; 128], usize);

impl Line {
    const fn new() -> Self { Self([0; 128], 0) }
    fn text(&self) -> &str { core::str::from_utf8(&self.0[..self.1]).unwrap_or("") }
    fn put(mut self, text: &str) -> Self {
        let len = text.len().min(self.0.len() - self.1);
        self.0[self.1..self.1 + len].copy_from_slice(&text.as_bytes()[..len]);
        self.1 += len;
        self
    }
}

impl Calculator {
    fn index(&self) -> usize { MODES.iter().position(|(mode, ..)| *mode == self.mode).unwrap_or(0) }
    fn sum(&mut self) -> &mut Sum { &mut self.sums[self.index()] }

    /// The answer so far; an unfinished sum has none yet, and says nothing.
    fn answer(&self) -> Line {
        let sum = &self.sums[self.index()];
        let bytes = &sum.text[..sum.len];
        let line = Line::new();
        match self.mode {
            Mode::Standard => match calculator::value(bytes) {
                Ok(value) => line.put(calculator::write(value, &mut [0; calculator::TEXT])),
                Err(calculator::Error::Syntax(at)) if at >= sum.len => line,
                Err(error) => line.put(error.text()),
            },
            Mode::Programmer => match integers::value(bytes, self.word) {
                Ok(value) => line.put(integers::write(value, self.word, self.word.base, &mut [0; integers::TEXT])),
                Err(integers::Error::Syntax(at)) if at >= sum.len => line,
                Err(error) => line.put(error.text()),
            },
            _ => match formula::value(bytes, self.given) {
                Ok(value) => line.put(real::write(value, &mut [0; real::TEXT])),
                Err(formula::Error::Syntax(at)) if at >= sum.len => line,
                Err(error) => line.put(error.text()),
            },
        }
    }

    /// Put the answer in place of the sum, if there is one.
    fn equals(&mut self) {
        let sum = self.sums[self.index()];
        let bytes = &sum.text[..sum.len];
        let there = match self.mode {
            Mode::Standard => calculator::value(bytes).is_ok(),
            Mode::Programmer => integers::value(bytes, self.word).is_ok(),
            Mode::Scientific | Mode::Units => match formula::value(bytes, self.given) {
                Ok(value) => {
                    self.given.answer = value;
                    true
                }
                Err(_) => false,
            },
            Mode::Graph => false,
        };
        if there {
            let answer = self.answer();
            self.sum().set(answer.text());
            self.sum().answered = true;
        }
    }

    /// A character as it is typed.
    fn key(&mut self, key: u8) {
        let free = self.mode != Mode::Standard;
        match key {
            b'=' => return self.equals(),
            b'C' | b'c' if !free => self.sum().len = 0,
            b'<' if !free => self.sum().back(),
            b'0'..=b'9' | b'.' | b',' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')' => self.write(key),
            b' '..=b'~' if free => self.write(key),
            _ => return,
        }
        self.sum().answered = false;
    }

    fn write(&mut self, key: u8) {
        let sum = self.sum();
        // After an answer an operator goes on with it; all else is new.
        if sum.answered && !matches!(key, b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'!' | b'&' | b'|' | b'<' | b'>' | b' ' | b')') {
            sum.len = 0;
        }
        let key = [if key == b',' { b'.' } else { key }];
        sum.put(core::str::from_utf8(&key).unwrap_or(""));
    }

    fn press(&mut self, press: Press, size: (i32, i32)) {
        match press {
            Press::Type(text) => text.bytes().for_each(|key| self.key(key)),
            Press::Clear => *self.sum() = Sum::new(),
            Press::Back => {
                self.sum().back();
                self.sum().answered = false;
            }
            Press::Equals => self.equals(),
            Press::Degrees => self.given.degrees = !self.given.degrees,
            Press::Base(base) => self.rewrite(Word { base, ..self.word }),
            Press::Bits => self.rewrite(Word { bits: if self.word.bits == 64 { 8 } else { self.word.bits * 2 }, ..self.word }),
            Press::Group(group) => (self.group, self.unit) = (group, 0),
            Press::Unit(unit) => self.unit = unit,
            Press::Move(x, y) => {
                let (_, _, w, h) = graph(size);
                self.plane = self.plane.moved((x * w / 8, y * h / 8));
            }
            Press::Zoom(larger) => {
                let (_, _, w, h) = graph(size);
                self.plane = self.plane.zoomed(if larger { 0.5 } else { 2.0 }, (w / 2, h / 2), (w, h));
            }
            Press::Home => self.plane = HOME,
            Press::Mode(n) => self.mode = MODES[n].0,
        }
    }

    /// Another base or word: what is there stays the same number, if it is
    /// one and fits.
    fn rewrite(&mut self, word: Word) {
        let sum = self.sums[self.index()];
        if let Ok(value) = integers::value(&sum.text[..sum.len], self.word) {
            let mut text = [0; integers::TEXT];
            let text = integers::write(value, word, word.base, &mut text);
            // Narrower, it is what is left of it.
            self.sum().set(text);
            self.sum().answered = true;
        }
        self.word = word;
    }
}

/// The window's own words, for a desktop in Turkish (ADR-0533).
const TURKISH: &[(&str, &str)] = &[
    ("Calculator", "Hesap makinesi"), ("Plain", "Düz"), ("Sci", "Bilim"), ("Prog", "Prog"), ("Units", "Birim"), ("Graph", "Grafik"),
    ("standard", "standart"), ("scientific", "bilimsel"), ("programmer", "programcı"), ("units", "birimler"), ("graph", "grafik"), ("sum", "işlem"),
    ("answer", "sonuç"), ("formula", "formül"), ("values", "değerler"), ("clear", "temizle"), ("opening bracket", "parantez aç"),
    ("closing bracket", "parantez kapat"), ("divided by", "bölü"), ("times", "çarpı"), ("plus", "artı"), ("minus", "eksi"), ("point", "virgül"),
    ("percent", "yüzde"), ("equals", "eşittir"), ("degrees", "derece"), ("backspace", "geri sil"), ("sine", "sinüs"), ("cosine", "kosinüs"),
    ("tangent", "tanjant"), ("arc sine", "ark sinüs"), ("arc cosine", "ark kosinüs"), ("arc tangent", "ark tanjant"),
    ("natural logarithm", "doğal logaritma"), ("e to the power", "e üzeri"), ("to the power", "üzeri"), ("logarithm of ten", "onluk logaritma"),
    ("logarithm of two", "ikilik logaritma"), ("square root", "karekök"), ("cube root", "küpkök"), ("hyperbolic sine", "hiperbolik sinüs"),
    ("hyperbolic cosine", "hiperbolik kosinüs"), ("hyperbolic tangent", "hiperbolik tanjant"), ("factorial", "faktöriyel"),
    ("answer before", "önceki sonuç"), ("and", "ve"), ("or", "veya"), ("exclusive or", "özel veya"), ("not", "değil"), ("shift left", "sola kaydır"),
    ("shift right", "sağa kaydır"), ("shift right with zeros", "sıfırla sağa kaydır"), ("remainder", "kalan"),
    ("hexadecimal number", "onaltılık sayı"), ("binary number", "ikilik sayı"), ("bits of a word", "sözcüğün biti"), ("hexadecimal", "onaltılık"),
    ("decimal", "onluk"), ("octal", "sekizlik"), ("binary", "ikilik"), ("larger", "büyüt"), ("smaller", "küçült"), ("left", "sol"), ("right", "sağ"),
    ("up", "yukarı"), ("down", "aşağı"), ("back to the middle", "ortaya dön"), ("not a sum", "işlem değil"), ("not a formula", "formül değil"),
    ("not defined", "tanımsız"), ("divided by zero", "sıfıra bölme"), ("too large", "çok büyük"), ("too large for the word", "sözcüğe sığmaz"),
    ("too many parentheses", "çok fazla parantez"),
    ("y = a formula with x; more than one with ; between", "y = x'li bir formül; birden çoksa araya ;"), ("Length", "Boy"), ("Mass", "Kütle"),
    ("Heat", "Isı"), ("Area", "Alan"), ("Volume", "Hacim"), ("Speed", "Hız"), ("Time", "Zaman"), ("Data", "Veri"), ("Pressure", "Basınç"),
    ("Energy", "Enerji"), ("Power", "Güç"), ("Angle", "Açı"), ("metres", "metre"), ("millimetres", "milimetre"), ("centimetres", "santimetre"),
    ("kilometres", "kilometre"), ("micrometres", "mikrometre"), ("inches", "inç"), ("feet", "fit"), ("yards", "yarda"), ("miles", "mil"),
    ("nautical miles", "deniz mili"), ("kilograms", "kilogram"), ("grams", "gram"), ("milligrams", "miligram"), ("tonnes", "ton"), ("ounces", "ons"),
    ("pounds", "libre"), ("stones", "stone"), ("degrees Celsius", "santigrat derece"), ("degrees Fahrenheit", "fahrenhayt derece"),
    ("kelvins", "kelvin"), ("square metres", "metrekare"), ("square centimetres", "santimetrekare"), ("square kilometres", "kilometrekare"),
    ("hectares", "hektar"), ("decares (donum)", "dekar (dönüm)"), ("square feet", "fitkare"), ("acres", "akre"), ("litres", "litre"),
    ("millilitres", "mililitre"), ("cubic metres", "metreküp"), ("US teaspoons", "ABD çay kaşığı"), ("US cups", "ABD bardağı"),
    ("US fluid ounces", "ABD sıvı onsu"), ("US gallons", "ABD galonu"), ("imperial gallons", "İngiliz galonu"), ("metres a second", "metre/saniye"),
    ("kilometres an hour", "kilometre/saat"), ("miles an hour", "mil/saat"), ("knots", "deniz mili/saat"), ("seconds", "saniye"),
    ("milliseconds", "milisaniye"), ("minutes", "dakika"), ("hours", "saat"), ("days", "gün"), ("weeks", "hafta"),
    ("years of 365.25 days", "yıl (365,25 gün)"), ("bytes", "bayt"), ("bits", "bit"), ("kilobytes", "kilobayt"), ("megabytes", "megabayt"),
    ("gigabytes", "gigabayt"), ("terabytes", "terabayt"), ("kibibytes", "kibibayt"), ("mebibytes", "mebibayt"), ("gibibytes", "gibibayt"),
    ("tebibytes", "tebibayt"), ("pascals", "paskal"), ("hectopascals", "hektopaskal"), ("kilopascals", "kilopaskal"), ("bars", "bar"),
    ("atmospheres", "atmosfer"), ("pounds a square inch", "libre/inçkare"), ("millimetres of mercury", "milimetre cıva"), ("joules", "jul"),
    ("kilojoules", "kilojul"), ("calories", "kalori"), ("kilocalories", "kilokalori"), ("watt hours", "vat saat"), ("kilowatt hours", "kilovat saat"),
    ("electronvolts", "elektronvolt"), ("watts", "vat"), ("kilowatts", "kilovat"), ("megawatts", "megavat"),
    ("mechanical horsepower", "mekanik beygir gücü"), ("metric horsepower", "metrik beygir gücü"), ("radians", "radyan"), ("gradians", "grad"),
    ("turns", "tur"), ("minutes of arc", "yay dakikası"), ("seconds of arc", "yay saniyesi"),
];

/// Key `n`'s place among `count` in rows of `columns`, below `top`.
fn place(n: usize, (columns, count): (usize, usize), top: i32, (w, h): (i32, i32)) -> Place {
    let rows = count.div_ceil(columns) as i32;
    let (kw, kh) = ((w - GAP) / columns as i32, (h - top - GAP) / rows);
    let (column, row) = ((n % columns) as i32, (n / columns) as i32);
    (GAP + column * kw, top + GAP + row * kh, (kw - GAP).max(1), (kh - GAP).max(1))
}

/// Where the graph is.
fn graph((w, h): (i32, i32)) -> Place {
    (0, STRIP + 40, w, (h - STRIP - 40 - 36).max(1))
}

/// The window while it is drawn.
struct Page<'a> {
    window: &'a Window,
    list: &'a mut Gfx,
    access: &'a mut Access,
    size: (i32, i32),
    look: Look,
    on: usize,
    /// What each part does, in the parts' order.
    does: &'a mut [Option<Press>; 64],
    count: usize,
    drawn: usize,
    fine: bool,
}

impl Page<'_> {
    /// Send what is drawn so far if there is little room for more: a list
    /// has at most 256 commands, and between two calls there are up to four.
    fn room(&mut self) {
        self.drawn += 1;
        if self.list.left() < 128 || self.drawn == 60 {
            self.fine &= self.window.draw(self.list).is_ok();
            self.list.reset();
            self.drawn = 0;
        }
    }

    fn part(&mut self, role: Role, name: &str, value: &str, place: Place, state: u8, does: Option<Press>) -> usize {
        let (n, name) = (self.count, self.look.own(name, TURKISH));
        if self.access.add(role, name, value, place).is_some() && n < self.does.len() {
            self.access.state(n, state);
            self.does[n] = does;
            self.count += 1;
        }
        n
    }

    fn text(&mut self, x: i32, y: i32, colour: u32, scale: i32, text: &str) {
        self.room();
        self.list.text(x as i16, y as i16, colour, scale as u8, text);
    }

    /// `text` from the right end, as much of its end as fits.
    fn right(&mut self, text: &str, y: i32, scale: i32, colour: u32) {
        let fits = ((self.size.0 - 2 * GAP) / (CELL.0 * scale)).max(1) as usize;
        let text = &text[text.char_indices().rev().take(fits).last().map_or(0, |(at, _)| at)..];
        self.text(self.size.0 - GAP - text.chars().count() as i32 * CELL.0 * scale, y, colour, scale, text);
    }

    /// A key at `place`, with its label in the middle.
    fn key(&mut self, (label, name): (&str, &str), at: Place, (colour, ink): (u32, u32), state: u8, does: Press, scale: i32) {
        let n = self.part(Role::Button, name, "", at, state, Some(does));
        let (x, y, w, h) = at;
        let label = self.look.own(label, TURKISH);
        let colours = self.look.colours();
        self.room();
        if self.on == n {
            self.list.rect(x as i16 - 3, y as i16 - 3, w as u16 + 6, h as u16 + 6, colours.text);
        }
        // Black keys on black have an edge.
        if self.look.theme == Theme::Strong {
            self.list.rect(x as i16 - 1, y as i16 - 1, w as u16 + 2, h as u16 + 2, colours.text);
        }
        self.list.rect(x as i16, y as i16, w as u16, h as u16, colour);
        let ink = if state & DISABLED != 0 { colours.dim } else { ink };
        self.text(x + (w - label.chars().count() as i32 * CELL.0 * scale) / 2, y + (h - CELL.1 * scale) / 2, ink, scale, label);
    }

    fn strip(&mut self, mode: Mode) {
        let colours = self.look.colours();
        let w = self.size.0 / MODES.len() as i32;
        for (n, (this, short, whole, _)) in MODES.iter().enumerate() {
            let chosen = *this == mode;
            let at = (n as i32 * w + 1, 0, w - 2, STRIP - 2);
            let paint = if chosen { (colours.text, colours.ground) } else { (colours.other, colours.text) };
            self.key((short, whole), at, paint, if chosen { SELECTED } else { 0 }, Press::Mode(n), 1);
        }
    }

    fn keys(&mut self, keys: &[Key], columns: usize, top: i32, calculator: &Calculator) {
        let colours = self.look.colours();
        let bits = match calculator.word.bits { 8 => "8", 16 => "16", 32 => "32", _ => "64" };
        for (n, Key(label, name, does)) in keys.iter().enumerate() {
            let at = place(n, (columns, keys.len()), top, self.size);
            let digit = label.bytes().next().and_then(|byte| char::from(byte).to_digit(16)).filter(|_| label.len() == 1);
            let paint = match does {
                Press::Equals => (colours.accent, colours.on_accent),
                Press::Type(".") => (colours.button, colours.text),
                Press::Type(_) if digit.is_some() && (*label != "e") => (colours.button, colours.text),
                _ => (colours.other, colours.text),
            };
            let off = calculator.mode == Mode::Programmer && digit.is_some_and(|digit| digit >= calculator.word.base);
            let label = match does {
                Press::Degrees if calculator.given.degrees => "deg",
                Press::Bits => bits,
                _ => label,
            };
            let state = match does {
                _ if off => DISABLED,
                Press::Degrees if calculator.given.degrees => SELECTED,
                _ => 0,
            };
            let scale = if label.len() == 1 && at.3 >= 24 { 2 } else { 1 };
            self.key((label, name), at, paint, state, *does, scale);
        }
    }

    /// The sum and its answer, large, down to `TOP`.
    fn display(&mut self, colours: &Colours, sum: &str, answer: &str) {
        self.list.rect(0, STRIP as i16, self.size.0 as u16, (TOP - STRIP) as u16, colours.field);
        let scale = if sum.len() as i32 * CELL.0 * 2 <= self.size.0 - 2 * GAP || self.size.0 < 240 { 2 } else { 1 };
        self.right(sum, STRIP + 12, scale, colours.text);
        self.right(answer, STRIP + 46, 2, colours.dim);
        self.part(Role::Edit, "sum", sum, (0, STRIP, self.size.0, 40), LIVE, None);
        self.part(Role::Label, "answer", answer, (0, STRIP + 40, self.size.0, TOP - STRIP - 40), 0, None);
    }

    fn standard(&mut self) {
        let colours = self.look.colours();
        for (n, key) in KEYS.iter().enumerate() {
            let paint = match key {
                b'=' => (colours.accent, colours.on_accent),
                b'0'..=b'9' | b'.' => (colours.button, colours.text),
                _ => (colours.other, colours.text),
            };
            const DOES: [Press; 20] = [
                Press::Clear, Press::Type("("), Press::Type(")"), Press::Type("/"), Press::Type("7"), Press::Type("8"), Press::Type("9"), Press::Type("*"),
                Press::Type("4"), Press::Type("5"), Press::Type("6"), Press::Type("-"), Press::Type("1"), Press::Type("2"), Press::Type("3"), Press::Type("+"),
                Press::Type("0"), Press::Type("."), Press::Type("%"), Press::Equals,
            ];
            let label = core::str::from_utf8(core::slice::from_ref(key)).unwrap_or("?");
            self.key((label, name(key)), place(n, (4, KEYS.len()), TOP, self.size), paint, 0, DOES[n], 2);
        }
    }

    fn programmer(&mut self, calculator: &Calculator) {
        const ROW: i32 = 16;
        let colours = self.look.colours();
        let sum = &calculator.sums[calculator.index()];
        let value = integers::value(&sum.text[..sum.len], calculator.word);
        self.list.rect(0, TOP as i16, self.size.0 as u16, (4 * ROW) as u16, colours.field);
        for (n, (base, short, whole)) in BASES.into_iter().enumerate() {
            let mut text = [0; integers::TEXT];
            let text = value.map_or("", |value| integers::write(value, calculator.word, base, &mut text));
            let y = TOP + n as i32 * ROW;
            let chosen = base == calculator.word.base;
            let paint = if chosen { (colours.text, colours.ground) } else { (colours.other, colours.text) };
            self.key((short, whole), (2, y + 1, 26, ROW - 3), paint, if chosen { SELECTED } else { 0 }, Press::Base(base), 1);
            self.text(34, y + 3, colours.text, 1, text);
            self.part(Role::Label, whole, text, (34, y, self.size.0 - 34, ROW), 0, None);
        }
        self.keys(&PROGRAMMER, 6, TOP + 4 * ROW, calculator);
    }

    fn units(&mut self, calculator: &Calculator) {
        const ROW: i32 = 15;
        let colours = self.look.colours();
        for (n, group) in units::GROUPS.iter().enumerate() {
            let w = (self.size.0 - 2) / 6;
            let at = (2 + n as i32 % 6 * w, TOP + 3 + n as i32 / 6 * 17, w - 2, 15);
            let chosen = n == calculator.group;
            let paint = if chosen { (colours.text, colours.ground) } else { (colours.other, colours.text) };
            self.key((group.name, group.name), at, paint, if chosen { SELECTED } else { 0 }, Press::Group(n), 1);
        }
        let all = units::GROUPS[calculator.group].units;
        let sum = &calculator.sums[calculator.index()];
        let value = formula::value(&sum.text[..sum.len], calculator.given);
        let top = TOP + 42;
        for (n, unit) in all.iter().enumerate() {
            let y = top + n as i32 * ROW;
            let chosen = n == calculator.unit;
            let mut text = [0; real::TEXT];
            let text = value.map_or("", |value| real::write(all[calculator.unit].in_other(value, unit), &mut text));
            let part = self.part(Role::Item, unit.name, text, (2, y, self.size.0 - 4, ROW), if chosen { SELECTED } else { 0 }, Some(Press::Unit(n)));
            if self.on == part {
                self.list.rect(0, y as i16 - 1, self.size.0 as u16, ROW as u16 + 1, colours.text);
            }
            let (ground, ink) = if chosen { (colours.accent, colours.on_accent) } else { (colours.field, colours.text) };
            self.room();
            self.list.rect(2, y as i16, self.size.0 as u16 - 4, ROW as u16 - 1, ground);
            self.text(8, y + 3, ink, 1, unit.sign);
            self.text(44, y + 3, ink, 1, self.look.own(unit.name, TURKISH));
            self.text(self.size.0 - 8 - text.len() as i32 * CELL.0, y + 3, ink, 1, text);
        }
        self.keys(&NUMBERS, 7, top + 10 * ROW, calculator);
    }

    fn graph(&mut self, calculator: &Calculator) {
        let colours = self.look.colours();
        let (x, top, w, h) = graph(self.size);
        let plane = calculator.plane;
        let sum = &calculator.sums[calculator.index()];
        let ink = [colours.accent, if self.look.theme == Theme::Light { 0xffb0_3060 } else { 0xff6f_c3ff }, if self.look.theme == Theme::Light { 0xff2c_7a3f } else { 0xff8f_e388 }];
        self.list.rect(0, STRIP as i16, w as u16, 40, colours.field);
        // Where the pointer is, and the formulas' values there; or what is
        // wrong with one.
        let mut told = Line::new();
        let formulas = || sum.text[..sum.len].split(|&byte| byte == b';').take(CURVES);
        let at = |text: &[u8], x: f64| formula::value(text, Given { x, ..calculator.given });
        if let Some((column, _)) = calculator.trace {
            let here = plane.x(column, w);
            // As many digits as a pixel is worth.
            let step = real::pow(10.0, real::floor(real::log10(plane.pixel)));
            let here = real::round(here / step) * step;
            told = told.put("x=").put(real::write(here, &mut [0; real::TEXT]));
            for text in formulas().filter(|text| !text.is_empty()) {
                told = told.put("  ");
                told = match at(text, here) {
                    Ok(y) => told.put("y=").put(real::write(y, &mut [0; real::TEXT])),
                    Err(error) => told.put(self.look.own(error.text(), TURKISH)),
                };
            }
        } else if sum.len == 0 {
            told = told.put(self.look.own("y = a formula with x; more than one with ; between", TURKISH));
        } else if let Some(error) = formulas().find_map(|text| at(text, 1.0).err().filter(|error| matches!(error, formula::Error::Syntax(_) | formula::Error::TooDeep))) {
            told = told.put(self.look.own(error.text(), TURKISH));
        }
        self.text(GAP, STRIP + 6, colours.dim, 2, "y=");
        let fits = ((w - GAP - 30) / (2 * CELL.0)).max(1) as usize;
        let shown = sum.text();
        self.text(GAP + 26, STRIP + 6, colours.text, 2, &shown[shown.len().saturating_sub(fits)..]);
        self.text(GAP, STRIP + 28, colours.dim, 1, told.text());
        self.part(Role::Edit, "formula", shown, (0, STRIP, w, 26), LIVE, None);
        self.part(Role::Label, "values", told.text(), (0, STRIP + 26, w, 14), 0, None);
        self.part(Role::Picture, "graph", shown, (x, top, w, h), 0, None);
        // The lines and their numbers.
        let step = plane.step(48);
        let faint = if self.look.theme == Theme::Strong { 0xff40_4040 } else { colours.button };
        let (first, last) = (real::floor(plane.x(0, w) / step), real::floor(plane.x(w, w) / step));
        let mut n = first;
        while n <= last {
            if let Some(at) = plane.column(n * step, w).filter(|at| (0..w).contains(at)) {
                self.room();
                self.list.rect(at as i16, top as i16, 1, h as u16, if n == 0.0 { colours.dim } else { faint });
                let row = plane.row(0.0, h).unwrap_or(h).clamp(0, h - 12);
                self.text(at + 3, top + row + 2, colours.dim, 1, real::write(n * step, &mut [0; real::TEXT]));
            }
            n += 1.0;
        }
        let half = f64::from(h) * plane.pixel / 2.0;
        let (mut n, last) = (real::floor((plane.middle.1 - half) / step), real::floor((plane.middle.1 + half) / step));
        while n <= last {
            if let Some(at) = plane.row(n * step, h).filter(|at| (0..h).contains(at)) {
                self.room();
                self.list.rect(0, (top + at) as i16, w as u16, 1, if n == 0.0 { colours.dim } else { faint });
                if n != 0.0 {
                    let column = plane.column(0.0, w).unwrap_or(0).clamp(0, w - 40);
                    self.text(column + 3, top + at + 2, colours.dim, 1, real::write(n * step, &mut [0; real::TEXT]));
                }
            }
            n += 1.0;
        }
        for (text, ink) in formulas().zip(ink) {
            const WIDE: i32 = 2;
            let tall = f64::from(h) * plane.pixel;
            let mut before = None;
            for column in (0..=w).step_by(WIDE as usize) {
                let value = at(text, plane.x(column, w)).ok();
                if let (Some(a), Some(b)) = (before, value)
                    && formula::goes_on(a, b, at(text, (plane.x(column - WIDE, w) + plane.x(column, w)) / 2.0).ok(), tall)
                {
                    // Beyond the picture it is cut off a pixel past its edge.
                    let row = |y: f64| plane.row(y, h).unwrap_or(if y > plane.middle.1 { -1 } else { h }).clamp(-1, h);
                    let (from, to) = (row(a), row(b));
                    if (from, to) != (-1, -1) && (from, to) != (h, h) {
                        self.room();
                        let inside = |row: i32| (top + row.clamp(0, h - 1)) as i16;
                        self.list.line((column - WIDE) as i16, inside(from), column as i16, inside(to), ink);
                    }
                }
                before = value;
            }
        }
        self.list.rect(0, (top + h) as i16, w as u16, (self.size.1 - top - h) as u16, colours.ground);
        self.keys(&GRAPH, GRAPH.len(), top + h, calculator);
    }

    fn draw(&mut self, calculator: &Calculator) -> bool {
        let colours = self.look.colours();
        self.list.reset().clear(if calculator.mode == Mode::Graph { colours.field } else { colours.ground });
        self.access.reset();
        *self.does = [None; 64];
        if calculator.mode == Mode::Graph {
            self.graph(calculator);
        } else {
            let answer = calculator.answer();
            self.display(&colours, calculator.sums[calculator.index()].text(), self.look.own(answer.text(), TURKISH));
            match calculator.mode {
                Mode::Standard => self.standard(),
                Mode::Scientific => self.keys(&SCIENTIFIC, 6, TOP, calculator),
                Mode::Programmer => self.programmer(calculator),
                _ => self.units(calculator),
            }
        }
        // Last, so that Tab goes from the sum to the keys.
        self.strip(calculator.mode);
        self.fine && self.window.draw(self.list).is_ok() && self.window.describe(self.access, Some(self.on)).is_ok()
    }
}

/// The window's size as another kind of calculator needs it: its own, unless
/// the person chose a larger one.
fn fit(window: &Window, mode: usize, size: (i32, i32), asked: &mut (i32, i32)) {
    let (.., want) = MODES[mode];
    let to = if size == *asked { want } else { (size.0.max(want.0), size.1.max(want.1)) };
    if to != size && window.size(to.0 as u32, to.1 as u32).is_ok() {
        *asked = to;
    }
}

fn window(mode: usize, text: &str) -> i32 {
    let mut size = MODES[mode].3;
    let mut asked = size;
    let mut look = Look::default();
    let Ok(window) = Window::new(size.0 as u32, size.1 as u32, "Calculator") else { return 3 };
    // SAFETY: the program has one thread; nothing else refers to this.
    let (list, access) = unsafe { (&mut *(&raw mut LIST), &mut *(&raw mut ACCESS)) };
    let mut does = [None; 64];
    let mut focus = Focus::new();
    let mut calculator = Calculator {
        mode: MODES[mode].0, sums: [Sum::new(); MODES.len()], given: Given::default(), word: Word { base: 10, bits: 64 }, group: 0, unit: 0,
        plane: HOME, trace: None, drags: false,
    };
    calculator.sum().put(text);
    let (mut changed, mut control) = (true, 0u8);
    loop {
        if changed {
            let mut page = Page { window: &window, list, access, size, look, on: focus.on, does: &mut does, count: 0, drawn: 0, fine: true };
            if !page.draw(&calculator) {
                return 4;
            }
        }
        changed = true;
        let before = calculator.index();
        match window.event(1000) {
            Ok(Some(e)) if e.kind == EV_CLOSE => return 0,
            Ok(Some(e)) if e.kind == EV_SCALE => {}
            Ok(Some(e)) if e.kind == EV_LOOK => {
                look = e.look().unwrap_or(look);
                let _ = window.title(look.own("Calculator", TURKISH));
            }
            Ok(Some(e)) if e.kind == EV_RESIZE => size = (i32::from(e.x), i32::from(e.y)),
            Ok(Some(e)) if e.kind == EV_WHEEL && calculator.mode == Mode::Graph && calculator.trace.is_some() => {
                let (_, top, w, h) = graph(size);
                let at = (i32::from(e.x), i32::from(e.y) - top);
                calculator.plane = calculator.plane.zoomed(if e.wheel() < 0 { 0.8 } else { 1.25 }, at, (w, h));
            }
            Ok(Some(e)) if e.kind == EV_POINTER && calculator.mode == Mode::Graph => {
                let (_, top, w, h) = graph(size);
                let at = (i32::from(e.x), i32::from(e.y) - top);
                let on = (0..w).contains(&at.0) && (0..h).contains(&at.1);
                if e.buttons & 1 == 0 {
                    calculator.drags = false;
                }
                if let (true, Some(from)) = (calculator.drags, calculator.trace) {
                    calculator.plane = calculator.plane.moved((from.0 - at.0, from.1 - at.1));
                    calculator.trace = Some(at);
                } else {
                    let trace = on.then_some(at);
                    changed = trace != calculator.trace;
                    calculator.trace = trace;
                }
            }
            Ok(Some(e)) if e.kind == EV_BUTTON && e.code == 0 => {
                let at = (i32::from(e.x), i32::from(e.y));
                // The list that names the parts is where they are.
                match access.at(at.0, at.1).and_then(|n| does[n]) {
                    Some(press) if e.down => {
                        calculator.press(press, size);
                        focus.on = 0;
                    }
                    _ => {
                        calculator.drags = e.down && calculator.trace.is_some();
                        changed = false;
                    }
                }
            }
            Ok(Some(e)) if e.kind == EV_KEY => {
                let held = match e.code { 0xe0 => 1, 0xe4 => 2, _ => 0 };
                control = if e.down { control | held } else { control & !held };
                if control != 0 {
                    match e.code {
                        0x1e..=0x22 if e.down => calculator.press(Press::Mode(usize::from(e.code - 0x1e)), size),
                        _ => changed = false,
                    }
                } else {
                    match focus.key(e.code, e.down, access) {
                        Did::Moved => {}
                        Did::Pressed(n) => {
                            if let Some(press) = does.get(n).copied().flatten() {
                                calculator.press(press, size);
                            }
                        }
                        Did::Nothing if !e.down => changed = false,
                        Did::Nothing => {
                            // Enter, Escape and Backspace; then what the key
                            // types.
                            match e.code {
                                0x28 | 0x58 => calculator.equals(),
                                0x29 => calculator.press(Press::Clear, size),
                                0x2a => calculator.press(Press::Back, size),
                                _ if e.text_len == 1 => calculator.key(e.text[0]),
                                _ => changed = false,
                            }
                            if changed {
                                focus.on = 0;
                            }
                        }
                    }
                }
            }
            Ok(_) => changed = false,
            Err(_) => return 5,
        }
        if calculator.index() != before {
            focus.on = 0;
            calculator.trace = None;
            fit(&window, calculator.index(), size, &mut asked);
        }
    }
}

/// `5 km in mi`: what is before the last three words, in the first of them.
fn converted(text: &str) -> Option<Result<f64, formula::Error>> {
    let mut words = text.trim().rsplitn(4, ' ');
    let (to, between, from, value) = (words.next()?, words.next()?, words.next()?, words.next()?);
    if !matches!(between, "in" | "to") {
        return None;
    }
    let ((group, from), (other, to)) = (units::find(from)?, units::find(to)?);
    let units = units::GROUPS[group].units;
    (group == other).then(|| formula::value(value.as_bytes(), Given::default()).map(|value| units[from].in_other(value, &units[to])))
}

/// Print the answer to `text`: as a sum of decimal numbers if it is one, else
/// as units, as a formula, or as whole numbers.
fn print(text: &str) -> i32 {
    let bytes = text.as_bytes();
    let exact = calculator::value(bytes);
    if let Ok(value) = exact {
        println!("{}", calculator::write(value, &mut [0; calculator::TEXT]));
        return 0;
    }
    let real = converted(text).unwrap_or_else(|| formula::value(bytes, Given::default()));
    if let (Err(calculator::Error::Syntax(_) | calculator::Error::TooLarge), Ok(value)) = (exact, real) {
        println!("{}", real::write(value, &mut [0; real::TEXT]));
        return 0;
    }
    let word = Word { base: 10, bits: 64 };
    let whole = integers::value(bytes, word);
    if let Ok(value) = whole {
        println!("{} 0x{}", integers::write(value, word, 10, &mut [0; integers::TEXT]), integers::write(value, word, 16, &mut [0; integers::TEXT]));
        return 0;
    }
    // What is a sum, a formula or whole numbers, but has no answer, says why.
    println!("calc: {}", match (exact, real, whole) {
        (Err(error), ..) if !matches!(error, calculator::Error::Syntax(_)) => error.text(),
        (_, Err(error), _) if !matches!(error, formula::Error::Syntax(_)) => error.text(),
        (_, _, Err(error)) => error.text(),
        _ => "not a sum",
    });
    1
}

fn main(args: wolfos::Args) -> i32 {
    if args.len() < 2 {
        return window(0, "");
    }
    if args.len() == 2 && args.get(1) == Some("-") {
        let (mut line, mut last) = ([0; 1024], 0);
        while let Some(sum) = wolfos::terminal::line(&mut line) {
            if !sum.trim().is_empty() {
                last = print(sum);
            }
        }
        return last;
    }
    let mode = MODES.iter().position(|(.., name, _)| Some(*name) == args.get(1));
    let mut sum = Sum::new();
    for n in if mode.is_some() { 2 } else { 1 }..args.len() {
        if sum.len > 0 {
            sum.put(" ");
        }
        let (before, word) = (sum.len, args.get(n).unwrap_or("?"));
        sum.put(word);
        if sum.len == before && !word.is_empty() {
            println!("calc: too long");
            return 1;
        }
    }
    match mode {
        Some(mode) => window(mode, sum.text()),
        None => print(sum.text()),
    }
}

entry!(main);
