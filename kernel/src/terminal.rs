//! WolfTerminal core (P5): a fixed-size character grid driven by a byte
//! stream, with the common subset of ECMA-48 / VT100 control functions a
//! shell and line-oriented programs use.
//!
//! Pure and allocation-free; rendering and input live elsewhere. The grid
//! keeps one Unicode scalar per cell, packed together with its colours and
//! attributes into four bytes. Invalid or cut-short UTF-8 becomes U+FFFD.
//! Each scalar occupies one cell; glyph availability is a renderer decision.
//! What a person sees as one character is one cell or two (ADR-0449): a
//! mark, a joiner or the next part of a conjunct joins the cell before it.
//! That becomes the precomposed letter where Unicode has one (e + U+0301 is
//! é), and otherwise names an entry of the terminal's table of clusters.
//! An East Asian wide or fullwidth character, and a cluster of several
//! letters, takes two cells: itself, then `WIDE_TAIL`; one that would start
//! in the last column wraps first. Writing over or erasing either half
//! blanks the other. Cells are in the order text is read; the renderer puts
//! a line in the order it is seen.
//!
//! Supported:
//! - C0: BS, HT, LF, VT, FF, CR, ESC (BEL and the rest are ignored).
//! - ESC: `7`/`8` save/restore cursor, `D` index, `M` reverse index,
//!   `E` next line, `c` full reset, `[` CSI. Anything else is dropped.
//! - CSI: `A B C D E F G H f d J K S T L M P @ X m r s u`, `?1h/l`
//!   (application cursor keys), `?25h/l`, and `6n`, which
//!   `take_asked` tells (ADR-0551).
//!   Up to `MAX_PARAMS` parameters, each clamped to `PARAM_MAX`;
//!   sequences with intermediates or unknown finals are consumed and
//!   ignored.
//!
//! With a [`Past`] the lines that leave the top of the grid are kept, and
//! `look_back` shows them (ADR-0550).
//!
//! Writing in the last column leaves the cursor there with a pending wrap,
//! as xterm does: the next printable character wraps first.

#[cfg(test)]
#[path = "unicode_width.rs"]
mod unicode_width;
#[cfg(not(test))]
use crate::unicode_width;
use wolfos_model::unicode_text;

/// The second cell of a wide character. Input never holds it: U+FFFF, a
/// noncharacter, is printed as U+FFFD.
pub const WIDE_TAIL: char = '\u{ffff}';

pub const MAX_PARAMS: usize = 8;
pub const PARAM_MAX: u16 = 9999;
pub const TAB_STOP: usize = 8;

pub const BOLD: u8 = 1;
pub const UNDERLINE: u8 = 2;
pub const INVERSE: u8 = 4;

pub const DEFAULT_FG: u8 = 7;
pub const DEFAULT_BG: u8 = 0;

/// Clusters that are more than one character: how many different ones a
/// terminal shows at once at most, and how many characters of each it keeps.
pub const CLUSTERS: usize = 512;
pub const CLUSTER: usize = unicode_text::CLUSTER;
/// What a cell with cluster 0 holds, beyond every scalar.
const FIRST_CLUSTER: u32 = 0x11_0000;

/// 21 bits for the Unicode scalar or the cluster, 4 + 4 for palette indices and 3
/// for attributes, all relative to a blank cell, which is zero: a large
/// grid of blanks takes no room in the kernel's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell(u32);

const SCALAR_MASK: u32 = 0x1f_ffff;
const FG_SHIFT: u32 = 21;
const BG_SHIFT: u32 = 25;
const ATTR_SHIFT: u32 = 29;
const BLANK_BITS: u32 = ' ' as u32 | (DEFAULT_FG as u32) << FG_SHIFT | (DEFAULT_BG as u32) << BG_SHIFT;

impl Cell {
    const fn new(ch: char, fg: u8, bg: u8, attrs: u8) -> Self {
        Self(((ch as u32) | ((fg as u32 & 15) << FG_SHIFT)
            | ((bg as u32 & 15) << BG_SHIFT) | ((attrs as u32 & 7) << ATTR_SHIFT)) ^ BLANK_BITS)
    }

    const fn bits(self) -> u32 {
        self.0 ^ BLANK_BITS
    }

    /// The actual decoded scalar, regardless of the available font. A
    /// cluster's characters are [`Terminal::cluster`]'s to tell.
    pub fn ch(self) -> char {
        char::from_u32(self.bits() & SCALAR_MASK).unwrap_or('\u{fffd}')
    }

    fn cluster(self) -> Option<usize> {
        (self.bits() & SCALAR_MASK).checked_sub(FIRST_CLUSTER).map(|n| n as usize).filter(|&n| n < CLUSTERS)
    }

    /// The same for a cell of the [`Past`], whose clusters have a table of
    /// their own.
    #[cfg(any(test, wolfos_desktop))]
    fn past_cluster(self) -> Option<usize> {
        (self.bits() & SCALAR_MASK).checked_sub(FIRST_CLUSTER + CLUSTERS as u32).map(|n| n as usize).filter(|&n| n < CLUSTERS)
    }

    fn with_cluster(self, n: usize) -> Self {
        Self(((self.bits() & !SCALAR_MASK) | (FIRST_CLUSTER + n as u32)) ^ BLANK_BITS)
    }

    pub const fn fg(self) -> u8 {
        ((self.bits() >> FG_SHIFT) & 15) as u8
    }

    pub const fn bg(self) -> u8 {
        ((self.bits() >> BG_SHIFT) & 15) as u8
    }

    pub const fn attrs(self) -> u8 {
        (self.bits() >> ATTR_SHIFT) as u8
    }

    fn with_char(self, ch: char) -> Self {
        Self(((self.bits() & !SCALAR_MASK) | ch as u32) ^ BLANK_BITS)
    }

    fn with_fg(self, fg: u8) -> Self {
        Self(((self.bits() & !(15 << FG_SHIFT)) | (u32::from(fg & 15) << FG_SHIFT)) ^ BLANK_BITS)
    }

    fn with_bg(self, bg: u8) -> Self {
        Self(((self.bits() & !(15 << BG_SHIFT)) | (u32::from(bg & 15) << BG_SHIFT)) ^ BLANK_BITS)
    }

    fn with_attrs(self, attrs: u8) -> Self {
        Self(((self.bits() & !(7 << ATTR_SHIFT)) | (u32::from(attrs & 7) << ATTR_SHIFT)) ^ BLANK_BITS)
    }
}

pub const BLANK: Cell = Cell::new(' ', DEFAULT_FG, DEFAULT_BG, 0);
const _: () = assert!(core::mem::size_of::<Cell>() == 4 && BLANK.0 == 0);

/// The characters of an entry of the table.
fn characters(entry: &[u32; CLUSTER]) -> impl Iterator<Item = char> {
    entry.iter().take_while(|&&ch| ch != 0).filter_map(|&ch| char::from_u32(ch))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Escape,
    /// After an escape intermediate: the final byte is dropped.
    EscapeIgnore,
    /// Inside a CSI sequence. `ignore` marks one that will be dropped.
    Csi {
        ignore: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    row: usize,
    col: usize,
    pen: Cell,
    pending_wrap: bool,
}

/// A set of a grid's rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rows([u64; Rows::MOST / 64]);

impl Rows {
    /// The most rows a grid has.
    pub const MOST: usize = 576;
    pub const NONE: Self = Self([0; Self::MOST / 64]);

    pub fn add(&mut self, row: usize) {
        self.0[row / 64] |= 1 << (row % 64);
    }

    #[cfg(test)]
    pub fn of(rows: &[usize]) -> Self {
        rows.iter().fold(Self::NONE, |mut all, &row| { all.add(row); all })
    }

    pub fn has(&self, row: usize) -> bool {
        self.0[row / 64] & 1 << (row % 64) != 0
    }

    fn set(&mut self, row: usize, on: bool) {
        self.0[row / 64] = self.0[row / 64] & !(1 << (row % 64)) | u64::from(on) << (row % 64);
    }

    /// Those of `from..=to` go up or down by `n`, as the rows do.
    fn shift(&mut self, from: usize, to: usize, n: usize, up: bool) {
        let before = *self;
        for row in from..=to {
            self.set(row, if up { row + n <= to && before.has(row + n) } else { row >= from + n && before.has(row - n) });
        }
    }

    /// The first and the last of them.
    #[cfg(any(test, wolfos_desktop, feature = "qemu-stdvga-desktop-terminal-smoke", feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"))]
    pub fn ends(&self) -> Option<(usize, usize)> {
        let first = self.0.iter().position(|&word| word != 0)?;
        let last = self.0.iter().rposition(|&word| word != 0)?;
        Some((first * 64 + self.0[first].trailing_zeros() as usize, last * 64 + 63 - self.0[last].leading_zeros() as usize))
    }
}

/// The characters and lines a terminal keeps of what left its grid.
#[cfg(any(test, wolfos_desktop))]
const PAST_CELLS: usize = 1 << 17;
#[cfg(any(test, wolfos_desktop))]
const PAST_LINES: usize = 4096;

/// The lines that left the top of a grid, the oldest of which make room for
/// new ones. Each takes as many cells as it has up to its last one that is not
/// blank. All zero while it is empty.
#[cfg(any(test, wolfos_desktop))]
pub struct Past {
    cells: [Cell; PAST_CELLS],
    /// Where each line begins, and how long it is.
    lines: [(u32, u32); PAST_LINES],
    /// The oldest line, and how many there are.
    first: usize,
    count: usize,
    /// Where the next cell goes, and how many are in use.
    next: usize,
    used: usize,
    clusters: [[u32; CLUSTER]; CLUSTERS],
    /// Where `wrap` lays the lines out.
    spare: [(u32, u32); PAST_LINES],
}

/// On where a kept line begins: it goes on in the next one.
#[cfg(any(test, wolfos_desktop))]
const GOES_ON: u32 = 1 << 31;

#[cfg(any(test, wolfos_desktop))]
impl Past {
    #[cfg(wolfos_desktop)]
    pub const NONE: Self = Self {
        cells: [BLANK; PAST_CELLS], lines: [(0, 0); PAST_LINES], first: 0, count: 0, next: 0, used: 0, clusters: [[0; CLUSTER]; CLUSTERS], spare: [(0, 0); PAST_LINES],
    };

    /// Forget all of it: the next person may not read it.
    fn clear(&mut self) {
        self.cells.fill(BLANK);
        self.clusters.fill([0; CLUSTER]);
        core::hint::black_box(&self.cells);
        (self.first, self.count, self.next, self.used) = (0, 0, 0, 0);
    }

    fn drop_oldest(&mut self) {
        self.used -= self.lines[self.first].1 as usize;
        self.first = (self.first + 1) % PAST_LINES;
        self.count -= 1;
    }

    /// Keep `line`, whose cells name clusters of the terminal's table. If it
    /// `goes_on` in the next one its last blanks are part of the text.
    fn keep(&mut self, line: &[Cell], goes_on: bool, clusters: &[[u32; CLUSTER]]) {
        let len = if goes_on { line.len() } else { line.iter().rposition(|&cell| cell != BLANK).map_or(0, |last| last + 1) };
        while self.count == PAST_LINES || self.used + len > PAST_CELLS {
            self.drop_oldest();
        }
        self.lines[(self.first + self.count) % PAST_LINES] = (self.next as u32 | if goes_on { GOES_ON } else { 0 }, len as u32);
        for &cell in &line[..len] {
            self.cells[self.next] = match cell.cluster().and_then(|n| clusters.get(n)) {
                None => cell,
                Some(entry) => match self.name(entry) {
                    Some(n) => cell.with_cluster(CLUSTERS + n),
                    // Its first letter, where there are too many.
                    None => cell.with_char(characters(entry).next().unwrap_or(' ')),
                },
            };
            self.next = (self.next + 1) % PAST_CELLS;
            self.used += 1;
        }
        self.count += 1;
    }

    fn name(&mut self, entry: &[u32; CLUSTER]) -> Option<usize> {
        let empty = [0; CLUSTER];
        if let Some(n) = self.clusters.iter().position(|had| had == entry || *had == empty) {
            self.clusters[n] = *entry;
            return Some(n);
        }
        // Those that no line has any more make room.
        let mut there = [0u64; CLUSTERS.div_ceil(64)];
        for back in 0..self.used {
            if let Some(n) = self.cells[(self.next + PAST_CELLS - 1 - back) % PAST_CELLS].past_cluster() {
                there[n / 64] |= 1 << (n % 64);
            }
        }
        for (_, had) in self.clusters.iter_mut().enumerate().filter(|(n, _)| there[n / 64] & 1 << (n % 64) == 0) {
            *had = empty;
        }
        let n = self.clusters.iter().position(|had| *had == empty)?;
        self.clusters[n] = *entry;
        Some(n)
    }

    /// The cell at `col` of the line `back` lines before the grid, from 1.
    fn cell(&self, back: usize, col: usize) -> Cell {
        let (start, len) = self.lines[(self.first + self.count - back) % PAST_LINES];
        if col < len as usize { self.cells[((start & !GOES_ON) as usize + col) % PAST_CELLS] } else { BLANK }
    }

    /// Whether the line `back` lines before the grid goes on in the next, and
    /// how long it is.
    fn goes_on(&self, back: usize) -> Option<usize> {
        let (start, len) = self.lines[(self.first + self.count - back) % PAST_LINES];
        (start & GOES_ON != 0).then_some(len as usize)
    }

    /// Lay the lines out for a grid of `cols` columns (ADR-0621). The cells of
    /// one that goes on lie next to those it goes on with, so that only where
    /// each begins changes. The oldest make room if there are too many.
    fn wrap(&mut self, cols: usize) {
        let mut made = 0;
        let mut end = self.count;
        while end != 0 && made < PAST_LINES {
            // The newest that is left, from where it began.
            let at = |n: usize| self.lines[(self.first + n) % PAST_LINES];
            let begin = (0..end - 1).rev().find(|&n| at(n).0 & GOES_ON == 0).map_or(0, |n| n + 1);
            let start = (at(begin).0 & !GOES_ON) as usize;
            let len = (begin..end).map(|n| at(n).1 as usize).sum::<usize>();
            // Its end may be in the grid.
            let on = at(end - 1).0 & GOES_ON;
            let row = |from: usize| match len - from {
                left if left <= cols => left,
                // Both halves of a wide letter stay together.
                _ if self.cells[(start + from + cols) % PAST_CELLS].ch() == WIDE_TAIL => cols - 1,
                _ => cols,
            };
            let (mut rows, mut from) = (1, row(0));
            while from < len {
                (rows, from) = (rows + 1, from + row(from));
            }
            from = 0;
            for n in (0..rows).rev() {
                let own = row(from);
                if let Some(to) = self.spare.get_mut(made + n) {
                    let on = if n == 0 { on } else { GOES_ON };
                    *to = (((start + from) % PAST_CELLS) as u32 | on, own as u32);
                }
                from += own;
            }
            (made, end) = (made + rows, begin);
        }
        let made = made.min(PAST_LINES);
        for (to, from) in self.lines.iter_mut().zip(self.spare[..made].iter().rev()) {
            *to = *from;
        }
        self.used = self.lines[..made].iter().map(|line| line.1 as usize).sum();
        (self.first, self.count) = (0, made);
    }
}

/// Letters a person chose with the mouse (ADR-0553). A place is a line, counted
/// from the first that was ever kept, and a column.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Chosen {
    /// Where it began.
    from: (usize, usize),
    /// The first and the last cell, once there are any.
    cells: Option<((usize, usize), (usize, usize))>,
}

