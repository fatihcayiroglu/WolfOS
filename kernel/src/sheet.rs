//! WolfOS's own windows as what they mean and not as a grid (ADR-0620):
//! WolfSettings, WolfFiles, WolfMonitor, the launcher, the panel and the
//! questions write their text into a terminal's cells, which the screen
//! reader and the tests read. Here each part of a row is drawn in letters as
//! wide as they are, the chosen row on the accent, and beside it what it
//! stands for: a switch, a slider, a share or a sign.

#[cfg(not(test))]
use crate::{terminal, terminal_render, window_frame};
#[cfg(test)]
use super::{terminal, taskbar::window_frame, terminal_render};
use terminal::{BOLD, DEFAULT_FG, INVERSE, Terminal};
use window_frame::words;
use wolfos_model::ease::readable;
use wolfos_model::icons::Icon;
pub use wolfos_model::marks::{Mark, Row};
use wolfos_model::paint::Painter;
use wolfos_model::paint::shape::between;
use wolfos_model::theme::{Accent, Style};
use wolfos_model::typeset::Letters;

/// How the rows of a window are laid out.
#[derive(Clone, Copy, Debug, Default)]
pub struct Plan<'a> {
    /// Columns where another part begins, whatever is before it: in the rows
    /// of a card, or in all others where `values` is set.
    pub columns: &'a [usize],
    /// From this column on, parts end where their cells end: numbers.
    pub ends: usize,
    /// Where signs are, in columns.
    pub sign: usize,
    /// Rows that stand on a card of their own: the first, and after the last.
    pub card: (usize, usize),
    /// A line above this row, if it is not the first.
    pub rule: usize,
    /// What stands behind a name matters more than the name.
    pub values: bool,
    /// The columns at the left that lead to other parts of the application.
    pub pane: Option<Pane<'a>>,
    /// The row from which on text is less than what is above it, if not 0.
    pub soft: usize,
    /// A row where letters are written, drawn as a field, from this column on
    /// for so many.
    pub field: Option<(usize, usize, usize)>,
    /// The column from which on something else stands beside the rows, if not
    /// 0.
    pub split: usize,
    /// Rows whose text before that is drawn by others.
    pub bare: (usize, usize),
}

/// Where an application can go (ADR-0622).
#[derive(Clone, Copy, Debug)]
pub struct Pane<'a> {
    /// How many columns that takes.
    pub cols: usize,
    /// The row of the first, and the sign of each.
    pub first: usize,
    pub signs: &'a [Icon],
    /// Which of them is shown now.
    pub on: Option<usize>,
}

/// From the window's edge to its cards and to what is at a row's end.
const EDGE: i32 = 4;
const END: i32 = 14;
/// Parts of a row, and the bytes of one.
const PARTS: usize = 12;
const BYTES: usize = 640;

/// The size of the letters in rows this high, in tenths of a unit.
pub const fn em(high: u32) -> u32 {
    match high {
        0..=11 => 88,
        12..=17 => 118,
        _ => 128,
    }
}

#[derive(Clone, Copy, Default)]
struct Part {
    from: usize,
    /// After its last letter, and after its last cell.
    to: usize,
}