/// Where a cursor is while a grid is laid out anew: its row and column before
/// that, its cell in the text and how far behind the line's end, and its row
/// and column then.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy)]
struct Place {
    old: usize,
    col: usize,
    at: usize,
    beyond: usize,
    now: (usize, usize),
}

/// A grid's text, cell after cell, row by row for another number of columns.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone)]
struct Flow {
    /// How long each old row is, which of them go on, and how many there are.
    lens: [u16; Rows::MOST],
    wrapped: Rows,
    used: usize,
    cols: usize,
    /// The first old row of the line, and the one behind its last, while it is laid out.
    rows: (usize, usize),
    /// Its next cell, and how many it has left.
    from: usize,
    left: Option<usize>,
}

#[cfg(any(test, wolfos_desktop))]
impl Flow {
    /// The next row: its first cell, its length, and whether it goes on.
    fn next(&mut self, cells: &[Cell]) -> Option<(usize, usize, bool)> {
        let left = match self.left.take() {
            Some(left) => left,
            None => {
                let first = self.rows.1;
                if first == self.used {
                    return None;
                }
                let last = (first..self.used - 1).find(|&row| !self.wrapped.has(row)).unwrap_or(self.used - 1);
                self.rows = (first, last + 1);
                self.lens[first..=last].iter().map(|&len| usize::from(len)).sum()
            }
        };
        let from = self.from;
        let len = match left <= self.cols {
            true => left,
            // Both halves of a wide letter stay together.
            false => self.cols - usize::from(cells.get(from + self.cols).is_some_and(|cell| cell.ch() == WIDE_TAIL)),
        }.min(cells.len() - from);
        self.from += len;
        self.left = (len < left).then(|| left - len);
        Some((from, len, len < left))
    }
}

/// Where to look for a word: from what is chosen on, or beyond it.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seek {
    /// The same or an older one.
    Here,
    Older,
    Newer,
}

/// A letter as a word is looked for: small, and with all four Turkish i alike.
#[cfg(any(test, wolfos_desktop))]
fn alike(ch: char) -> char {
    match ch {
        '\u{131}' | '\u{130}' => 'i',
        ch => ch.to_lowercase().next().unwrap_or(ch),
    }
}

/// `NAMES` is how many different clusters of several characters it shows at
/// once, at most [`CLUSTERS`].
pub struct Terminal<const COLS: usize, const ROWS: usize, const NAMES: usize = CLUSTERS> {
    cells: [[Cell; COLS]; ROWS],
    /// The grid in use: at most `COLS` x `ROWS`, changed by `resize`.
    cols: usize,
    rows: usize,
    cursor: Cursor,
    saved: Cursor,
    /// Scroll region, inclusive.
    top: usize,
    bottom: usize,
    /// The rows that go on in the next one, and those of them whose last cell
    /// is no text: a wide letter had no room there.
    wrapped: Rows,
    short: Rows,
    cursor_visible: bool,
    /// DECCKM: cursor keys send `ESC O` instead of `ESC [`.
    application_cursor: bool,
    /// The cursor's place was asked for.
    asked: bool,
    state: State,
    params: [u16; MAX_PARAMS],
    count: usize,
    private: bool,
    /// UTF-8 continuation bytes still expected.
    utf8_left: u8,
    /// The code point so far, and its sequence length less one.
    utf8_value: u32,
    utf8_len: u8,
    /// One bit per row that changed since `take_dirty`.
    dirty: Rows,
    /// The clusters cells name: their characters, zero after the last.
    clusters: [[u32; CLUSTER]; NAMES],
    /// How many of them were used, from the first.
    named: usize,
    /// The lines that left the top, if they are kept.
    #[cfg(any(test, wolfos_desktop))]
    past: Option<&'static mut Past>,
    /// How many of those are shown above the grid's first lines.
    #[cfg(any(test, wolfos_desktop))]
    back: usize,
    /// How many were ever kept.
    #[cfg(any(test, wolfos_desktop))]
    left: usize,
    #[cfg(any(test, wolfos_desktop))]
    chosen: Chosen,
}

/// The ISO-8859-9 (Latin-5) byte for a printable code point: ASCII, and
/// Latin-1 with Ğ İ Ş ğ ı ş in place of Ð Ý Þ ð ý þ.
pub fn latin5(code_point: u32) -> Option<u8> {
    match code_point {
        0x20..=0x7e => Some(code_point as u8),
        0x11e => Some(0xd0),
        0x130 => Some(0xdd),
        0x15e => Some(0xde),
        0x11f => Some(0xf0),
        0x131 => Some(0xfd),
        0x15f => Some(0xfe),
        0xd0 | 0xdd | 0xde | 0xf0 | 0xfd | 0xfe => None,
        0xa0..=0xff => Some(code_point as u8),
        _ => None,
    }
}

impl<const COLS: usize, const ROWS: usize, const NAMES: usize> Default for Terminal<COLS, ROWS, NAMES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const COLS: usize, const ROWS: usize, const NAMES: usize> Terminal<COLS, ROWS, NAMES> {
    const VALID: () = assert!(COLS >= 2 && COLS <= 2048 && ROWS >= 2 && ROWS <= Rows::MOST && NAMES <= CLUSTERS);

    pub const fn new() -> Self {
        let () = Self::VALID;
        let cursor = Cursor {
            row: 0,
            col: 0,
            pen: BLANK,
            pending_wrap: false,
        };
        Self {
            cells: [[BLANK; COLS]; ROWS],
            cols: COLS,
            rows: ROWS,
            cursor,
            saved: cursor,
            top: 0,
            bottom: ROWS - 1,
            wrapped: Rows::NONE,
            short: Rows::NONE,
            cursor_visible: true,
            application_cursor: false,
            asked: false,
            state: State::Ground,
            params: [0; MAX_PARAMS],
            count: 0,
            private: false,
            utf8_left: 0,
            utf8_value: 0,
            utf8_len: 0,
            dirty: Self::all_rows(ROWS),
            clusters: [[0; CLUSTER]; NAMES],
            named: 0,
            #[cfg(any(test, wolfos_desktop))]
            past: None,
            #[cfg(any(test, wolfos_desktop))]
            back: 0,
            #[cfg(any(test, wolfos_desktop))]
            left: 0,
            #[cfg(any(test, wolfos_desktop))]
            chosen: Chosen { from: (0, 0), cells: None },
        }
    }

    const fn all_rows(rows: usize) -> Rows {
        let mut all = Rows::NONE;
        let mut row = 0;
        while row < rows {
            all.0[row / 64] |= 1 << (row % 64);
            row += 1;
        }
        all
    }

    /// A new terminal in place: a large grid would not fit on the stack.
    #[cfg(any(test, wolfos_desktop))]
    pub fn place(slot: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        let () = Self::VALID;
        // Taken apart, so that a field added later can't be forgotten here.
        let Terminal::<2, 2> {
            cells: _, cols: _, rows: _, top: _, bottom: _, wrapped: _, short: _, dirty: _, clusters: _, named: _, past: _, back: _, left: _, chosen: _,
            cursor, saved, cursor_visible, application_cursor, asked, state, params, count, private,
            utf8_left, utf8_value, utf8_len,
        } = Terminal::<2, 2>::new();
        let p = slot.as_mut_ptr();
        // SAFETY: `p` is valid for writes and each field is written once;
        // a zero cell is `BLANK`. All fields are then initialised.
        unsafe {
            (&raw mut (*p).cells).write_bytes(0, 1);
            (&raw mut (*p).clusters).write_bytes(0, 1);
            (&raw mut (*p).named).write(0);
            (&raw mut (*p).past).write(None);
            (&raw mut (*p).back).write(0);
            (&raw mut (*p).left).write(0);
            (&raw mut (*p).chosen).write(Chosen::default());
            (&raw mut (*p).cols).write(COLS);
            (&raw mut (*p).rows).write(ROWS);
            (&raw mut (*p).top).write(0);
            (&raw mut (*p).bottom).write(ROWS - 1);
            (&raw mut (*p).wrapped).write(Rows::NONE);
            (&raw mut (*p).short).write(Rows::NONE);
            (&raw mut (*p).dirty).write(Self::all_rows(ROWS));
            (&raw mut (*p).cursor).write(cursor);
            (&raw mut (*p).saved).write(saved);
            (&raw mut (*p).cursor_visible).write(cursor_visible);
            (&raw mut (*p).application_cursor).write(application_cursor);
            (&raw mut (*p).asked).write(asked);
            (&raw mut (*p).state).write(state);
            (&raw mut (*p).params).write(params);
            (&raw mut (*p).count).write(count);
            (&raw mut (*p).private).write(private);
            (&raw mut (*p).utf8_left).write(utf8_left);
            (&raw mut (*p).utf8_value).write(utf8_value);
            (&raw mut (*p).utf8_len).write(utf8_len);
            slot.assume_init_mut()
        }
    }

    /// RIS (`ESC c`): everything as `new` leaves it, in place, keeping the
    /// grid in use. In place, because a whole new terminal would be built
    /// on the stack first, and the desktop's is tens of KiB.
    pub fn reset(&mut self) {
        let (cols, rows) = (self.cols, self.rows);
        // Everything outside the grid is blank already.
        for line in &mut self.cells[..rows] {
            line[..cols].fill(BLANK);
        }
        self.named = 0;
        (self.wrapped, self.short) = (Rows::NONE, Rows::NONE);
        #[cfg(any(test, wolfos_desktop))]
        self.forget();
        let cursor = Cursor {
            row: 0,
            col: 0,
            pen: BLANK,
            pending_wrap: false,
        };
        self.cursor = cursor;
        self.saved = cursor;
        (self.top, self.bottom) = (0, rows - 1);
        self.cursor_visible = true;
        self.application_cursor = false;
        self.asked = false;
        self.state = State::Ground;
        self.params = [0; MAX_PARAMS];
        self.count = 0;
        self.private = false;
        self.utf8_left = 0;
        self.utf8_value = 0;
        self.utf8_len = 0;
        self.dirty = Self::all_rows(rows);
    }

    /// A program that may have changed how the terminal writes is gone: as at
    /// the start, but for what is shown, and the cursor at a line's beginning.
    #[cfg(any(test, wolfos_desktop))]
    pub fn calm(&mut self) {
        self.state = State::Ground;
        self.utf8_left = 0;
        (self.cursor.pen, self.saved.pen) = (BLANK, BLANK);
        (self.top, self.bottom) = (0, self.rows - 1);
        (self.application_cursor, self.asked) = (false, false);
        if !self.cursor_visible {
            self.cursor_visible = true;
            self.touch(self.cursor.row);
        }
        if self.cursor.col != 0 {
            self.cursor.col = 0;
            self.line_feed();
        }
    }

    /// Whether a program asked where the cursor is (`CSI 6 n`), told once.
    #[cfg(any(test, wolfos_desktop))]
    pub fn take_asked(&mut self) -> bool {
        core::mem::take(&mut self.asked)
    }

    /// Whether the next letter goes to the next line.
    #[cfg(any(test, wolfos_desktop))]
    pub fn wraps_next(&self) -> bool {
        self.cursor.pending_wrap
    }

    /// Columns and rows in use.
    pub fn size(&self) -> (usize, usize) {
        (self.cols, self.rows)
    }

    /// Use a `cols` x `rows` grid, at least 2 x 2 and at most the
    /// terminal's capacity; false (and nothing changed) otherwise. A line
    /// that went on in the next row is laid out anew for the columns there
    /// are, the kept ones too (ADR-0621). Rows above the cursor's leave at
    /// the top as far as it takes to have the cursor's in view. The rest is
    /// blank, the scroll region becomes the whole grid and every row is
    /// redrawn.
    #[cfg(any(test, wolfos_desktop))]
    pub fn resize(&mut self, cols: usize, rows: usize) -> bool {
        if !(2..=COLS).contains(&cols) || !(2..=ROWS).contains(&rows) {
            return false;
        }
        if cols != self.cols && let Some(past) = &mut self.past {
            past.wrap(cols);
        }
        // The text without what is blank behind its lines, against the end of
        // the cells: laid out from the start it never reaches what is left.
        let all = COLS * ROWS;
        let is_text = |line: &[Cell; COLS]| line[..self.cols].iter().any(|&cell| cell != BLANK);
        let used = self.cells[..self.rows].iter().rposition(is_text).map_or(0, |row| row + 1).max(self.cursor.row + 1);
        let mut flow = Flow { lens: [0; Rows::MOST], wrapped: self.wrapped, used, cols, rows: (0, 0), from: all, left: None };
        let mut places = [self.cursor, self.saved].map(|cursor| Place { old: cursor.row, col: cursor.col + usize::from(cursor.pending_wrap), at: 0, beyond: 0, now: (0, 0) });
        for row in (0..used).rev() {
            let line = &self.cells[row][..self.cols];
            let len = if self.wrapped.has(row) && row + 1 < used { self.cols - usize::from(self.short.has(row)) } else {
                // Colour behind the text makes no further row.
                let text = line.iter().rposition(|cell| cell.ch() != ' ').map_or(0, |last| last + 1);
                line.iter().rposition(|&cell| cell != BLANK).map_or(0, |last| last + 1).min(text.max(1).next_multiple_of(cols))
            };
            flow.lens[row] = len as u16;
            flow.from -= len;
            self.cells.as_flattened_mut().copy_within(row * COLS..row * COLS + len, flow.from);
            for place in places.iter_mut().filter(|place| place.old == row) {
                (place.at, place.beyond) = (flow.from + place.col.min(len), place.col.saturating_sub(len));
            }
        }
        // Where the cursors are then, and so what leaves at the top.
        let start = flow.from;
        let mut look = flow.clone();
        let mut row = 0;
        while let Some((from, len, on)) = look.next(self.cells.as_flattened()) {
            for place in places.iter_mut().filter(|place| (look.rows.0..look.rows.1).contains(&place.old)) {
                if (from..from + len).contains(&place.at) || (!on && place.at == from + len) {
                    place.now = (row, place.at - from + place.beyond);
                }
            }
            row += 1;
        }
        let gone = (places[0].now.0 + 1).saturating_sub(rows);
        // Rows below the cursor's may have no room.
        let mut look = flow.clone();
        let end = (0..gone + rows).map_while(|_| look.next(self.cells.as_flattened())).last().map_or(start, |(from, len, _)| from + len);
        self.cells.as_flattened_mut().copy_within(start..end, all - (end - start));
        flow.from = all - (end - start);
        (self.wrapped, self.short) = (Rows::NONE, Rows::NONE);
        let mut made = 0;
        while made < gone + rows && let Some((from, len, on)) = flow.next(self.cells.as_flattened()) {
            if let Some(to) = made.checked_sub(gone) {
                self.cells.as_flattened_mut().copy_within(from..from + len, to * COLS);
                self.cells[to][len..].fill(BLANK);
                self.wrapped.set(to, on && to + 1 < rows);
                self.short.set(to, len < cols);
            } else if let Some(past) = &mut self.past {
                past.keep(&self.cells.as_flattened()[from..from + len], on, &self.clusters);
            }
            made += 1;
        }
        self.cells[made - gone..].fill([BLANK; COLS]);
        (self.back, self.left) = (0, self.past.as_ref().map_or(0, |past| past.count));
        self.chosen = Chosen::default();
        (self.cols, self.rows) = (cols, rows);
        (self.top, self.bottom) = (0, rows - 1);
        for (cursor, Place { now: (row, col), .. }) in [&mut self.cursor, &mut self.saved].into_iter().zip(places) {
            (cursor.row, cursor.col) = (row.saturating_sub(gone).min(rows - 1), col.min(cols - 1));
            cursor.pending_wrap = col >= cols;
        }
        self.dirty = Self::all_rows(rows);
        true
    }

    /// What is shown at a place: of the grid, or of what left it.
    pub fn cell(&self, row: usize, col: usize) -> Cell {
        #[cfg(any(test, wolfos_desktop))]
        if let (Some(past), 1..) = (&self.past, self.back) {
            return if row < self.back { past.cell(self.back - row, col) } else { self.cells[row - self.back][col] };
        }
        self.cells[row][col]
    }