/// Draw `term`, its cells `cell` units each, in the window of `width` units
/// the painter is at. `row` says what a row stands for.
pub fn paint<const COLS: usize, const ROWS: usize, const NAMES: usize>(
    term: &Terminal<COLS, ROWS, NAMES>, (cw, ch): (u32, u32), width: u32, style: Style, plan: Plan<'_>, row: &dyn Fn(usize) -> Row, painter: &mut Painter<'_, '_>,
) {
    let t = style.tokens();
    let (_, seen) = painter.cells((cw, ch));
    let (cols, rows) = term.size();
    painter.fill(0, 0, width, rows as u32 * ch, t.surface);
    let left = plan.pane.map_or(0, |pane| pane.cols as u32 * cw);
    if let Some(pane) = plan.pane {
        painter.fill(0, 0, left, rows as u32 * ch, t.sunk);
        painter.fill(left as i32 - 1, 0, 1, rows as u32 * ch, t.line);
        for (n, sign) in pane.signs.iter().enumerate() {
            let (y, on) = (((pane.first + n) as u32 * ch) as i32, pane.on == Some(n));
            if on {
                painter.round(EDGE, y, left - 2 * EDGE as u32, ch, style.inner().min(ch / 2), t.raised);
                painter.round(EDGE, y + 3, 3, ch - 6, 1, style.accent());
            }
            let side = (ch - 2).min(16);
            sign.draw(painter, (3 * EDGE, y + ((ch - side) / 2) as i32), side, (if on { t.ink } else { t.soft }, style.accent()));
        }
    }
    if plan.split != 0 {
        let (from, to) = plan.card;
        painter.fill((plan.split as u32 * cw) as i32 + EDGE, (from as u32 * ch) as i32, 1, to.saturating_sub(from) as u32 * ch, t.line);
    }
    if let Some((row, from, cols)) = plan.field {
        let (x, y) = ((from as u32 * cw) as i32 + EDGE, (row as u32 * ch) as i32);
        let wide = cols as u32 * cw - 2 * EDGE as u32;
        painter.round(x, y + 1, wide, ch - 2, style.inner().min(ch / 2 - 1), t.sunk);
        painter.round_edge(x, y + 1, wide, ch - 2, style.inner().min(ch / 2 - 1), t.line);
    }
    if plan.card.0 < plan.card.1 && plan.split == 0 && !style.strong() {
        let (y, high) = ((plan.card.0 as u32 * ch) as i32, (plan.card.1 - plan.card.0) as u32 * ch);
        painter.round(left as i32 + EDGE, y - 2, width - left - 2 * EDGE as u32, high + 4, style.inner(), t.sunk);
    }
    if plan.rule != 0 {
        painter.fill(left as i32 + EDGE + 4, (plan.rule as u32 * ch) as i32 - 1, width - left - 2 * EDGE as u32 - 8, 1, t.line);
    }
    // Letters may reach a little out of their row.
    for n in seen.start.saturating_sub(1)..(seen.end + 1).min(rows) {
        let line = Line { term, cw, ch, width, cols, style, plan, n };
        line.paint(row(n), painter);
    }
}

/// Draw row `n` as one line from `left` on, up to `right`, each part right
/// after the one before; `left` is where it ends then.
pub fn line<const COLS: usize, const ROWS: usize, const NAMES: usize>(
    term: &Terminal<COLS, ROWS, NAMES>, n: usize, (left, right): (&mut i32, i32), high: u32, (style, ink): (Style, u32), em: u32, painter: &mut Painter<'_, '_>,
) {
    let line = Line { term, cw: 1, ch: high, width: 0, cols: term.size().0, style, plan: Plan::default(), n };
    let (parts, count) = line.parts();
    for &part in &parts[..count] {
        let mut bytes = [0; BYTES];
        let text = line.text(part, &mut bytes);
        let chip = line.attrs(part.from).0 & INVERSE != 0;
        let around = if chip { 7 } else { 0 };
        let room = right - *left - 2 * around;
        if room < 24 {
            return;
        }
        let mut colour = ink;
        if chip {
            let wide = window_frame::words_width(painter, text, em).min(room as u32) + 2 * around as u32;
            painter.round(*left, 6, wide, high - 11, style.inner(), style.accent());
            colour = style.on_accent();
        }
        *left += words(painter, (*left + around, 0), high, room as u32, text, Letters { em, colour, bold: false }) as i32 + 2 * around + 8;
    }
}

struct Line<'a, const COLS: usize, const ROWS: usize, const NAMES: usize> {
    term: &'a Terminal<COLS, ROWS, NAMES>,
    cw: u32,
    ch: u32,
    width: u32,
    cols: usize,
    style: Style,
    plan: Plan<'a>,
    n: usize,
}