    /// Keep the lines that leave the top from now on in `past`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn keep_in(&mut self, past: &'static mut Past) {
        past.clear();
        (self.past, self.back) = (Some(past), 0);
        (self.left, self.chosen) = (0, Chosen::default());
    }

    /// Let go of the lines that left the top.
    #[cfg(any(test, wolfos_desktop))]
    fn forget(&mut self) {
        if let Some(past) = &mut self.past {
            past.clear();
        }
        (self.left, self.chosen) = (0, Chosen::default());
        if core::mem::take(&mut self.back) != 0 {
            self.dirty = Self::all_rows(self.rows);
        }
    }

    /// The first `rows` lines of the grid are about to leave it.
    #[cfg(any(test, wolfos_desktop))]
    fn keep(&mut self, rows: usize) {
        let Some(past) = &mut self.past else { return };
        for (row, line) in self.cells[..rows].iter().enumerate() {
            let on = self.wrapped.has(row);
            past.keep(&line[..self.cols - usize::from(on && self.short.has(row))], on, &self.clusters);
        }
        self.left += rows;
        if self.back != 0 {
            // Who reads an old line goes on reading it, while there is one.
            self.back = (self.back + rows).min(past.count);
        }
    }

    /// Show so many older lines, or newer ones for less than none. Whether
    /// that changed anything.
    #[cfg(any(test, wolfos_desktop))]
    pub fn look_back(&mut self, lines: isize) -> bool {
        let most = self.past.as_ref().map_or(0, |past| past.count);
        let back = self.back.saturating_add_signed(lines).min(most);
        if back == self.back {
            return false;
        }
        self.back = back;
        self.dirty = Self::all_rows(self.rows);
        true
    }

    /// How many older lines are shown, and how many there are.
    #[cfg(any(test, wolfos_desktop))]
    pub fn back(&self) -> (usize, usize) {
        (self.back, self.past.as_ref().map_or(0, |past| past.count))
    }

    /// Choose from the cell at a place that is shown; or up to it with `on`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn choose(&mut self, row: usize, col: usize, on: bool) {
        let here = (self.line(row), col.min(self.cols - 1));
        if on {
            let from = self.chosen.from;
            self.set_chosen(Some((from.min(here), from.max(here))));
        } else {
            self.set_chosen(None);
            self.chosen.from = here;
        }
    }

    /// Choose what is there between two blanks.
    #[cfg(any(test, wolfos_desktop))]
    pub fn choose_word(&mut self, row: usize, col: usize) {
        let is_blank = |col: &usize| matches!(self.cell(row, *col).ch(), ' ');
        if col >= self.cols || is_blank(&col) {
            return;
        }
        let first = (0..col).rev().find(is_blank).map_or(0, |blank| blank + 1);
        let last = (col..self.cols).find(is_blank).unwrap_or(self.cols) - 1;
        let line = self.line(row);
        self.set_chosen(Some(((line, first), (line, last))));
    }

    /// Choose nothing; whether anything was.
    #[cfg(any(test, wolfos_desktop))]
    pub fn choose_none(&mut self) -> bool {
        let was = self.chosen.cells.is_some();
        self.set_chosen(None);
        was
    }

    #[cfg(any(test, wolfos_desktop))]
    fn line(&self, row: usize) -> usize {
        self.left + row.min(self.rows - 1) - self.back
    }

    #[cfg(any(test, wolfos_desktop))]
    fn set_chosen(&mut self, cells: Option<((usize, usize), (usize, usize))>) {
        let before = self.chosen.cells;
        for ((first, _), (last, _)) in [before, cells].into_iter().flatten().filter(|_| before != cells) {
            for row in 0..self.rows {
                if (first..=last).contains(&self.line(row)) {
                    self.touch(row);
                }
            }
        }
        self.chosen.cells = cells;
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn has_chosen(&self) -> bool {
        self.chosen.cells.is_some()
    }

    /// Whether the cell at a place that is shown is chosen.
    #[cfg(any(test, wolfos_desktop))]
    pub fn is_chosen(&self, row: usize, col: usize) -> bool {
        self.chosen.cells.is_some_and(|(first, last)| (first..=last).contains(&(self.line(row), col)))
    }

    /// The chosen text, a character at a time; false if nothing is chosen. A line
    /// that went on in the next row is one line, and blanks at a line's end are
    /// left out.
    #[cfg(any(test, wolfos_desktop))]
    pub fn chosen_text(&self, put: &mut dyn FnMut(char)) -> bool {
        let Some((first, last)) = self.chosen.cells else { return false };
        let mut all = ['\0'; CLUSTER];
        for line in first.0.max(self.oldest())..=last.0 {
            let cell = |col: usize| self.at(line, col);
            let from = if line == first.0 { first.1 } else { 0 };
            let to = if line == last.0 { last.1 + 1 } else { self.cols };
            let blank = |col: &usize| cell(*col).ch() == ' ';
            // One that goes on has no blanks behind it.
            let on = self.goes_on(line);
            let end = match on {
                Some(len) if line != last.0 => len.max(from),
                _ => (from..to).rev().find(|col| !blank(col)).map_or(from, |col| col + 1),
            };
            for cell in (from..end).map(cell).filter(|cell| cell.ch() != WIDE_TAIL || self.is_cluster(*cell)) {
                let count = self.cluster(cell, &mut all);
                all[..count].iter().for_each(|&ch| put(ch));
            }
            if line != last.0 && on.is_none() {
                put('\n');
            }
        }
        true
    }

    /// Whether a line goes on in the next, and how long it is.
    #[cfg(any(test, wolfos_desktop))]
    fn goes_on(&self, line: usize) -> Option<usize> {
        match line.checked_sub(self.left) {
            Some(row) => (row < self.rows && self.wrapped.has(row)).then(|| self.cols - usize::from(self.short.has(row))),
            None => self.past.as_ref()?.goes_on(self.left - line),
        }
    }

    /// The first line that is still kept.
    #[cfg(any(test, wolfos_desktop))]
    fn oldest(&self) -> usize {
        self.left - self.past.as_ref().map_or(0, |past| past.count)
    }

    /// The cell of a line that is kept or in the grid.
    #[cfg(any(test, wolfos_desktop))]
    fn at(&self, line: usize, col: usize) -> Cell {
        match line.checked_sub(self.left) {
            Some(row) if row < self.rows => self.cells[row][col],
            Some(_) => BLANK,
            None => self.past.as_ref().map_or(BLANK, |past| past.cell(self.left - line, col)),
        }
    }

    /// The column of the last cell of `word`, if it is in this line from `col` on.
    #[cfg(any(test, wolfos_desktop))]
    fn is_word(&self, line: usize, col: usize, word: &[char]) -> Option<usize> {
        let mut all = ['\0'; CLUSTER];
        let mut letters = (col..self.cols).filter_map(|col| {
            let cell = self.at(line, col);
            // The second half of a wide letter is no letter.
            let is_one = cell.ch() != WIDE_TAIL || self.is_cluster(cell);
            is_one.then(|| {
                self.cluster(cell, &mut all);
                (col, alike(all[0]))
            })
        });
        // A line does not begin in the middle of a letter.
        let mut last = letters.next().filter(|&(at, ch)| at == col && ch == alike(word[0]))?.0;
        for &wanted in &word[1..] {
            last = letters.next().filter(|&(_, ch)| ch == alike(wanted))?.0;
        }
        Some(last)
    }

    /// Choose the place where a word is, and show it: which one it is, from the
    /// newest on, and how many there are. After the oldest comes the newest again.
    #[cfg(any(test, wolfos_desktop))]
    pub fn find(&mut self, word: &[char], look: Seek) -> (usize, usize) {
        let now = self.chosen.cells.map(|(first, _)| first);
        self.set_chosen(None);
        if word.is_empty() {
            return (0, 0);
        }
        type Place = ((usize, usize), (usize, usize));
        let (mut newest, mut oldest): (Option<Place>, Option<Place>) = (None, None);
        // The nearest one that is newer than now, and the first that is older.
        let (mut newer, mut older): (Option<(usize, Place)>, Option<(usize, Place)>) = (None, None);
        let mut count = 0;
        for line in (self.oldest()..self.left + self.rows).rev() {
            for col in (0..self.cols).rev() {
                let Some(last) = self.is_word(line, col, word) else { continue };
                let place = ((line, col), (line, last));
                count += 1;
                newest = newest.or(Some(place));
                oldest = Some(place);
                let beyond = now.is_none_or(|now| place.0 < now || look == Seek::Here && place.0 == now);
                if !beyond && Some(place.0) != now {
                    newer = Some((count, place));
                } else if beyond && older.is_none() {
                    older = Some((count, place));
                }
            }
        }
        let found = match look {
            Seek::Here | Seek::Older => older.or(newest.map(|place| (1, place))),
            Seek::Newer => newer.or(oldest.map(|place| (count, place))),
        };
        let Some((number, place)) = found else { return (0, 0) };
        let (line, top) = (place.0.0, self.left - self.back);
        if !(top..top + self.rows).contains(&line) {
            let back = (self.left + self.rows / 2).saturating_sub(line);
            self.look_back(back as isize - self.back as isize);
        }
        self.set_chosen(Some(place));
        (number, count)
    }

    /// Lossy legacy Latin-5 projection for existing ASCII/Latin-5 fixtures.
    /// Inspect `cell().ch()` to test the actual Unicode grid.
    #[cfg(test)]
    pub fn row_text(&self, row: usize) -> [u8; COLS] {
        let mut text = [0u8; COLS];
        for (col, out) in text.iter_mut().enumerate() {
            *out = latin5(self.cell(row, col).ch() as u32).unwrap_or(b'?');
        }
        text
    }

    /// What tells a row's content from another's: whether anything is in it,
    /// and a number. None where it has characters kept elsewhere.
    #[cfg(any(test, wolfos_desktop))]
    pub fn mark_of(&self, row: usize) -> Option<(bool, u64)> {
        let cells = &self.cells[row][..self.cols];
        if cells.iter().any(|cell| cell.cluster().is_some()) {
            return None;
        }
        // No two of the same length have the same one but by rare chance: it is
        // multiplied by an odd number and turned, both of which can be undone.
        let print = cells.iter().fold(0u64, |print, cell| (print ^ u64::from(cell.0)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29));
        Some((cells.iter().any(|cell| cell.0 != 0), print))
    }

    /// Say whether a row has to be drawn again.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_dirty(&mut self, row: usize, dirty: bool) {
        self.dirty.set(row, dirty);
    }

    /// Row and column of the cursor.
    pub fn cursor(&self) -> (usize, usize) {
        (self.cursor.row, self.cursor.col)
    }

    pub fn cursor_visible(&self) -> bool {
        #[cfg(any(test, wolfos_desktop))]
        if self.back != 0 {
            return false;
        }
        self.cursor_visible
    }

    /// Whether the program asked for application cursor keys (`CSI ? 1 h`).
    #[cfg(any(
        test,
        feature = "ps2-desktop-terminal-smoke",
        feature = "qemu-stdvga-desktop-terminal-smoke",
        feature = "usb-desktop-terminal-smoke",
        wolfos_desktop,
    ))]
    pub fn application_cursor(&self) -> bool {
        self.application_cursor
    }

    /// Rows changed since the last call, one bit per row.
    pub fn take_dirty(&mut self) -> Rows {
        #[cfg(any(test, wolfos_desktop))]
        if self.back != 0 && self.dirty != Rows::NONE {
            // They are shown further down.
            self.dirty = Self::all_rows(self.rows);
        }
        core::mem::take(&mut self.dirty)
    }

    fn touch(&mut self, row: usize) {
        self.dirty.add(row);
    }

    fn touch_rows(&mut self, from: usize, to: usize) {
        for row in from..=to {
            self.touch(row);
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.byte(byte);
        }
    }

    fn byte(&mut self, byte: u8) {
        // A C0 control acts anywhere, also inside a sequence (ECMA-48 5.6),
        // except that CAN and SUB cancel the sequence and ESC restarts it.
        if byte < 0x20 || byte == 0x7f {
            self.abandon_code_point();
            match byte {
                0x18 | 0x1a => self.state = State::Ground,
                0x1b => {
                    self.state = State::Escape;
                    self.count = 0;
                    self.params = [0; MAX_PARAMS];
                    self.private = false;
                }
                _ => self.control(byte),
            }
            return;
        }
        match self.state {
            State::Ground => self.ground(byte),
            State::Escape => self.escape(byte),
            State::EscapeIgnore => {
                if !(0x20..=0x2f).contains(&byte) {
                    self.state = State::Ground;
                }
            }
            State::Csi { ignore } => self.csi(byte, ignore),
        }
    }

    fn ground(&mut self, byte: u8) {
        if byte < 0x80 {
            self.abandon_code_point();
            return self.print(char::from(byte));
        }
        match byte {
            0x80..=0xbf if self.utf8_left > 0 => {
                self.utf8_value = self.utf8_value << 6 | u32::from(byte & 0x3f);
                self.utf8_left -= 1;
                if self.utf8_left == 0 {
                    // Overlong forms are not the character they spell.
                    const MIN: [u32; 4] = [0, 0x80, 0x800, 0x1_0000];
                    let value = self.utf8_value;
                    let ch = if value < MIN[usize::from(self.utf8_len)] {
                        None
                    } else {
                        char::from_u32(value)
                    };
                    self.print(ch.unwrap_or('\u{fffd}'));
                }
            }
            0xc2..=0xdf => self.start_code_point(1, byte & 0x1f),
            0xe0..=0xef => self.start_code_point(2, byte & 0x0f),
            0xf0..=0xf4 => self.start_code_point(3, byte & 0x07),
            // A stray continuation byte or one never valid in UTF-8.
            _ => {
                self.abandon_code_point();
                self.print('\u{fffd}');
            }
        }
    }

    fn start_code_point(&mut self, continuation: u8, bits: u8) {
        self.abandon_code_point();
        self.utf8_left = continuation;
        self.utf8_len = continuation;
        self.utf8_value = u32::from(bits);
    }

    /// A code point cut short still takes its one cell.
    fn abandon_code_point(&mut self) {
        if self.utf8_left > 0 {
            self.utf8_left = 0;
            self.print('\u{fffd}');
        }
    }

    fn print(&mut self, ch: char) {
        let ch = if ch == WIDE_TAIL { '\u{fffd}' } else { ch };
        if unicode_text::may_join(ch) && self.join(ch) {
            return;
        }
        let width = unicode_text::width(ch);
        if width == 0 {
            // A mark with nothing before it, or one that shows nothing.
            return;
        }
        if self.cursor.pending_wrap {
            self.go_on(false);
        }
        // Every grid has two columns or more.
        let wide = width == 2;
        if wide && self.cursor.col + 1 == self.cols {
            // No room for both halves: blank the last column and wrap.
            let Cursor { row, col, pen, .. } = self.cursor;
            self.unpair(row, col);
            self.cells[row][col] = pen.with_char(' ');
            self.touch(row);
            self.go_on(true);
        }
        let Cursor { row, col, pen, .. } = self.cursor;
        self.unpair(row, col);
        self.cells[row][col] = pen.with_char(ch);
        let used = if wide {
            self.unpair(row, col + 1);
            self.cells[row][col + 1] = pen.with_char(WIDE_TAIL);
            2
        } else {
            1
        };
        self.touch(row);
        if col + used < self.cols {
            self.cursor.col += used;
        } else {
            self.cursor.col = self.cols - 1;
            self.cursor.pending_wrap = true;
        }
    }

    /// The text goes on in the next row; `short` if the last cell of this one
    /// is not part of it.
    fn go_on(&mut self, short: bool) {
        self.wrapped.set(self.cursor.row, true);
        self.short.set(self.cursor.row, short);
        self.cursor.col = 0;
        self.line_feed();
    }

    /// Before `col` is written: if it holds half of a wide character,
    /// blank the other half, so no half is left alone.
    fn unpair(&mut self, row: usize, col: usize) {
        let line = &mut self.cells[row];
        if line[col].ch() == WIDE_TAIL {
            if col > 0 {
                line[col - 1] = line[col - 1].with_char(' ');
            }
        } else if col + 1 < self.cols && line[col + 1].ch() == WIDE_TAIL {
            line[col + 1] = line[col + 1].with_char(' ');
        }
    }

    /// Blank any half of a wide character left alone on `row`, after an
    /// erase or a shift cut a pair.
    fn heal(&mut self, row: usize) {
        let cols = self.cols;
        let line = &mut self.cells[row];
        for col in 0..cols {
            let tail = line[col].ch() == WIDE_TAIL;
            let is_wide = |cell: Cell| match cell.cluster() {
                Some(n) => unicode_text::cluster_width(characters(&self.clusters[n])) == 2,
                None => unicode_width::is_wide(cell.ch()),
            };
            let led = col > 0 && is_wide(line[col - 1]);
            let wide = is_wide(line[col]);
            let followed = col + 1 < cols && line[col + 1].ch() == WIDE_TAIL;
            if (tail && !led) || (wide && !followed) {
                line[col] = line[col].with_char(' ');
            }
        }
    }

    /// The characters of a cell's cluster; for any other cell, its one.
    pub fn cluster(&self, cell: Cell, out: &mut [char; CLUSTER]) -> usize {
        #[cfg(any(test, wolfos_desktop))]
        let past = self.past.as_ref().zip(cell.past_cluster()).map(|(past, n)| &past.clusters[n]);
        #[cfg(not(any(test, wolfos_desktop)))]
        let past = None;
        let Some(entry) = cell.cluster().map(|n| &self.clusters[n]).or(past) else {
            out[0] = cell.ch();
            return 1;
        };
        let mut count = 0;
        for (out, ch) in out.iter_mut().zip(characters(entry)) {
            *out = ch;
            count += 1;
        }
        count
    }

    /// Whether a cell holds more than one character.
    #[cfg(any(test, wolfos_desktop))]
    pub fn is_cluster(&self, cell: Cell) -> bool {
        cell.cluster().is_some() || cell.past_cluster().is_some()
    }

    /// Make `ch` part of the cluster just written, if it belongs to that.
    fn join(&mut self, ch: char) -> bool {
        let Cursor { row, col, pending_wrap, .. } = self.cursor;
        // After the last column the character just written is under the
        // cursor; otherwise it is left of it.
        let last = if pending_wrap { col } else { match col.checked_sub(1) { Some(c) => c, None => return false } };
        // The second half of a wide character: the mark joins the first.
        let wide = self.cells[row][last].ch() == WIDE_TAIL && self.cells[row][last].cluster().is_none();
        let first = if wide { last.saturating_sub(1) } else { last };
        let cell = self.cells[row][first];
        let mut all = ['\0'; CLUSTER];
        let count = self.cluster(cell, &mut all);
        let mut clusters = unicode_text::Clusters::new();
        for &before in &all[..count] {
            clusters.begins(before);
        }
        if clusters.begins(ch) {
            return false;
        }
        if count == CLUSTER {
            return true;
        }
        let composed = if count == 1 { unicode_text::compose(all[0], ch) } else { None };
        all[count] = ch;
        let cell = match composed {
            Some(composed) => cell.with_char(composed),
            None => match self.name(&all[..=count]) {
                Some(n) => cell.with_cluster(n),
                None => return true,
            },
        };
        self.cells[row][first] = cell;
        self.touch(row);
        // One more letter may take a second cell.
        let width = composed.map_or_else(|| unicode_text::cluster_width(all[..=count].iter().copied()), unicode_text::width);
        if width == 2 && !wide {
            if first + 1 == self.cols {
                // It goes to the next line, as a wide character does.
                self.cells[row][first] = self.cursor.pen.with_char(' ');
                self.go_on(true);
                let row = self.cursor.row;
                self.unpair(row, 0);
                self.unpair(row, 1);
                self.cells[row][0] = cell;
                self.cells[row][1] = cell.with_char(WIDE_TAIL);
                self.touch(row);
                self.after(1);
            } else {
                self.unpair(row, first + 1);
                self.cells[row][first + 1] = cell.with_char(WIDE_TAIL);
                self.after(first + 1);
            }
        }
        true
    }

    /// Put the cursor after a character whose last cell is `col`.
    fn after(&mut self, col: usize) {
        self.cursor.pending_wrap = col + 1 == self.cols;
        self.cursor.col = (col + 1).min(self.cols - 1);
    }

    /// The table's entry for a cluster; None if every entry shows somewhere.
    fn name(&mut self, all: &[char]) -> Option<usize> {
        let mut entry = [0; CLUSTER];
        for (to, &ch) in entry.iter_mut().zip(all) {
            *to = ch as u32;
        }
        if let Some(n) = self.clusters[..self.named].iter().position(|had| *had == entry) {
            return Some(n);
        }
        let n = if self.named < NAMES { self.named } else {
            // Free those no cell names any more; their places are used again.
            let mut used = [0u64; CLUSTERS.div_ceil(64)];
            for line in &self.cells[..self.rows] {
                for n in line[..self.cols].iter().filter_map(|cell| cell.cluster()) {
                    used[n / 64] |= 1 << (n % 64);
                }
            }
            for n in [self.cursor.pen, self.saved.pen].iter().filter_map(|cell| cell.cluster()) {
                used[n / 64] |= 1 << (n % 64);
            }
            let mut free = None;
            for (n, had) in self.clusters.iter_mut().enumerate() {
                if used[n / 64] & 1 << (n % 64) == 0 {
                    // No cluster is empty, so this matches none.
                    *had = [0; CLUSTER];
                    free = free.or(Some(n));
                }
            }
            free?
        };
        self.clusters[n] = entry;
        self.named = self.named.max(n + 1);
        Some(n)
    }

    fn control(&mut self, byte: u8) {
        match byte {
            0x08 => {
                self.cursor.col = self.cursor.col.saturating_sub(1);
                self.cursor.pending_wrap = false;
            }
            0x09 => {
                let next = (self.cursor.col / TAB_STOP + 1) * TAB_STOP;
                self.cursor.col = next.min(self.cols - 1);
                self.cursor.pending_wrap = false;
            }
            0x0a..=0x0c => self.line_feed(),
            0x0d => {
                self.cursor.col = 0;
                self.cursor.pending_wrap = false;
            }
            _ => {}
        }
    }

    /// Down one row, scrolling the region when at its bottom.
    fn line_feed(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.bottom {
            self.scroll_up(1);
        } else if self.cursor.row + 1 < self.rows {
            self.cursor.row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.cursor.pending_wrap = false;
        if self.cursor.row == self.top {
            self.scroll_down(1);
        } else {
            self.cursor.row = self.cursor.row.saturating_sub(1);
        }
    }

    fn blank(&self) -> Cell {
        // Erased cells take the pen's background, as in xterm.
        BLANK.with_bg(self.cursor.pen.bg())
    }

    fn scroll_up(&mut self, n: usize) {
        #[cfg(any(test, wolfos_desktop))]
        if self.top == 0 {
            self.keep(n.min(self.bottom + 1));
        }
        self.shift_rows(self.top, self.bottom, n, true);
    }

    fn scroll_down(&mut self, n: usize) {
        self.shift_rows(self.top, self.bottom, n, false);
    }

    /// Move rows `from..=to` up (or down) by `n`, filling with blanks.
    fn shift_rows(&mut self, from: usize, to: usize, n: usize, up: bool) {
        let span = to - from + 1;
        let n = n.min(span);
        // Cells outside the grid stay plain blanks.
        let mut blank = [BLANK; COLS];
        blank[..self.cols].fill(self.blank());
        if n == span {
            self.cells[from..=to].fill(blank);
        } else if up {
            self.cells.copy_within(from + n..=to, from);
            self.cells[to + 1 - n..=to].fill(blank);
        } else {
            self.cells.copy_within(from..=to - n, from + n);
            self.cells[from..from + n].fill(blank);
        }
        self.wrapped.shift(from, to, n, up);
        self.short.shift(from, to, n, up);
        // What went on into these rows no longer does, nor out of them.
        self.wrapped.set(to, false);
        if from != 0 {
            self.wrapped.set(from - 1, false);
        }
        self.touch_rows(from, to);
    }

    fn escape(&mut self, byte: u8) {
        self.state = State::Ground;
        match byte {
            b'[' => self.state = State::Csi { ignore: false },
            b'7' => self.saved = self.cursor,
            b'8' => self.restore(),
            b'D' => self.line_feed(),
            b'M' => self.reverse_index(),
            b'E' => {
                self.cursor.col = 0;
                self.line_feed();
            }
            b'c' => self.reset(),
            // An intermediate byte: wait for the final one, then drop both.
            0x20..=0x2f => self.state = State::EscapeIgnore,
            _ => {}
        }
    }

    fn restore(&mut self) {
        self.cursor = self.saved;
        self.cursor.row = self.cursor.row.min(self.rows - 1);
        self.cursor.col = self.cursor.col.min(self.cols - 1);
    }

    fn csi(&mut self, byte: u8, ignore: bool) {
        match byte {
            b'0'..=b'9' => {
                if self.count == 0 {
                    self.count = 1;
                }
                if let Some(param) = self.params.get_mut(self.count - 1) {
                    let value = u32::from(*param) * 10 + u32::from(byte - b'0');
                    *param = value.min(u32::from(PARAM_MAX)) as u16;
                }
            }
            b';' => {
                // An empty first parameter still counts.
                self.count = (self.count.max(1) + 1).min(MAX_PARAMS + 1);
            }
            b'?' if self.count == 0 && !self.private => self.private = true,
            // Other parameter bytes and intermediates make the sequence one
            // we don't implement.
            0x3a..=0x3f | 0x20..=0x2f => self.state = State::Csi { ignore: true },
            0x40..=0x7e => {
                self.state = State::Ground;
                if !ignore && self.count <= MAX_PARAMS {
                    self.dispatch(byte);
                }
            }
            // Bytes 0x80 and up inside a sequence are dropped.
            _ => {}
        }
    }

    /// Parameter `i`, with 0 or missing meaning `default`.
    fn param(&self, i: usize, default: u16) -> usize {
        match self.params.get(i).copied() {
            Some(value) if i < self.count && value != 0 => usize::from(value),
            _ => usize::from(default),
        }
    }

    /// Parameter `i` as given, 0 when missing.
    fn raw(&self, i: usize) -> u16 {
        if i < self.count { self.params[i] } else { 0 }
    }

    fn dispatch(&mut self, last: u8) {
        if self.private {
            if self.count == 1 && matches!(last, b'h' | b'l') {
                match self.params[0] {
                    1 => self.application_cursor = last == b'h',
                    25 => {
                        self.cursor_visible = last == b'h';
                        self.touch(self.cursor.row);
                    }
                    _ => {}
                }
            }
            return;
        }
        if last == b'n' {
            // It moves nothing, not even a letter that waits for its line.
            self.asked |= self.raw(0) == 6;
            return;
        }
        let n = self.param(0, 1);
        let (row, col) = (self.cursor.row, self.cursor.col);
        self.cursor.pending_wrap = false;
        match last {
            b'A' => {
                self.cursor.row =
                    row.saturating_sub(n)
                        .max(if row >= self.top { self.top } else { 0 })
            }
            b'B' => {
                self.cursor.row = (row + n).min(if row <= self.bottom {
                    self.bottom
                } else {
                    self.rows - 1
                })
            }
            b'C' => self.cursor.col = (col + n).min(self.cols - 1),
            b'D' => self.cursor.col = col.saturating_sub(n),
            b'E' | b'F' => {
                self.cursor.col = 0;
                self.cursor.row = if last == b'E' {
                    (row + n).min(self.rows - 1)
                } else {
                    row.saturating_sub(n)
                };
            }
            b'G' => self.cursor.col = (n - 1).min(self.cols - 1),
            b'd' => self.cursor.row = (n - 1).min(self.rows - 1),
            b'H' | b'f' => {
                self.cursor.row = (n - 1).min(self.rows - 1);
                self.cursor.col = (self.param(1, 1) - 1).min(self.cols - 1);
            }
            b'J' => match self.raw(0) {
                0 => {
                    self.erase(row, col, self.cols);
                    for r in row + 1..self.rows {
                        self.erase(r, 0, self.cols);
                    }
                }
                1 => {
                    for r in 0..row {
                        self.erase(r, 0, self.cols);
                    }
                    self.erase(row, 0, col + 1);
                }
                2 | 3 => {
                    for r in 0..self.rows {
                        self.erase(r, 0, self.cols);
                    }
                    #[cfg(any(test, wolfos_desktop))]
                    if self.raw(0) == 3 {
                        self.forget();
                    }
                }
                _ => {}
            },
            b'K' => match self.raw(0) {
                0 => self.erase(row, col, self.cols),
                1 => self.erase(row, 0, col + 1),
                2 => self.erase(row, 0, self.cols),
                _ => {}
            },
            b'X' => self.erase(row, col, (col + n).min(self.cols)),
            b'P' | b'@' => {
                let blank = self.blank();
                let cols = self.cols;
                let line = &mut self.cells[row];
                let n = n.min(cols - col);
                if last == b'P' {
                    line.copy_within(col + n..cols, col);
                    line[cols - n..cols].fill(blank);
                } else {
                    line.copy_within(col..cols - n, col + n);
                    line[col..col + n].fill(blank);
                }
                self.heal(row);
                self.touch(row);
            }
            b'S' => self.scroll_up(n),
            b'T' => self.scroll_down(n),
            b'L' | b'M' if (self.top..=self.bottom).contains(&row) => {
                self.shift_rows(row, self.bottom, n, last == b'M');
                self.cursor.col = 0;
            }
            b'r' => {
                let top = self.param(0, 1) - 1;
                let bottom = (self.param(1, self.rows as u16) - 1).min(self.rows - 1);
                if top < bottom {
                    (self.top, self.bottom) = (top, bottom);
                    self.cursor.row = 0;
                    self.cursor.col = 0;
                }
            }
            b's' => self.saved = self.cursor,
            b'u' => self.restore(),
            b'm' => self.sgr(),
            _ => {}
        }
    }

    fn erase(&mut self, row: usize, from: usize, to: usize) {
        let blank = self.blank();
        self.cells[row][from..to].fill(blank);
        if to == self.cols {
            self.wrapped.set(row, false);
            if from == 0 && row != 0 {
                self.wrapped.set(row - 1, false);
            }
        }
        self.heal(row);
        self.touch(row);
    }

    fn sgr(&mut self) {
        let pen = &mut self.cursor.pen;
        for i in 0..self.count.max(1) {
            let p = if i < self.count { self.params[i] } else { 0 };
            match p {
                0 => *pen = BLANK,
                1 => *pen = pen.with_attrs(pen.attrs() | BOLD),
                4 => *pen = pen.with_attrs(pen.attrs() | UNDERLINE),
                7 => *pen = pen.with_attrs(pen.attrs() | INVERSE),
                22 => *pen = pen.with_attrs(pen.attrs() & !BOLD),
                24 => *pen = pen.with_attrs(pen.attrs() & !UNDERLINE),
                27 => *pen = pen.with_attrs(pen.attrs() & !INVERSE),
                30..=37 => *pen = pen.with_fg((p - 30) as u8),
                39 => *pen = pen.with_fg(DEFAULT_FG),
                40..=47 => *pen = pen.with_bg((p - 40) as u8),
                49 => *pen = pen.with_bg(DEFAULT_BG),
                90..=97 => *pen = pen.with_fg((p - 90 + 8) as u8),
                100..=107 => *pen = pen.with_bg((p - 100 + 8) as u8),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    fn past() -> &'static mut Past {
        // SAFETY: all of it zero is an empty one.
        std::boxed::Box::leak(unsafe { std::boxed::Box::<Past>::new_zeroed().assume_init() })
    }

    fn shown<const C: usize, const R: usize, const N: usize>(term: &Terminal<C, R, N>) -> std::vec::Vec<std::string::String> {
        let (cols, rows) = term.size();
        (0..rows).map(|row| {
            let line: std::string::String = (0..cols).filter(|&col| term.cell(row, col).ch() != WIDE_TAIL || term.is_cluster(term.cell(row, col))).flat_map(|col| {
                let mut all = ['\0'; CLUSTER];
                let count = term.cluster(term.cell(row, col), &mut all);
                all.into_iter().take(count)
            }).collect();
            line.trim_end().into()
        }).collect()
    }

    #[test]
    fn a_row_is_told_from_another_by_its_mark() {
        let mut t = Terminal::<8, 3, 4>::new();
        assert!((0..3).all(|row| t.mark_of(row).is_some_and(|(any, _)| !any)));
        t.feed(b"ab\r\nba\r\n\x1b[1mab");
        let marks = [0, 1, 2].map(|row| t.mark_of(row).unwrap());
        assert!(marks[0] != marks[1] && marks[1] != marks[2] && marks[0] != marks[2]);
        t.feed(b"\x1b[0m\x1b[H\x1b[2Jab");
        assert_eq!((t.mark_of(0), t.mark_of(1)), (Some(marks[0]), t.mark_of(2)));
        t.take_dirty();
        t.set_dirty(1, true);
        assert_eq!(bits(t.take_dirty()), 0b0010);
    }

    #[test]
    fn lines_that_left_the_top_are_shown_again() {
        let mut term: Terminal<8, 3> = Terminal::new();
        term.keep_in(past());
        for n in 0..10 {
            term.feed(std::format!("\x1b[3{}mline {n}\r\n", n % 8).as_bytes());
        }
        assert_eq!((shown(&term), term.back()), (std::vec!["line 8".into(), "line 9".into(), "".into()], (0, 8)));
        assert!(term.look_back(2) && !term.cursor_visible());
        assert_eq!(shown(&term), ["line 6", "line 7", "line 8"]);
        assert_eq!(term.cell(0, 0).fg(), 6, "with their colours");
        // What is written meanwhile does not move what is read.
        term.take_dirty();
        term.feed(b"new 1\r\nnew 2\r\n");
        assert_eq!((shown(&term), term.back()), (std::vec!["line 6".into(), "line 7".into(), "line 8".into()], (4, 10)));
        assert!(term.look_back(isize::MAX) && !term.look_back(1));
        assert_eq!(shown(&term), ["line 0", "line 1", "line 2"]);
        assert!(term.look_back(isize::MIN) && !term.look_back(-1) && term.cursor_visible());
        assert_eq!(shown(&term), ["new 1", "new 2", ""]);
        // A region that does not begin at the top leaves nothing.
        term.feed(b"\x1b[2;3r\x1b[3;1H\n\n\n\x1b[r");
        assert_eq!(term.back(), (0, 10));
        // `CSI 2 J` leaves them, `CSI 3 J` and a reset do not.
        term.feed(b"\x1b[2J");
        assert_eq!(term.back(), (0, 10));
        term.look_back(3);
        term.feed(b"\x1b[3J");
        assert_eq!((term.back(), shown(&term)), ((0, 0), std::vec!["".into(); 3]));
        term.feed(b"secret\n\n\n\n");
        assert_eq!(term.back().1, 2);
        term.reset();
        assert!(!term.look_back(5) && term.back() == (0, 0));
        assert!(term.past.as_ref().unwrap().cells.iter().all(|&cell| cell == BLANK));
    }

    #[test]
    fn a_program_that_ended_leaves_no_colours_and_no_region() {
        let mut term: Terminal<8, 4> = Terminal::new();
        term.feed(b"a\x1b[31;44;1m\x1b[2;3r\x1b[?25l\x1b[?1h\x1b7\x1b[4;3Hxy\x1b[6n\x1b[1");
        assert_eq!((term.cursor(), term.take_asked(), term.take_asked()), ((3, 4), true, false));
        term.calm();
        assert!(term.cursor_visible() && !term.application_cursor() && !term.take_asked());
        term.feed(b"m\x1b8n");
        // The unfinished sequence is gone, and a new line was begun.
        assert_eq!(shown(&term), ["n", "", "  xy", "m"]);
        assert_eq!((term.cell(0, 0).fg(), term.cell(0, 0).bg(), term.cell(3, 0).attrs()), (DEFAULT_FG, DEFAULT_BG, 0));
    }

    #[test]
    fn older_lines_keep_their_letters_when_the_grid_is_another() {
        let mut term: Terminal<20, 6> = Terminal::new();
        term.keep_in(past());
        term.feed("क्षि 漢字 é end\r\nsecond\r\nthird\r\nfourth\r\nfifth".as_bytes());
        // Lines that the smaller grid has no room for are kept too.
        assert!(term.resize(10, 3));
        assert_eq!(shown(&term), ["third", "fourth", "fifth"]);
        assert!(term.look_back(2));
        assert_eq!(shown(&term)[1..], ["second", "third"]);
        assert!(term.resize(20, 3) && term.back() == (0, 2));
        term.look_back(2);
        assert_eq!(shown(&term)[0], "क्षि 漢字 é end");
        // The grid's table is used again without changing the older line.
        for n in 0..2000u32 {
            let mark = char::from_u32(0x0300 + n % 0x40).unwrap();
            term.feed(std::format!("\x1b[H{}{mark}{mark}", char::from_u32(0x0915 + n / 0x40).unwrap()).as_bytes());
        }
        assert_eq!(shown(&term)[0], "क्षि 漢字 é end");
    }

    #[test]
    fn the_oldest_lines_make_room() {
        let mut term: Terminal<100, 2> = Terminal::new();
        term.keep_in(past());
        for n in 0..PAST_LINES + 50 {
            term.feed(std::format!("{n}\r\n").as_bytes());
        }
        assert_eq!(term.back().1, PAST_LINES);
        term.look_back(isize::MAX);
        assert_eq!(shown(&term)[0], "49");
        // Reading the oldest, what goes is replaced by what is the oldest then.
        term.feed(b"\n\n");
        assert_eq!((shown(&term)[0].as_str(), term.back().0), ("51", PAST_LINES));
        // Long ones take more room.
        for n in 0..3000 {
            term.feed(std::format!("{n:099}\r\n").as_bytes());
        }
        let past = term.past.as_ref().unwrap();
        assert!(past.used <= PAST_CELLS && past.count < 3000 && past.used == (0..past.count).map(|n| past.lines[(past.first + n) % PAST_LINES].1 as usize).sum());
        term.look_back(isize::MAX);
        let first: usize = shown(&term)[0].parse().unwrap();
        assert_eq!(first + term.back().1, 2999);
        // More different clusters than there is a table for: letters stay.
        term.reset();
        for n in 0..1200u32 {
            let mark = |n: u32| char::from_u32(0x0300 + n).unwrap();
            term.feed(std::format!("क{}{}\r\n", mark(n % 48), mark(n / 48)).as_bytes());
        }
        term.look_back(isize::MAX);
        assert!((0..1000).all(|_| { term.look_back(-1); shown(&term)[0].starts_with('क') }));
    }

    use super::*;

    #[test]
    fn long_lines_are_laid_out_anew_for_another_width() {
        let mut t: Terminal<20, 6> = Terminal::new();
        t.keep_in(past());
        t.feed("old line that is long 漢字\r\nabcdefghijklmnopqrstuvwxyz\r\n\r\n> Işık ğüşöç ".as_bytes());
        assert_eq!((shown(&t), t.cursor()), (std::vec!["old line that is lon".into(), "g 漢字".into(), "abcdefghijklmnopqrst".into(), "uvwxyz".into(), "".into(), "> Işık ğüşöç".into()], (5, 13)));
        // Narrower: nothing is lost, and the cursor stays behind its letter.
        assert!(t.resize(9, 4));
        assert_eq!((shown(&t), t.cursor()), (std::vec!["stuvwxyz".into(), "".into(), "> Işık ğü".into(), "şöç".into()], (3, 4)));
        t.feed(b"x\x08");
        assert!(t.look_back(isize::MAX));
        assert_eq!(shown(&t)[..3], ["old line ", "that is l", "ong 漢字"].map(|row| row.trim_end()));
        // A wide letter is never cut: the row before it stays shorter.
        assert!(t.resize(7, 4) && t.look_back(isize::MAX));
        assert_eq!(shown(&t), ["old lin", "e that", "is long", " 漢字"]);
        assert!(t.resize(6, 4) && t.look_back(isize::MAX));
        assert_eq!(shown(&t), ["old li", "ne tha", "t is l", "ong 漢"]);
        assert!(t.resize(5, 4) && t.look_back(isize::MAX));
        assert_eq!(shown(&t), ["old l", "ine t", "hat i", "s lon"]);
        t.look_back(-4);
        assert_eq!(shown(&t)[0], "g 漢");
        // Wide again: every line is whole, those that were kept too.
        assert!(t.resize(20, 6) && t.look_back(isize::MAX));
        let all = |t: &Terminal<20, 6>| (t.oldest()..t.left + t.cursor.row + 1).map(|line| {
            (0..t.cols).map(|col| t.at(line, col).ch()).filter(|&ch| ch != WIDE_TAIL).collect::<String>() + if t.goes_on(line).is_some() { "" } else { "\n" }
        }).collect::<String>();
        assert_eq!(all(&t).replace(' ', ""), "oldlinethatislong漢字\nabcdefghijklmnopqrstuvwxyz\n\n>Işıkğüşöçx\n");
    }

    #[test]
    fn a_grid_made_smaller_and_larger_again_loses_no_letter() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |most: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 9) as usize % most
        };
        for _ in 0..200 {
            let mut t = Terminal::<24, 9>::new();
            t.keep_in(past());
            let mut wrote = String::new();
            for _ in 0..60 {
                match next(8) {
                    0 => {
                        t.feed(b"\r\n");
                        wrote.push('|');
                    }
                    1 => {
                        let (cols, rows) = (2 + next(23), 2 + next(8));
                        assert!(t.resize(cols, rows));
                    }
                    n => {
                        let word = ["ab", "ğüş", "漢字", "e\u{301}q", "xyz-xyz", "1"][n - 2];
                        t.feed(word.as_bytes());
                        wrote.push_str(word);
                    }
                }
                let (cols, rows) = t.size();
                assert!(t.cursor.row < rows && t.cursor.col < cols && t.oldest() == 0);
            }
            // Copied, it is what was written: with a new line where one was
            // begun and nowhere else.
            let mut read = String::new();
            t.set_chosen(Some(((0, 0), (t.left + t.cursor.row, t.cols - 1))));
            t.chosen_text(&mut |ch| read.push(ch));
            let plain = |text: &str| text.replace("e\u{301}", "é").replace('|', "\n").trim_end().to_string();
            assert_eq!(plain(&read), plain(&wrote));
        }
    }

    #[test]
    fn a_terminal_built_in_place_is_a_new_one() {
        let mut slot = Box::<Terminal<9, 4>>::new_uninit();
        // Not zeros, so that a field left out would show.
        // SAFETY: any bytes may stand in a `MaybeUninit`.
        unsafe { slot.as_mut_ptr().write_bytes(0xa5, 1) };
        let placed = Terminal::place(&mut slot);
        let mut new = Terminal::<9, 4>::new();
        for bytes in [&b""[..], b"ab\x1b[7mc\r\n\x1b[2;3r\xc5\x9f", b"1\r\n2\r\n3\r\n4"] {
            placed.feed(bytes);
            new.feed(bytes);
            assert_eq!(placed.take_dirty(), new.take_dirty());
            assert_eq!((placed.size(), placed.cursor()), (new.size(), new.cursor()));
            for (row, col) in (0..4).flat_map(|row| (0..9).map(move |col| (row, col))) {
                assert_eq!(placed.cell(row, col), new.cell(row, col));
            }
        }
        placed.reset();
        assert_eq!(placed.take_dirty(), Rows::of(&[0, 1, 2, 3]));
    }

    fn bits(rows: Rows) -> u32 {
        assert!(rows.0[1..].iter().all(|&word| word == 0));
        rows.0[0] as u32
    }

    #[test]
    fn a_set_of_rows_knows_its_ends() {
        let mut rows = Rows::NONE;
        assert_eq!(rows.ends(), None);
        for row in [70, 3, 575, 64] {
            rows.add(row);
        }
        assert_eq!(rows.ends(), Some((3, 575)));
        assert!(rows.has(64) && rows.has(575) && !rows.has(65));
    }


    type T = Terminal<10, 4>;

    fn rows<const C: usize, const R: usize>(t: &Terminal<C, R>) -> Vec<String> {
        (0..R)
            .map(|r| String::from_utf8(t.row_text(r).to_vec()).unwrap())
            .collect()
    }

    fn term(input: &str) -> T {
        let mut t = T::new();
        t.feed(input.as_bytes());
        t
    }

    #[test]
    fn text_wraps_at_the_last_column_only_when_more_follows() {
        let mut t = term("0123456789");
        assert_eq!(t.cursor(), (0, 9), "pending wrap keeps the cursor");
        t.feed(b"\r\n");
        assert_eq!(
            t.cursor(),
            (1, 0),
            "no blank line from CR LF after a full row"
        );
        t.feed(b"abcdefghijKL");
        assert_eq!(
            rows(&t),
            ["0123456789", "abcdefghij", "KL        ", "          "]
        );
        // Backspace cancels a pending wrap.
        let mut t = term("0123456789\x08X");
        assert_eq!((rows(&t)[0].as_str(), t.cursor()), ("01234567X9", (0, 9)));
        // A tab at the last column stays there.
        t.feed(b"\tYZ");
        assert_eq!(rows(&t)[..2], ["01234567XY", "Z         "]);
    }

    #[test]
    fn resizing_keeps_text_in_place_and_the_cursor_line_in_view() {
        let mut t = term("0123456789\r\nab\r\ncd\r\nef");
        assert_eq!(t.size(), (10, 4));
        t.take_dirty();
        // Narrower and shorter: rows above the cursor's scroll off.
        assert!(t.resize(4, 2));
        assert_eq!(t.size(), (4, 2));
        assert_eq!(t.cursor(), (1, 2));
        assert_eq!(bits(t.take_dirty()), 0b11);
        assert_eq!(rows(&t), ["cd        ", "ef        ", "          ", "          "]);
        // Text now wraps and scrolls inside the smaller grid.
        t.feed(b"gh");
        assert_eq!(t.cursor(), (1, 3), "pending wrap at the new last column");
        t.feed(b"i");
        assert_eq!(rows(&t)[..2], ["efgh      ", "i         "]);
        // Cursor moves and erases stop at the grid's edge.
        t.feed(b"\x1b[9;9H");
        assert_eq!(t.cursor(), (1, 3));
        t.feed(b"\x1b[2J");
        assert_eq!(rows(&t)[..2], ["          ", "          "]);
        // Growing shows blanks, not what was cut off.
        t.feed(b"\x1b[1;1HWXYZ");
        assert!(t.resize(10, 4));
        assert_eq!(rows(&t), ["WXYZ      ", "          ", "          ", "          "]);
        assert_eq!(bits(t.take_dirty()), 0b1111);
        // Insert and delete characters stay inside the grid.
        assert!(t.resize(6, 3));
        t.feed(b"\x1b[1;2H\x1b[2@");
        assert_eq!(rows(&t)[0], "W  XYZ    ");
        t.feed(b"\x1b[3P");
        assert_eq!(rows(&t)[0], "WYZ       ");
        // A reset keeps the size; out-of-range sizes are refused.
        t.feed(b"\x1bc");
        assert_eq!(t.size(), (6, 3));
        for (cols, rows) in [(1, 3), (6, 1), (11, 3), (6, 5), (0, 0)] {
            assert!(!t.resize(cols, rows), "{cols}x{rows}");
            assert_eq!(t.size(), (6, 3));
        }
        // The scroll region becomes the whole new grid.
        let mut t = term("\x1b[2;3r");
        assert!(t.resize(10, 3));
        t.feed(b"a\r\nb\r\nc\r\nd");
        assert_eq!(rows(&t)[..3], ["b         ", "c         ", "d         "]);
    }

    #[test]
    fn line_feeds_scroll_and_the_region_limits_scrolling() {
        let t = term("a\r\nb\r\nc\r\nd\r\ne");
        assert_eq!(
            rows(&t),
            ["b         ", "c         ", "d         ", "e         "]
        );
        // Region rows 2..3: row 1 stays.
        let mut t = term("A\r\nB\r\nC\r\nD\x1b[2;3r");
        assert_eq!(t.cursor(), (0, 0));
        t.feed(b"\x1b[3;1H\nX\r\nY");
        assert_eq!(
            rows(&t),
            ["A         ", "X         ", "Y         ", "D         "]
        );
        // Reverse index at the region top scrolls down inside it.
        t.feed(b"\x1b[2;1H\x1bMZ");
        assert_eq!(
            rows(&t),
            ["A         ", "Z         ", "X         ", "D         "]
        );
        // An invalid region is ignored.
        t.feed(b"\x1b[3;2r\x1b[4;1H\n");
        assert_eq!(rows(&t)[3], "D         ");
    }

    #[test]
    fn cursor_movement_is_clamped() {
        let mut t = term("\x1b[99;99H");
        assert_eq!(t.cursor(), (3, 9));
        t.feed(b"\x1b[2A\x1b[3D");
        assert_eq!(t.cursor(), (1, 6));
        t.feed(b"\x1b[A\x1b[A\x1b[C");
        assert_eq!(t.cursor(), (0, 7));
        t.feed(b"\x1b[0;0H");
        assert_eq!(t.cursor(), (0, 0), "zero means one");
        t.feed(b"\x1b[;5H");
        assert_eq!(t.cursor(), (0, 4), "an empty row parameter");
        t.feed(b"\x1b[3G\x1b[2d");
        assert_eq!(t.cursor(), (1, 2));
        t.feed(b"\x1b[E\x1b[2F");
        assert_eq!(t.cursor(), (0, 0));
        t.feed(b"\x1b[99999999999B");
        assert_eq!(t.cursor(), (3, 0), "huge parameters clamp");
        t.feed(b"\t\t\t");
        assert_eq!(t.cursor(), (3, 9), "tabs stop at the last column");
    }

    #[test]
    fn erasing_inserting_and_deleting() {
        let mut t = term("0123456789\r\nabcdefghij\r\nABCDEFGHIJ\x1b[2;4H");
        t.feed(b"\x1b[K");
        assert_eq!(rows(&t)[1], "abc       ");
        t.feed(b"\x1b[1K");
        assert_eq!(rows(&t)[1], "          ");
        t.feed(b"\x1b[3;3H\x1b[2P");
        assert_eq!(rows(&t)[2], "ABEFGHIJ  ");
        t.feed(b"\x1b[3@");
        assert_eq!(rows(&t)[2], "AB   EFGHI");
        t.feed(b"\x1b[99@");
        assert_eq!(rows(&t)[2], "AB        ");
        t.feed(b"\x1b[1;5H\x1b[2X");
        assert_eq!(rows(&t)[0], "0123  6789");
        t.feed(b"\x1b[1J");
        assert_eq!(rows(&t)[0], "      6789");
        t.feed(b"\x1b[2J");
        assert!(rows(&t).iter().all(|r| r == "          "));
        let mut t = term("a\r\nb\r\nc\r\nd\x1b[2;1H\x1b[L");
        assert_eq!(
            rows(&t),
            ["a         ", "          ", "b         ", "c         "]
        );
        t.feed(b"\x1b[2M");
        assert_eq!(
            rows(&t),
            ["a         ", "c         ", "          ", "          "]
        );
        t.feed(b"\x1b[S");
        assert_eq!(rows(&t)[0], "c         ");
        t.feed(b"\x1b[2T");
        assert_eq!(rows(&t)[2], "c         ");
    }

    #[test]
    fn colours_and_attributes_follow_the_pen() {
        let t =
            term("\x1b[1;31;44mA\x1b[7;92;103mB\x1b[22;27;39;49mC\x1b[4mD\x1b[mE\x1b[45m\x1b[K");
        let cell = |c| t.cell(0, c);
        assert_eq!(
            cell(0),
            Cell::new('A', 1, 4, BOLD)
        );
        assert_eq!(
            cell(1),
            Cell::new('B', 10, 11, BOLD | INVERSE)
        );
        assert_eq!(
            cell(2),
            Cell::new('C', DEFAULT_FG, DEFAULT_BG, 0)
        );
        assert_eq!(cell(3).attrs(), UNDERLINE);
        assert_eq!(cell(4), BLANK.with_char('E'));
        // Erased cells take the pen's background only.
        assert_eq!(cell(5), BLANK.with_bg(5));
    }

    #[test]
    fn utf8_retains_scalars_and_legacy_projection() {
        let t = term("a\u{e9}b\u{20ac}c\u{1f600}d");
        // The emoji is wide: its second cell projects to '?' too.
        assert_eq!(t.row_text(0), *b"a\xe9b?c??d  ");
        assert_eq!(t.cell(0, 1).ch(), 'é');
        assert_eq!(t.cell(0, 3).ch(), '€');
        assert_eq!(t.cell(0, 5).ch(), '😀');
        assert_eq!(t.cell(0, 6).ch(), WIDE_TAIL);
        // Invalid and stray bytes each count once.
        let mut t = T::new();
        t.feed(&[0x80, b'x', 0xc0, 0xff, 0xe2, 0x82, b'y']);
        assert_eq!(rows(&t)[0], "?x???y    ");
    }

    #[test]
    fn turkish_text_and_legacy_latin5_projection() {
        let t = term("Işık ĞÜŞ");
        assert_eq!(t.row_text(0), *b"I\xfe\xfdk \xd0\xdc\xde  ");
        let t = term("İÖÇğüşöç");
        assert_eq!(t.row_text(0), *b"\xdd\xd6\xc7\xf0\xfc\xfe\xf6\xe7  ");
        // Latin-1 letters Latin-5 replaced, C1 controls, and code points far
        // outside it each project to one '?', but retain the scalar.
        let t = term("\u{d0}\u{fd}\u{fe}\u{85}\u{a0}\u{a3}\u{2028}\u{10ffff}");
        assert_eq!(t.row_text(0), *b"????\xa0\xa3??  ");
        let mut t = T::new();
        // Overlong é, then an out-of-range 4-byte form.
        t.feed(&[0xe0, 0x83, 0xa9, b'|', 0xf4, 0x90, 0x80, 0x80, b'|']);
        assert_eq!(t.row_text(0), *b"?|?|      ");
        // Cut short by text, by a control and by another lead byte.
        let mut t = T::new();
        t.feed(&[0xc5, b'x', 0xc5, b'\r']);
        assert_eq!(t.row_text(0), *b"?x?       ");
        assert_eq!(t.cursor(), (0, 0));
        let mut t = T::new();
        t.feed(&[0xc5, 0xc5, 0x9f, 0xe2, 0x82, 0x1b, b'[', b'C', b'.']);
        assert_eq!(t.row_text(0), *b"?\xfe? .     ");
    }

    #[test]
    fn split_utf8_and_invalid_scalar_boundaries() {
        let mut t = T::new();
        for byte in "ΩЖ漢😀\u{10ffff}".as_bytes() {
            t.feed(&[*byte]);
        }
        // 漢 and 😀 are wide: each is followed by its second cell.
        for (col, ch) in "ΩЖ漢\u{ffff}😀\u{ffff}\u{10ffff}".chars().enumerate() {
            assert_eq!(t.cell(0, col).ch(), ch);
        }
        t.feed(&[0xed, 0xa0, 0x80]); // surrogate
        t.feed(&[0xf4, 0x90, 0x80, 0x80]); // beyond the Unicode limit
        t.feed(&[0xe0, 0x80, 0x80]); // overlong
        for col in 7..10 {
            assert_eq!(t.cell(0, col).ch(), '\u{fffd}');
        }
        assert_eq!(t.cursor(), (0, 9));
    }

    #[test]
    fn unicode_cells_follow_editing_scrolling_and_erase() {
        let mut t = term("\x1b[1;31;44mΩЖ漢\x1b[2G\x1b[@");
        assert_eq!(t.cell(0, 0), Cell::new('Ω', 1, 4, BOLD));
        assert_eq!(t.cell(0, 1), BLANK.with_bg(4));
        assert_eq!(t.cell(0, 2).ch(), 'Ж');
        assert_eq!(t.cell(0, 3).ch(), '漢');
        t.feed(b"\x1b[P\x1b[1T");
        assert_eq!(t.cell(1, 1).ch(), 'Ж');
        assert_eq!(t.cell(1, 2).ch(), '漢');
        t.feed(b"\x1b[999T");
        for row in 0..4 {
            for col in 0..10 {
                assert_eq!(t.cell(row, col), BLANK.with_bg(4));
            }
        }
    }

    #[test]
    fn packed_cell_preserves_all_bits_of_scalar_and_pen() {
        assert_eq!(core::mem::size_of::<Cell>(), 4);
        for ch in [' ', 'Ω', '😀', '\u{10ffff}'] {
            for fg in 0..16 {
                for bg in 0..16 {
                    for attrs in 0..8 {
                        let c = Cell::new(ch, fg, bg, attrs);
                        assert_eq!((c.ch(), c.fg(), c.bg(), c.attrs()), (ch, fg, bg, attrs));
                        assert_eq!(BLANK.with_char(ch).with_fg(fg).with_bg(bg).with_attrs(attrs), c);
                    }
                }
            }
        }
    }

    #[test]
    fn sequences_we_dont_implement_are_consumed_whole() {
        let t = term("a\x1b[>1cb\x1b(Dc\x1b[1:2md\x1b[1 qe\x1bZf\x1b]x");
        assert_eq!(rows(&t)[0], "abcdefx   ");
        // CAN cancels, ESC restarts, controls act inside a sequence.
        let t = term("\x1b[3\x18A\x1b[2\x1b[CB\x1b[1\r;5HC");
        assert_eq!(rows(&t)[0], "A B C     ");
        // Too many parameters drop the sequence.
        let t = term("\x1b[1;1;1;1;1;1;1;1;1;31mX");
        assert_eq!(t.cell(0, 0).fg(), DEFAULT_FG);
        let t = term("\x1b[1;1;1;1;1;1;1;31mX");
        assert_eq!(t.cell(0, 0).fg(), 1);
    }

    #[test]
    fn save_restore_cursor_visibility_and_reset() {
        let mut t = term("\x1b[2;3H\x1b[31m\x1b7\x1b[H\x1b[mX\x1b8Y");
        assert_eq!((t.cell(1, 2).ch(), t.cell(1, 2).fg()), ('Y', 1));
        t.feed(b"\x1b[s\x1b[4;4H\x1b[uZ");
        assert_eq!(t.cell(1, 3).ch(), 'Z');
        t.feed(b"\x1b[?25l");
        assert!(!t.cursor_visible());
        t.feed(b"\x1b[?25h\x1b[?1049h");
        assert!(t.cursor_visible());
        assert!(!t.application_cursor());
        t.feed(b"\x1b[?1h");
        assert!(t.application_cursor());
        t.feed(b"\x1b[?1;25l\x1b[1l");
        assert!(t.application_cursor(), "only a lone private 1 changes it");
        t.feed(b"\x1b[?1l");
        assert!(!t.application_cursor());
        t.feed(b"\x1bc");
        assert_eq!((rows(&t)[1].as_str(), t.cursor()), ("          ", (0, 0)));
    }

    #[test]
    fn reset_in_place_leaves_what_a_new_terminal_has_at_the_same_size() {
        let mut t = T::new();
        assert!(t.resize(8, 3));
        t.feed("\x1b[2;3r\x1b[31;44mab\x1b7\x1b[?25l\x1b[?1h\x1b[5;9".as_bytes());
        t.feed(&[0xe2, 0x82]);
        t.feed(b"\x1bc");
        let mut fresh = T::new();
        assert!(fresh.resize(8, 3));
        assert_eq!(t.size(), fresh.size());
        assert_eq!(t.cells, fresh.cells);
        assert_eq!((t.cursor, t.saved), (fresh.cursor, fresh.saved));
        assert_eq!((t.top, t.bottom), (fresh.top, fresh.bottom));
        assert_eq!((t.cursor_visible, t.application_cursor), (true, false));
        assert!(matches!(t.state, State::Ground));
        assert_eq!((t.params, t.count, t.private), (fresh.params, fresh.count, fresh.private));
        assert_eq!((t.utf8_left, t.utf8_value, t.utf8_len), (0, 0, 0));
        assert_eq!(t.take_dirty(), fresh.take_dirty());
        // And it reads on as a new one does.
        t.feed(b"a\x1b[2Cx");
        fresh.feed(b"a\x1b[2Cx");
        assert_eq!(rows(&t), rows(&fresh));
    }

    #[test]
    fn only_changed_rows_are_reported() {
        let mut t = T::new();
        assert_eq!(bits(t.take_dirty()), 0b1111);
        assert_eq!(bits(t.take_dirty()), 0);
        t.feed(b"\x1b[3;1Hx");
        assert_eq!(bits(t.take_dirty()), 0b0100);
        t.feed(b"\x1b[H\x1b[5C");
        assert_eq!(bits(t.take_dirty()), 0, "moving the cursor changes no cell");
        t.feed(b"\x1b[4;1H\n");
        assert_eq!(bits(t.take_dirty()), 0b1111);
    }

    #[test]
    fn random_bytes_never_break_the_invariants() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // Bytes biased toward the interesting ones.
        let alphabet = b"\x1b[;?0123456789ABCDEFGHJKLMPSTXdfmrsu@78cDE\r\n\x08\t\x18 ax\xc3\xa9\xe2\x82\xac\x80\xff";
        let mut big = Terminal::<80, 25>::new();
        for _ in 0..300 {
            let mut t = Terminal::<7, 3>::new();
            for _ in 0..500 {
                let n = next();
                let byte = if n & 3 == 0 {
                    (n >> 8) as u8
                } else {
                    alphabet[(n >> 8) as usize % alphabet.len()]
                };
                t.feed(&[byte]);
                big.feed(&[byte]);
                let (r, c) = t.cursor();
                assert!(r < 3 && c < 7);
                assert!(t.top < t.bottom && t.bottom < 3);
                assert!(t.count <= MAX_PARAMS + 1);
                for row in 0..3 {
                    for cell in t.row_text(row) {
                        // Printable ASCII or printable Latin-5; never a control.
                        assert!((0x20..0x7f).contains(&cell) || cell >= 0xa0);
                    }
                }
            }
        }
        let (r, c) = big.cursor();
        assert!(r < 25 && c < 80);
    }

    #[test]
    fn random_bytes_and_resizes_stay_inside_the_grid() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        // Whole sequences, so coloured blanks, scrolls and edits happen often.
        let tokens: [&[u8]; 18] = [
            b"ab", b"\xc3\xa9", b"\r\n", b"\n", b"\x08", b"\t", b"\x1b[44m", b"\x1b[0m",
            b"\x1b[S", b"\x1b[T", b"\x1b[2L", b"\x1b[M", b"\x1b[2@", b"\x1b[P", b"\x1b[K",
            b"\x1b[2;3r", b"\x1b[9;9H", b"\x1bc",
        ];
        for _ in 0..200 {
            let mut t = Terminal::<12, 6>::new();
            for _ in 0..400 {
                let n = next();
                if n % 23 == 0 {
                    let (cols, rows) = ((n >> 8) as usize % 14, (n >> 16) as usize % 8);
                    let before = t.size();
                    let ok = t.resize(cols, rows);
                    assert_eq!(ok, (2..=12).contains(&cols) && (2..=6).contains(&rows));
                    assert_eq!(t.size(), if ok { (cols, rows) } else { before });
                } else {
                    t.feed(tokens[(n >> 8) as usize % tokens.len()]);
                }
                let (cols, rows) = t.size();
                let (r, c) = t.cursor();
                assert!(r < rows && c < cols, "cursor {r},{c} in {cols}x{rows}");
                assert!(t.top < t.bottom && t.bottom < rows);
                for row in 0..6 {
                    for col in 0..12 {
                        if row >= rows || col >= cols {
                            assert_eq!(t.cell(row, col), BLANK, "{row},{col} outside {cols}x{rows}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn combining_marks_join_the_letter_before_them() {
        let mut t = Terminal::<8, 2>::new();
        // e + acute, g + breve, I + dot above, n + tilde, a + ring.
        t.feed("e\u{301}g\u{306}I\u{307}n\u{303}a\u{30a}".as_bytes());
        let row: String = (0..5).map(|c| t.cell(0, c).ch()).collect();
        assert_eq!(row, "éğİñå");
        assert_eq!(t.cursor(), (0, 5));
        // A mark with no precomposed letter stays beside it in the cell; one
        // at the start of a line is dropped; neither takes a cell.
        t.feed("x\u{301}\r\n\u{308}o\u{308}".as_bytes());
        assert_eq!(text(&t, 0, 5), "x\u{301}");
        assert_eq!((t.cell(1, 0).ch(), t.cursor()), ('ö', (1, 1)));
        // In the last column, with the wrap pending, it joins that cell.
        let mut t = Terminal::<3, 2>::new();
        t.feed("abc\u{327}".as_bytes());
        assert_eq!((t.cell(0, 2).ch(), t.cursor()), ('ç', (0, 2)));
        t.feed(b"d");
        assert_eq!((t.cell(1, 0).ch(), t.cursor()), ('d', (1, 1)));
    }

    /// A cell's characters.
    fn text<const C: usize, const R: usize>(t: &Terminal<C, R>, row: usize, col: usize) -> String {
        let mut all = ['\0'; CLUSTER];
        let count = t.cluster(t.cell(row, col), &mut all);
        all[..count].iter().collect()
    }

    #[test]
    fn clusters_take_one_cell_or_two() {
        let mut t = Box::new(Terminal::<12, 2>::new());
        t.feed("नमस्ते שׁ".as_bytes());
        assert_eq!((text(&t, 0, 0), text(&t, 0, 1), text(&t, 0, 2)), ("न".into(), "म".into(), "स्ते".into()));
        assert_eq!((t.cell(0, 3).ch(), t.cell(0, 4).ch(), text(&t, 0, 5)), (WIDE_TAIL, ' ', "שׁ".into()));
        assert_eq!((t.cursor(), t.is_cluster(t.cell(0, 2)), t.is_cluster(t.cell(0, 0))), ((0, 6), true, false));
        // The cells are the ones the widths say.
        assert_eq!(unicode_text::text_width("नमस्ते שׁ"), 6);
        // A family and a flag; the second flag is another cluster.
        t.feed("\r\n👩\u{200d}👧🇹🇷🇩🇪x".as_bytes());
        assert_eq!((text(&t, 1, 0), text(&t, 1, 2), text(&t, 1, 4)), ("👩\u{200d}👧".into(), "🇹🇷".into(), "🇩🇪".into()));
        assert_eq!((t.cell(1, 6).ch(), t.cursor()), ('x', (1, 7)));
        // Half of one over which something is written goes, as of any wide one.
        t.feed(b"\x1b[1;4Hz");
        assert_eq!((t.cell(0, 2).ch(), t.cell(0, 3).ch()), (' ', 'z'));
        // Direction marks and overrides show nothing and change nothing.
        t.feed("\x1bca\u{202e}b\u{200f}c".as_bytes());
        assert_eq!((rows(&t)[0].trim_end(), t.cursor()), ("abc", (0, 3)));
        // A mark on a blank stays with it; one on nothing goes.
        t.feed("\r\n\u{301} \u{301}\u{5b8}".as_bytes());
        assert_eq!((t.cursor(), text(&t, 1, 0)), ((1, 1), " \u{301}\u{5b8}".into()));
    }

    #[test]
    fn a_cluster_that_grows_past_the_last_column_wraps_whole() {
        let mut t = Box::new(Terminal::<4, 2>::new());
        t.feed("abcक्".as_bytes());
        assert_eq!((text(&t, 0, 3), t.cursor()), ("क्".into(), (0, 3)));
        t.feed("ष".as_bytes());
        assert_eq!((t.cell(0, 3).ch(), text(&t, 1, 0), t.cell(1, 1).ch(), t.cursor()), (' ', "क्ष".into(), WIDE_TAIL, (1, 2)));
        // To the last column: the wrap is pending, and more joins it.
        t.feed("क्ष\u{901}".as_bytes());
        assert_eq!((text(&t, 1, 2), t.cursor()), ("क्ष\u{901}".into(), (1, 3)));
        t.feed(b"\r\n12345");
        assert_eq!(t.cell(1, 0).ch(), '5');
        // A symbol asked for as an emoji grows likewise.
        t.feed("\x1bcab⚠".as_bytes());
        assert_eq!((t.cell(0, 2).ch(), t.cursor()), ('⚠', (0, 3)));
        t.feed("\u{fe0f}".as_bytes());
        assert_eq!((text(&t, 0, 2), t.cell(0, 3).ch(), t.cursor()), ("⚠\u{fe0f}".into(), WIDE_TAIL, (0, 3)));
        t.feed("\x1bcabc⚠\u{fe0f}⌚".as_bytes());
        assert_eq!((t.cell(0, 3).ch(), text(&t, 1, 0), t.cell(1, 2).ch()), (' ', "⚠\u{fe0f}".into(), '⌚'));
    }

    /// Nine columns and three rows with older lines, and what is chosen there.
    fn chosen(t: &Terminal<9, 3>) -> Option<String> {
        let mut text = String::new();
        t.chosen_text(&mut |ch| text.push(ch)).then_some(text)
    }

    #[test]
    fn letters_are_chosen_between_two_cells() {
        let mut t = Box::new(Terminal::<9, 3>::new());
        t.keep_in(past());
        t.feed("bir iki\r\nüç 漢字e\u{301}\r\n".as_bytes());
        assert_eq!((chosen(&t), t.choose_none()), (None, false));
        t.take_dirty();
        t.choose(1, 1, false);
        assert_eq!((chosen(&t), t.take_dirty()), (None, Rows::NONE));
        t.choose(1, 7, true);
        assert_eq!((chosen(&t).as_deref(), t.take_dirty()), (Some("ç 漢字é"), Rows::of(&[1])));
        assert_eq!([(1, 0), (1, 1), (1, 7), (1, 8), (0, 1)].map(|(row, col)| t.is_chosen(row, col)), [false, true, true, false, false]);
        // Backwards, over a line's end, without the blanks behind it.
        t.choose(0, 4, true);
        assert_eq!(chosen(&t).as_deref(), Some("iki\nüç"));
        t.choose_word(0, 5);
        assert_eq!(chosen(&t).as_deref(), Some("iki"));
        t.choose_word(0, 3);
        assert_eq!(chosen(&t).as_deref(), Some("iki"));
        assert!(t.choose_none() && !t.has_chosen());
    }

    #[test]
    fn a_word_is_found_in_all_lines() {
        let mut t = Box::new(Terminal::<9, 3>::new());
        t.keep_in(past());
        t.feed("IŞIK\r\nabab 漢字\r\nx\r\ny\r\nışık ab\r\nz".as_bytes());
        let find = |t: &mut Terminal<9, 3>, word: &str, look| t.find(&word.chars().collect::<Vec<_>>(), look);
        assert_eq!(find(&mut t, "ab", Seek::Here), (1, 3));
        assert_eq!((t.back().0, t.is_chosen(1, 5), t.is_chosen(1, 6), t.is_chosen(1, 4)), (0, true, true, false));
        // Older ones, of which the last begins again, and back.
        assert_eq!([Seek::Older, Seek::Older, Seek::Older, Seek::Newer, Seek::Newer].map(|look| find(&mut t, "ab", look).0), [2, 3, 1, 3, 2]);
        assert_eq!((t.back().0, chosen(&t).as_deref(), t.is_chosen(1, 2)), (3, Some("ab"), true));
        // The word goes on: the same place, as long as it is there.
        assert_eq!(find(&mut t, "ab 漢字", Seek::Here), (1, 1));
        assert_eq!(chosen(&t).as_deref(), Some("ab 漢字"));
        assert_eq!(find(&mut t, "字", Seek::Here), (1, 1));
        // Whichever i it is, and however large.
        assert_eq!((find(&mut t, "ışık", Seek::Here), find(&mut t, "isik", Seek::Here)), ((2, 2), (0, 0)));
        assert_eq!((find(&mut t, "IŞIK", Seek::Here), find(&mut t, "ışi", Seek::Older)), ((1, 2), (2, 2)));
        assert_eq!((t.back().0, t.is_chosen(0, 0)), (3, true));
        assert_eq!((find(&mut t, "", Seek::Here), t.has_chosen()), ((0, 0), false));
        assert_eq!((find(&mut t, "none", Seek::Older), t.has_chosen()), ((0, 0), false));
    }

    #[test]
    fn what_is_chosen_goes_with_its_lines() {
        let mut t = Box::new(Terminal::<9, 3>::new());
        t.keep_in(past());
        t.feed(b"one\r\nabcdefghijkl");
        t.choose(0, 0, false);
        t.choose(2, 8, true);
        assert_eq!(chosen(&t).as_deref(), Some("one\nabcdefghijkl"));
        t.feed(b"\r\nmore\r\nand more\r\n");
        assert_eq!(chosen(&t).as_deref(), Some("one\nabcdefghijkl"));
        assert!(!t.is_chosen(0, 0));
        t.look_back(isize::MAX);
        assert_eq!([0, 1, 2].map(|row| t.is_chosen(row, 0)), [true; 3]);
        // It goes on from an older line to one that is shown now.
        t.choose(1, 7, false);
        t.look_back(isize::MIN);
        t.choose(0, 1, true);
        assert_eq!(chosen(&t).as_deref(), Some("hijkl\nmo"));
        // Lines that are no longer kept are left out.
        for _ in 0..PAST_LINES + 9 {
            t.feed(b"\r\n");
        }
        assert_eq!(chosen(&t).as_deref(), Some(""));
        let all: [fn(&mut Terminal<9, 3>); 3] = [|t| t.reset(), |t| assert!(t.resize(5, 2)), |t| t.feed(b"\x1b[3J")];
        for gone in all {
            t.choose(0, 0, false);
            t.choose(1, 1, true);
            gone(&mut t);
            assert!(!t.has_chosen());
        }
    }

    #[test]
    fn the_table_of_clusters_is_used_again() {
        let mut t = Box::new(Terminal::<64, 4>::new());
        // More different clusters than it has room for, over and over.
        let letters: Vec<char> = (0x5d0..0x5eb).chain(0x628..0x63b).filter_map(char::from_u32).collect();
        let mut n = 0;
        for a in &letters {
            for mark in ['\u{5b0}', '\u{5b8}', '\u{5bc}', '\u{5c1}', '\u{64b}', '\u{64f}', '\u{651}', '\u{652}'] {
                for second in ['\u{5b4}', '\u{5b7}', '\u{650}'] {
                    let cluster: String = [*a, mark, second].iter().collect();
                    t.feed(cluster.as_bytes());
                    let (row, col) = t.cursor();
                    let col = if t.wraps_next() { col } else { col - 1 };
                    assert_eq!(text(&t, row, col), cluster);
                    n += 1;
                }
            }
        }
        assert!(n > 2 * CLUSTERS);
        // With every entry on the screen, a new one is its first letter.
        let mut t = Box::new(Terminal::<256, 5>::new());
        for n in 0..CLUSTERS as u32 {
            t.feed(format!("{}\u{5b8}\u{5b7}", char::from_u32(0x4e00 + n).unwrap()).as_bytes());
        }
        t.feed("א\u{5b8}".as_bytes());
        let (row, col) = t.cursor();
        assert_eq!(text(&t, row, col - 1), "א");
        // A reset frees them all.
        t.feed("\x1bcא\u{5b8}".as_bytes());
        assert_eq!((text(&t, 0, 0), t.named), ("א\u{5b8}".into(), 1));
    }

    #[test]
    fn wide_characters_take_two_cells_and_never_leave_half() {
        let mut t = T::new();
        t.feed("a漢b".as_bytes());
        assert_eq!((t.cell(0, 1).ch(), t.cell(0, 2).ch(), t.cell(0, 3).ch()), ('漢', WIDE_TAIL, 'b'));
        assert_eq!(t.cursor(), (0, 4));
        // Over its second half, or its first: the other half is blanked.
        t.feed(b"\x1b[1;3Hx");
        assert_eq!((t.cell(0, 1).ch(), t.cell(0, 2).ch()), (' ', 'x'));
        t.feed("\x1b[1;5H字\x1b[1;5Hy".as_bytes());
        assert_eq!((t.cell(0, 4).ch(), t.cell(0, 5).ch()), ('y', ' '));
        // One that starts in the last column wraps first, its column blank.
        let mut t = T::new();
        t.feed("123456789字".as_bytes());
        assert_eq!((t.cell(0, 9).ch(), t.cell(1, 0).ch(), t.cell(1, 1).ch()), (' ', '字', WIDE_TAIL));
        assert_eq!(t.cursor(), (1, 2));
        // Ending exactly at the last column leaves the wrap pending.
        let mut t = T::new();
        t.feed("12345678字".as_bytes());
        assert_eq!((t.cell(0, 8).ch(), t.cell(0, 9).ch(), t.cursor()), ('字', WIDE_TAIL, (0, 9)));
        t.feed(b"z");
        assert_eq!(t.cell(1, 0).ch(), 'z');
        // Erasing or deleting through half a pair blanks the other half.
        let mut t = T::new();
        t.feed("漢字ab\x1b[1;2H\x1b[1X".as_bytes());
        assert_eq!((t.cell(0, 0).ch(), t.cell(0, 1).ch(), t.cell(0, 2).ch()), (' ', ' ', '字'));
        t.feed(b"\x1b[1;3H\x1b[1P");
        assert_eq!((t.cell(0, 2).ch(), t.cell(0, 3).ch()), (' ', 'a'));
        // A mark after a wide character joins it; U+FFFF is never a tail.
        let mut t = T::new();
        t.feed("か\u{3099}\u{ffff}".as_bytes());
        assert_eq!((t.cell(0, 0).ch(), t.cell(0, 1).ch(), t.cell(0, 2).ch()), ('が', WIDE_TAIL, '\u{fffd}'));
        t.feed("\r漢\u{301}".as_bytes());
        assert_eq!((text(&t, 0, 0), t.cell(0, 1).ch(), t.cursor()), ("漢\u{301}".into(), WIDE_TAIL, (0, 2)));
    }
}