impl<const COLS: usize, const ROWS: usize, const NAMES: usize> Line<'_, COLS, ROWS, NAMES> {
    /// Where the rows end: at what stands beside them.
    fn right(&self) -> i32 {
        if self.plan.split != 0 && (self.plan.card.0..self.plan.card.1).contains(&self.n) { (self.plan.split as u32 * self.cw) as i32 } else { self.width as i32 }
    }

    /// The column after the pane.
    fn left(&self) -> usize {
        self.plan.pane.map_or(0, |pane| pane.cols)
    }

    /// Whether a column begins here, in this row.
    fn begins(&self, col: usize) -> bool {
        (col != 0 && (col == self.left() || col == self.plan.split)) || (self.plan.values != (self.plan.card.0..self.plan.card.1).contains(&self.n)) && self.plan.columns.contains(&col)
    }

    fn attrs(&self, col: usize) -> (u8, u8) {
        let cell = self.term.cell(self.n, col);
        (cell.attrs() & (BOLD | INVERSE), cell.fg())
    }

    fn is(&self, col: usize, ch: char) -> bool {
        col < self.cols && self.term.cell(self.n, col).ch() == ch
    }

    /// The parts of the row: two blanks end one, and so does another look.
    fn parts(&self) -> ([Part; PARTS], usize) {
        let (mut parts, mut count, mut col) = ([Part::default(); PARTS], 0, 0);
        while col < self.cols && count < PARTS {
            if self.is(col, ' ') {
                col += 1;
                continue;
            }
            let (from, look) = (col, self.attrs(col));
            let mut to = col + 1;
            col += 1;
            // What marks a row stands by itself, whatever comes after it.
            if (self.left()..self.left() + 3).contains(&from) && (self.is(from, '>') || self.is(from, '*')) {
                parts[count] = Part { from, to };
                count += 1;
                continue;
            }
            while col < self.cols && self.attrs(col) == look && !self.begins(col) {
                if !self.is(col, ' ') {
                    to = col + 1;
                } else if self.is(col + 1, ' ') || col + 1 == self.cols {
                    break;
                }
                col += 1;
            }
            parts[count] = Part { from, to };
            count += 1;
        }
        (parts, count)
    }

    /// Where what begins in this column is drawn: a cell further than where a
    /// column begins is still in line with the others in it.
    fn place(&self, col: usize) -> i32 {
        let by = usize::from(col > 0 && self.begins(col - 1));
        (col - by) as i32 * self.cw as i32
    }

    /// Whether `next` goes on with what `part` says, a blank after it and
    /// not in a column of its own.
    fn follows(&self, part: Part, next: Part) -> bool {
        next.from == part.to + 1 && next.from < self.plan.ends && !self.begins(next.from) && !self.begins(part.to) && !self.is(part.from, '[')
            && part.from > self.left() + 2
    }

    /// The chosen cells of the row, and whether they are all of it.
    fn chosen(&self) -> Option<(usize, usize, bool)> {
        let on = |col: &usize| self.attrs(*col).0 & INVERSE != 0;
        let left = self.left();
        let Some(from) = (left..self.cols).find(on) else {
            return (left..left + 2).any(|col| self.is(col, '>')).then_some((left, self.cols, true));
        };
        let to = (from..self.cols).find(|col| !on(col)).unwrap_or(self.cols);
        Some((from, to, from < left + 2 && (from..to.min(from + 3)).any(|col| self.is(col, '>'))))
    }

    fn text<'b>(&self, part: Part, out: &'b mut [u8; BYTES]) -> &'b [u8] {
        let (mut len, mut all) = (0, ['\0'; terminal::CLUSTER]);
        for col in part.from..part.to {
            let cell = self.term.cell(self.n, col);
            if cell.ch() == terminal::WIDE_TAIL && !self.term.is_cluster(cell) {
                continue;
            }
            let count = self.term.cluster(cell, &mut all);
            for ch in &all[..count] {
                if len + ch.len_utf8() > BYTES {
                    return &out[..len];
                }
                len += ch.encode_utf8(&mut out[len..]).len();
            }
        }
        &out[..len]
    }

    fn paint(&self, row: Row, painter: &mut Painter<'_, '_>) {
        let (style, t, ch, cw) = (self.style, self.style.tokens(), self.ch, self.cw as i32);
        let y = (self.n as u32 * ch) as i32;
        let chosen = self.chosen();
        let whole = chosen.is_some_and(|chosen| chosen.2);
        let radius = style.inner().min(ch / 2);
        let (left, pane) = (self.left(), self.left() as i32 * cw);
        let (parts, count) = self.parts();
        let mut em = em(ch);
        let ink = |plain: u32| if whole { style.on_accent() } else { plain };
        match chosen {
            // Drawn by others, as its text is.
            Some(_) if (self.plan.bare.0..self.plan.bare.1).contains(&self.n) => {}
            Some((.., true)) => painter.round(pane + EDGE, y, (self.right() - pane - 2 * EDGE) as u32, ch, radius, style.accent()),
            // A blank that is chosen is where letters are written.
            Some((from, to, _)) if to > from + 1 => {
                painter.round(from as i32 * cw, y, (to - from) as u32 * self.cw, ch, radius, style.accent());
            }
            _ => {}
        }
        let mut signed = 0;
        if let Some(sign) = row.sign {
            let side = (ch - 2).min(16);
            signed = self.plan.sign as i32 * cw + side as i32 + 5;
            let colour = ink(if row.bright { style.accent() } else { t.soft });
            let bright = ink(style.accent());
            let middle = self.plan.sign as i32 * cw;
            sign.draw(painter, (middle, y + ((ch - side) / 2) as i32), side, (colour, bright));
        }
        let end = self.width as i32 - END;
        let mark = self.mark(row.mark, whole, y, painter);
        let mut written = 0;
        let mut names = 0;
        for (n, &part) in parts[..count].iter().enumerate() {
            let mut bytes = [0; BYTES];
            let text = self.text(part, &mut bytes);
            let (attrs, fg) = self.attrs(part.from);
            let x = part.from as i32 * cw;
            if part.from < left {
                // Where one can go: its name behind its sign.
                let on = self.plan.pane.is_some_and(|pane| pane.on.is_some_and(|on| pane.first + on == self.n));
                let x = x.max(if n == 0 && part.from > 1 { 3 * EDGE + (ch - 2).min(16) as i32 + 6 } else { 0 });
                let colour = if on || attrs & BOLD != 0 { t.ink } else { t.soft };
                words(painter, (x, y), ch, (pane - x - 3).max(0) as u32, text, Letters { em: if attrs & BOLD != 0 && !on { em + 8 } else { em }, colour, bold: attrs & BOLD != 0 });
                continue;
            }
            if whole && part.from < left + 3 && text == b">" {
                continue;
            }
            let beside = self.plan.split != 0 && part.from >= self.plan.split;
            if !beside && (self.plan.bare.0..self.plan.bare.1).contains(&self.n) {
                continue;
            }
            // What is marked, with or without being chosen.
            if part.from < left + 3 && text == b"*" {
                let side = ch / 3;
                painter.round(pane + EDGE + 2, y + ((ch - side) / 2) as i32, side, side, side / 2, ink(style.accent()));
                continue;
            }
            let bold = attrs & BOLD != 0;
            let colour = match () {
                () if whole && !beside || attrs & INVERSE != 0 => style.on_accent(),
                () if fg != DEFAULT_FG => readable(terminal_render::palette(style.theme)[usize::from(fg & 15)], t.surface, 45),
                () if beside => if bold { t.ink } else { t.soft },
                () if self.plan.soft != 0 && self.n >= self.plan.soft => t.soft,
                () if attrs & BOLD != 0 || (names == 0) != self.plan.values => t.ink,
                () => t.soft,
            };
            names += 1;
            if let Some(label) = text.strip_prefix(b"[ ").and_then(|text| text.strip_suffix(b" ]")) {
                // A button.
                let wide = (part.to - part.from) as u32 * self.cw;
                let on = attrs & INVERSE != 0;
                painter.round(x, y, wide, ch, radius, if on { style.accent() } else { t.raised });
                painter.round_edge(x, y, wide, ch, radius, if on { style.accent() } else { t.line });
                let own = window_frame::words_width(painter, label, em).min(wide);
                words(painter, (x + ((wide - own) / 2) as i32, y), ch, wide, label, Letters { em, colour, bold });
                continue;
            }
            if bold && ch > 11 {
                em += 12;
            }
            let last = if mark == 0 { end } else { mark };
            let next = match parts[..count].get(n + 1) {
                Some(&next) if self.follows(part, next) => last,
                Some(next) => self.place(next.from),
                None => last,
            };
            let x = if n != 0 && parts[n - 1].from >= left && self.follows(parts[n - 1], part) {
                self.place(part.from).max(written + 5)
            } else if part.from >= self.plan.ends && !beside {
                (part.to as i32 * cw).min(last).min(self.right() - END) - window_frame::words_width(painter, text, em) as i32
            } else {
                // Never on the sign.
                self.place(part.from).max(if names == 1 { signed } else { 0 }).max(if left == 0 { 0 } else { pane + 2 * EDGE })
            };
            let room = if part.from >= self.plan.ends && !beside { self.width } else { (next - x - 3).max(0) as u32 };
            written = x + words(painter, (x, y), ch, room, text, Letters { em, colour, bold }) as i32;
            em = self::em(ch);
        }
        if let Some((from, to, false)) = chosen && to == from + 1 && self.is(from, ' ') {
            painter.fill(written.max(pane + 3 * cw) + 1, y + 1, 2, ch - 2, style.accent());
        }
    }

    /// Draw what is at the row's end; where it begins, or 0.
    fn mark(&self, mark: Mark, whole: bool, y: i32, painter: &mut Painter<'_, '_>) -> i32 {
        let (style, t, ch) = (self.style, self.style.tokens(), self.ch);
        let end = self.width as i32 - END;
        let (on, ink) = if whole { (style.on_accent(), style.accent()) } else { (style.accent(), style.on_accent()) };
        let off = if whole { between(style.accent(), style.on_accent(), 110) } else { t.line };
        // Where the lines are as strong as the letters, what is not on is
        // told by its edge alone.
        let bare = style.strong() && !whole;
        let rail = |painter: &mut Painter<'_, '_>, x: i32, y: i32, w: u32, h: u32| {
            painter.round(x, y, w, h, h / 2, if bare { t.surface } else { off });
            if bare {
                painter.round_edge(x, y, w, h, h / 2, t.line);
            }
        };
        match mark {
            Mark::None => 0,
            Mark::Switch(set) => {
                let high = (ch - 2).min(14);
                let (wide, y) = (high * 7 / 4, y + ((ch - high) / 2) as i32);
                let x = end - wide as i32;
                if set { painter.round(x, y, wide, high, high / 2, on) } else { rail(painter, x, y, wide, high) }
                let knob = high - 4;
                painter.round(if set { x + (wide - knob) as i32 - 2 } else { x + 2 }, y + 2, knob, knob, knob / 2, if set { ink } else { t.ink });
                x
            }
            Mark::Slider(part) => {
                let wide = ((self.width - self.left() as u32 * self.cw) / 4).min(80);
                let x = end - wide as i32;
                let middle = y + (ch / 2) as i32;
                let at = wide * u32::from(part.min(100)) / 100;
                rail(painter, x, middle - 2, wide, 4);
                painter.round(x, middle - 2, at.max(4), 4, 2, on);
                let knob = (ch - 2).min(12);
                painter.round(x + (at * (wide - knob) / wide.max(1)) as i32, middle - (knob / 2) as i32, knob, knob, knob / 2, on);
                x
            }
            Mark::Meter(part) => {
                let wide = (self.width - self.left() as u32 * self.cw) / 7;
                let x = end - wide as i32;
                let high = (ch / 3).min(6);
                let y = y + ((ch - high) / 2) as i32;
                rail(painter, x, y, wide, high);
                if part != 0 {
                    // What is nearly used up is told by another colour too.
                    let colour = if part >= 90 && !whole && !style.strong() { t.danger.0 } else { on };
                    painter.round(x, y, (wide * u32::from(part.min(100)) / 100).max(high), high, high / 2, colour);
                }
                x
            }
            Mark::Accents(now) => {
                let side = (ch - 4).min(12);
                let step = side as i32 + 3;
                let x = end - step * Accent::ALL.len() as i32;
                let y = y + ((ch - side) / 2) as i32;
                for (n, accent) in Accent::ALL.into_iter().enumerate() {
                    let x = x + 3 + n as i32 * step;
                    if accent == now {
                        painter.round(x - 2, y - 2, side + 4, side + 4, side / 2 + 2, if whole { style.on_accent() } else { t.ink });
                    }
                    painter.round(x, y, side, side, side / 2, accent.colours(style.theme).0);
                }
                x
            }
            Mark::Pages(now, of) => {
                let side = (ch / 3).clamp(4, 6);
                let step = side as i32 + 3;
                let x = end - step * i32::from(of) - 6;
                for n in 0..of {
                    let wide = if n == now { side + 6 } else { side };
                    let x = x + i32::from(n) * step + if n > now { 6 } else { 0 };
                    painter.round(x, y + ((ch - side) / 2) as i32, wide, side, side / 2, if n == now { on } else { off });
                }
                x
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wolfos_model::theme::Theme;

    const W: u32 = 320;
    const H: u32 = 80;

    fn drawn(text: &str, style: Style, plan: Plan<'_>, row: &dyn Fn(usize) -> Row) -> Vec<u32> {
        let mut term = Terminal::<40, 4, 16>::new();
        term.feed(text.as_bytes());
        let mut p = vec![0; (W * H) as usize];
        window_frame::picture(&mut p, W, H, W, |painter| {
            paint(&term, (8, 20), W, style, plan, row, painter);
            Some(())
        }).unwrap();
        p
    }

    fn at(p: &[u32], x: u32, y: u32) -> u32 {
        p[(y * W + x) as usize]
    }

    #[test]
    fn a_row_is_split_where_its_parts_are() {
        let mut term = Terminal::<40, 4, 16>::new();
        term.feed("   GUI+Space layout Türkçe Q\r\n \x1b[7m> One   12\x1b[m\r\n [ Yes ] \x1b[7m[ No ]\x1b[m".as_bytes());
        let parts = |n: usize| {
            let line = Line { term: &term, cw: 8, ch: 20, width: W, cols: 40, style: Style::default(), plan: Plan { columns: &[3, 20], card: (0, 2), ..Plan::default() }, n };
            let (parts, count) = line.parts();
            let all: Vec<String> = parts[..count].iter().map(|&part| String::from_utf8(line.text(part, &mut [0; BYTES]).to_vec()).unwrap()).collect();
            (all, line.chosen())
        };
        assert_eq!(parts(0), (vec!["GUI+Space layout".into(), "Türkçe Q".into()], None));
        assert_eq!(parts(1), (vec![">".into(), "One".into(), "12".into()], Some((1, 11, true))));
        assert_eq!(parts(2), (vec!["[ Yes ]".into(), "[ No ]".into()], Some((9, 15, false))));
    }

    #[test]
    fn the_chosen_row_and_what_is_on_stand_out_in_every_theme() {
        for style in Theme::ALL.map(Style::of) {
            let row = |on| move |n| if n < 2 { Row { mark: Mark::Switch(on), ..Row::default() } } else { Row::default() };
            let text = "   One              On\r\n \x1b[7m> Two              On \x1b[m\r\n";
            let on = drawn(text, style, Plan::default(), &row(true));
            let off = drawn(text, style, Plan::default(), &row(false));
            // The pill fills the row, whatever its text takes.
            for x in [EDGE as u32 + 8, 250] {
                assert_eq!(at(&on, x, 38), style.accent());
                assert_ne!(at(&on, x, 18), style.accent());
            }
            for y in [10, 30] {
                assert_ne!(at(&on, W - END as u32 - 18, y), at(&off, W - END as u32 - 18, y), "{style:?}");
            }
            // Never as large as the window's edge.
            assert_eq!(at(&on, 0, 30), style.tokens().surface);
        }
    }

    #[test]
    fn shares_are_as_long_as_they_are_large() {
        let lit = |mark: Mark| {
            let style = Style::default();
            let p = drawn("", style, Plan::default(), &|n| if n == 0 { Row { mark, ..Row::default() } } else { Row::default() });
            (0..W).filter(|&x| at(&p, x, 10) == style.accent()).count()
        };
        for mark in [Mark::Meter as fn(u8) -> Mark, Mark::Slider] {
            let lengths = [0, 25, 50, 80].map(|part| lit(mark(part)));
            assert!(lengths.is_sorted_by(|a, b| a < b), "{lengths:?}");
        }
        assert_eq!(lit(Mark::Meter(0)), 0);
        assert!(lit(Mark::Pages(2, 6)) > 0 && lit(Mark::Accents(Accent::Frost)) > 0);
    }
}
