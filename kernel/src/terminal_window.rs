//! WolfTerminal as a desktop window (P5): a terminal drawn into an editable
//! compositor window, fed by the desktop's key deliveries.
//!
//! - Output from the program goes through [`TerminalWindow::write`]; only
//!   the rows that changed are redrawn and repainted.
//! - Key deliveries for this window go through the keyboard layout and the
//!   terminal's key encoding; the bytes come back for the program to read.
//! - Key codes are USB HID keyboard usages.
//!
//! Pure: no devices, no allocation. The caller owns the pixel buffer.

/// The SDK's side of a window's parts.
#[cfg(test)]
#[path = "../../user/sdk/rust/access.rs"]
mod sdk_access;
#[cfg(test)]
#[path = "desktop_input.rs"]
mod desktop_input;
#[cfg(test)]
#[path = "hid_keymap.rs"]
mod hid_keymap;
#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;
#[cfg(test)]
#[path = "desktop_shell.rs"]
mod desktop_shell;
#[cfg(test)]
#[path = "taskbar.rs"]
mod taskbar;
#[cfg(any(test, wolfos_desktop))]
#[path = "sheet.rs"]
mod sheet;
#[cfg(test)]
#[path = "question_text.rs"]
mod question_text;
#[cfg(test)]
#[path = "wolf_settings.rs"]
mod wolf_settings;
#[cfg(test)]
#[path = "launcher.rs"]
mod launcher;
#[cfg(any(test, wolfos_desktop))]
#[path = "usage.rs"]
mod usage;

#[cfg(any(test, wolfos_desktop))]
#[path = "lock_screen.rs"]
mod lock_screen;
#[cfg(test)]
#[path = "wolf_files.rs"]
mod wolf_files;
#[cfg(test)]
#[path = "wolf_editor.rs"]
mod wolf_editor;
#[cfg(test)]
#[path = "app_windows.rs"]
mod app_windows;
#[cfg(test)]
#[path = "wolfgfx.rs"]
mod wolfgfx;
#[cfg(test)]
use taskbar::window_frame;

#[cfg(not(test))]
use crate::{
    compositor, desktop_input, gfx_raster, hid_keymap, terminal, terminal_keys, terminal_render,
};
#[cfg(all(not(test), wolfos_desktop))]
use crate::{app_windows, desktop_shell, launcher, question_text, taskbar, window_frame, wolf_editor, wolf_files, wolf_settings, wolfgfx};
#[cfg(test)]
use compositor::gfx_raster;
#[cfg(test)]
use desktop_input::compositor;
#[cfg(test)]
use hid_keymap::terminal_keys;
#[cfg(test)]
use terminal_render::terminal;

use compositor::{Compositor, Error};
use desktop_input::Delivery;
use hid_keymap::{Keymap, Layout};
use terminal::Terminal;
#[cfg(not(wolfos_desktop))]
use terminal::DEFAULT_BG;
use terminal_keys::{Encoded, encode};
use terminal_render::{CELL_H, CELL_W, Renderer};
#[cfg(not(wolfos_desktop))]
use terminal_render::{PALETTE, Target};
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::paint::Painter;
#[cfg(any(test, wolfos_desktop))]
use wolfos_model::theme::{Style, Theme};

/// The size of a character shown `percent` as large: whole units at each
/// size there is.
#[cfg(any(test, wolfos_desktop))]
const fn cell(percent: u16) -> (u32, u32) {
    (CELL_W as u32 * percent as u32 / 100, CELL_H as u32 * percent as u32 / 100)
}

/// The cells of a terminal, and of WolfOS's own windows where the screen has
/// the room (ADR-0620).
#[cfg(any(test, wolfos_desktop))]
const TIGHT: (u32, u32) = (CELL_W as u32, CELL_H as u32);
#[cfg(any(test, wolfos_desktop))]
const AIRY: (u32, u32) = (8, 20);
#[cfg(any(test, wolfos_desktop))]
const CLOSE: (u32, u32) = (8, 16);
/// A terminal's cells with letters from a font (ADR-0621).
#[cfg(any(test, wolfos_desktop))]
const EVEN: (u32, u32) = (8, 16);

#[cfg(any(test, wolfos_desktop))]
const fn larger((w, h): (u32, u32), percent: u16) -> (u32, u32) {
    (w * percent as u32 / 100, h * percent as u32 / 100)
}

/// How far a press in a terminal chooses its letters.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choose {
    At,
    To,
    Word,
}

/// `NAMES`: as for a [`Terminal`].
pub struct TerminalWindow<const COLS: usize, const ROWS: usize, const NAMES: usize = { terminal::CLUSTERS }> {
    id: u32,
    term: Terminal<COLS, ROWS, NAMES>,
    renderer: Renderer,
    keys: Keymap,
    /// How large its text is, in percent (ADR-0455).
    #[cfg(any(test, wolfos_desktop))]
    zoom: u16,
    /// Its cells before that: with more room around the letters where the
    /// screen has it (ADR-0620).
    #[cfg(any(test, wolfos_desktop))]
    pitch: (u32, u32),
    /// How far its text is from its edges, across and down.
    #[cfg(any(test, wolfos_desktop))]
    inset: (u32, u32),
    /// Which part of the window it has, and how many columns there are in all
    /// if it has not all of them (ADR-0628).
    #[cfg(any(test, wolfos_desktop))]
    side: Side,
    #[cfg(any(test, wolfos_desktop))]
    all: usize,
    /// It has no pixels of its own, as in the desktop; the flavors' have.
    #[cfg(test)]
    painted: bool,
}

/// Which part of its window a terminal has.
#[cfg(any(test, wolfos_desktop))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Whole,
    Left,
    Right,
}

#[cfg(any(test, wolfos_desktop))]
impl Side {
    /// How many of `cols` columns it has; one is between the two.
    fn own(self, cols: usize) -> usize {
        let left = cols.saturating_sub(1) / 2;
        match self {
            Self::Whole => cols,
            Self::Left => left,
            Self::Right => cols.saturating_sub(1) - left,
        }
        .max(1)
    }
}

/// The part of a window `width` wide that holds `rows`, each `cell` high, if
/// there are any.
fn part(width: u32, cell: u32, rows: terminal::Rows) -> Option<gfx_raster::Rect> {
    let (first, last) = rows.ends()?;
    let y = first as u32 * cell;
    Some(gfx_raster::Rect { x: 0, y, width, height: (last as u32 + 1) * cell - y })
}

impl<const COLS: usize, const ROWS: usize, const NAMES: usize> TerminalWindow<COLS, ROWS, NAMES> {
    pub const WIDTH: u32 = (COLS * CELL_W) as u32;
    pub const HEIGHT: u32 = (ROWS * CELL_H) as u32;
    /// Pixels the window's buffer must hold.
    #[cfg(not(wolfos_desktop))]
    pub const PIXELS: usize = COLS * CELL_W * ROWS * CELL_H;

    /// Put a new terminal window on top of the desktop, drawn and focused.
    #[cfg(not(wolfos_desktop))]
    pub fn open<'a, const N: usize>(
        desktop: &mut Compositor<'a, N>,
        id: u32,
        x: i32,
        y: i32,
        pixels: &'a mut [u32],
        layout: Layout,
    ) -> Result<Self, Error> {
        if pixels.len() < Self::PIXELS {
            return Err(Error::InvalidImage);
        }
        // Opaque from the start: the background colour, then the first frame.
        pixels[..Self::PIXELS].fill(PALETTE[usize::from(DEFAULT_BG)]);
        desktop.add_editable(id, x, y, Self::WIDTH, Self::HEIGHT, pixels, true)?;
        let mut window = Self {
            id,
            term: Terminal::new(),
            renderer: Renderer::default(),
            keys: Keymap::new(layout),
            #[cfg(test)]
            zoom: 100,
            #[cfg(test)]
            pitch: TIGHT,
            #[cfg(test)]
            inset: (0, 0),
            #[cfg(test)]
            side: Side::Whole,
            #[cfg(test)]
            all: 0,
            #[cfg(test)]
            painted: false,
        };
        window.redraw(desktop)?;
        Ok(window)
    }

    /// A window on no desktop yet, built where it stays until
    /// [`open_painted`](Self::open_painted): a large one never passes
    /// through the stack, which is 256 KiB at boot.
    #[cfg(any(test, wolfos_desktop))]
    pub fn closed(slot: &mut core::mem::MaybeUninit<Self>, layout: Layout) -> &mut Self {
        use core::mem::MaybeUninit;
        let p = slot.as_mut_ptr();
        // SAFETY: `p` is valid for writes, `MaybeUninit` has its content's
        // layout, and every field are written.
        unsafe {
            Terminal::place(&mut *(&raw mut (*p).term).cast::<MaybeUninit<Terminal<COLS, ROWS, NAMES>>>());
            (&raw mut (*p).id).write(0);
            (&raw mut (*p).renderer).write(Renderer::new());
            (&raw mut (*p).keys).write(Keymap::new(layout));
            (&raw mut (*p).zoom).write(100);
            (&raw mut (*p).pitch).write(TIGHT);
            (&raw mut (*p).inset).write((0, 0));
            (&raw mut (*p).side).write(Side::Whole);
            (&raw mut (*p).all).write(0);
            #[cfg(test)]
            (&raw mut (*p).painted).write(true);
            slot.assume_init_mut()
        }
    }

    /// The same for a window small enough to pass through the stack.
    #[cfg(any(test, wolfos_desktop))]
    pub const fn small(layout: Layout) -> Self {
        Self {
            id: 0,
            term: Terminal::new(),
            renderer: Renderer::new(),
            keys: Keymap::new(layout),
            zoom: 100,
            pitch: TIGHT,
            inset: (0, 0),
            side: Side::Whole,
            all: 0,
            #[cfg(test)]
            painted: true,
        }
    }

    /// Open the window with a `cols` x `rows` part of its grid, blank. It
    /// has no pixels: [`paint`](Self::paint) draws it when it is shown
    /// (ADR-0445). `InvalidImage` for a size the terminal can't take.
    #[cfg(any(test, wolfos_desktop))]
    pub fn open_painted<const N: usize>(
        &mut self,
        desktop: &mut Compositor<'_, N>,
        id: u32,
        x: i32,
        y: i32,
        (cols, rows): (usize, usize),
    ) -> Result<(), Error> {
        self.term.reset();
        if !self.term.resize(cols, rows) {
            return Err(Error::InvalidImage);
        }
        let (width, height) = self.pixel_size();
        desktop.add_painted(id, x, y, width, height)?;
        self.id = id;
        self.renderer = Renderer::default();
        self.redraw(desktop)
    }

    /// Draw what the painter's tile shows of the window it is at.
    #[cfg(any(test, wolfos_desktop))]
    pub fn paint(&self, theme: Theme, painter: &mut Painter<'_, '_>) {
        let own = terminal_render::palette(theme);
        self.paint_on((own[0], theme, own), painter);
    }

    /// Draw it as a sheet (ADR-0620); without the fonts, as its cells.
    #[cfg(any(test, wolfos_desktop))]
    fn paint_sheet(&self, style: Style, plan: sheet::Plan<'_>, row: &dyn Fn(usize) -> sheet::Row, painter: &mut Painter<'_, '_>) {
        if !painter.has_fonts() && self.pitch == TIGHT {
            return self.paint(style.theme, painter);
        }
        let inset = self.inset.1;
        if inset != 0 {
            let ((w, h), t) = (self.pixel_size(), style.tokens());
            let pane = plan.pane.as_ref().map_or(0, |pane| pane.cols as u32 * self.cell().0);
            for top in [0, (h - inset) as i32] {
                painter.fill(0, top, w, inset, t.surface);
                painter.fill(0, top, pane, inset, t.sunk);
                painter.fill(pane as i32 - 1, top, 1, inset, t.line);
            }
            painter.enter_part(0, inset as i32, w, h - 2 * inset);
        }
        painter.zoom(self.zoom);
        sheet::paint(&self.term, self.pitch, self.term.size().0 as u32 * self.pitch.0, style, plan, row, painter);
    }

    /// The same with a colour for its black background.
    #[cfg(any(test, wolfos_desktop))]
    fn paint_on(&self, ground: (u32, Theme, &[u32; 16]), painter: &mut Painter<'_, '_>) {
        let (x, y) = self.inset;
        if (x, y) != (0, 0) {
            let (w, h) = self.pixel_size();
            for (left, top, wide, high) in [(0, 0, w, y), (0, h - y, w, y), (0, y, x, h - 2 * y), (w - x, y, x, h - 2 * y)] {
                painter.fill(left as i32, top as i32, wide, high, ground.0);
            }
            if self.side == Side::Whole {
                painter.enter_part(x as i32, y as i32, w - 2 * x, h - 2 * y);
            }
        }
        if self.side != Side::Whole {
            let ((cols, _), cell, (_, h)) = (self.term.size(), self.cell().0, self.pixel_size());
            painter.enter_part((x + self.before() as u32 * cell) as i32, y as i32, cols as u32 * cell, h - 2 * y);
        }
        painter.zoom(self.zoom);
        terminal_render::paint(&self.term, self.renderer.cursor(), ground, self.pitch, painter);
    }

    #[cfg(test)]
    pub fn id(&self) -> u32 {
        self.id
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn terminal(&self) -> &Terminal<COLS, ROWS, NAMES> {
        &self.term
    }

    #[cfg(any(test, wolfos_desktop))]
    pub fn keymap(&mut self) -> &mut Keymap {
        &mut self.keys
    }

    /// Show what the program wrote.
    pub fn write<const N: usize>(
        &mut self,
        desktop: &mut Compositor<'_, N>,
        bytes: &[u8],
    ) -> Result<(), Error> {
        self.term.feed(bytes);
        self.redraw(desktop)
    }

    /// Write all of it anew, and have only rows drawn again that are others
    /// now; beside one that is blank now or was, the next ones too, where a
    /// card may end.
    #[cfg(any(test, wolfos_desktop))]
    pub fn rewrite<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, bytes: &[u8]) -> Result<(), Error> {
        let rows = self.term.size().1;
        let mut before = [None; ROWS];
        for (row, print) in before.iter_mut().enumerate().take(rows) {
            *print = self.term.mark_of(row);
        }
        let waits = self.term.take_dirty();
        self.term.feed(bytes);
        for (row, before) in before.iter().enumerate().take(rows) {
            self.term.set_dirty(row, waits.has(row) || before.is_none() || *before != self.term.mark_of(row));
        }
        for (row, before) in before.iter().enumerate().take(rows) {
            if before.map(|(any, _)| any) != self.term.mark_of(row).map(|(any, _)| any) {
                for beside in row.saturating_sub(1)..(row + 2).min(rows) {
                    self.term.set_dirty(beside, true);
                }
            }
        }
        self.redraw(desktop)
    }

    /// Show older lines, or newer ones for less than none (ADR-0550).
    #[cfg(any(test, wolfos_desktop))]
    pub fn look_back<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, lines: isize) -> Result<(), Error> {
        if self.term.look_back(lines) { self.redraw(desktop) } else { Ok(()) }
    }

    /// Choose the letters from a place on, or up to it (ADR-0553).
    #[cfg(any(test, wolfos_desktop))]
    pub fn choose<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, (row, col): (i32, i32), reach: Choose) -> Result<(), Error> {
        let (cols, rows) = self.term.size();
        let (row, col) = (row.clamp(0, rows as i32 - 1) as usize, col.clamp(0, cols as i32 - 1) as usize);
        match reach {
            Choose::At => self.term.choose(row, col, false),
            Choose::To => self.term.choose(row, col, true),
            Choose::Word => self.term.choose_word(row, col),
        }
        self.redraw(desktop)
    }

    /// Choose and show a place where a word is (ADR-0556): which one, of how many.
    #[cfg(any(test, wolfos_desktop))]
    pub fn find<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, word: &[char], look: terminal::Seek) -> Result<(usize, usize), Error> {
        let found = self.term.find(word, look);
        self.redraw(desktop)?;
        Ok(found)
    }

    /// Choose nothing; whether anything was.
    #[cfg(any(test, wolfos_desktop))]
    pub fn choose_none<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>) -> Result<bool, Error> {
        let was = self.term.choose_none();
        self.redraw(desktop)?;
        Ok(was)
    }

    /// Keep what leaves the top in `past`.
    #[cfg(any(test, wolfos_desktop))]
    pub fn keep_in(&mut self, past: &'static mut terminal::Past) {
        self.term.keep_in(past);
    }

    /// Mark the rows that changed for repaint, drawn into the window if it
    /// has pixels.
    fn redraw<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>) -> Result<(), Error> {
        #[cfg(test)]
        if !self.painted {
            return self.draw(desktop);
        }
        #[cfg(any(test, wolfos_desktop))]
        return match part(self.pixel_size().0, self.cell().1, self.renderer.changes(&mut self.term)) {
            Some(part) => desktop.changed(self.id, gfx_raster::Rect { y: part.y + self.inset.1, ..part }),
            None => Ok(()),
        };
        #[cfg(not(any(test, wolfos_desktop)))]
        self.draw(desktop)
    }

    #[cfg(not(wolfos_desktop))]
    fn draw<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>) -> Result<(), Error> {
        let (w, h) = self.pixel_size();
        let (term, renderer) = (&mut self.term, &mut self.renderer);
        desktop.edit(self.id, |pixels, width| {
            let mut target = Target {
                width: w as usize,
                height: h as usize,
                pitch: width as usize,
                pixels,
            };
            let frame = renderer
                .frame(term, &mut target)
                .expect("the window is exactly the terminal's size");
            part(w, CELL_H as u32, frame.rows)
        })?;
        Ok(())
    }

    /// The window's size in pixels: its grid in use, which `resize` changes.
    pub fn pixel_size(&self) -> (u32, u32) {
        let ((cols, rows), (w, h)) = (self.term.size(), self.cell());
        #[cfg(any(test, wolfos_desktop))]
        let cols = if self.side == Side::Whole { cols } else { self.all };
        #[cfg(any(test, wolfos_desktop))]
        return (cols as u32 * w + 2 * self.inset.0, rows as u32 * h + 2 * self.inset.1);
        #[cfg(not(any(test, wolfos_desktop)))]
        (cols as u32 * w, rows as u32 * h)
    }

    /// The row and column at a place of the window; before the first they
    /// are less than 0.
    #[cfg(any(test, wolfos_desktop))]
    fn at(&self, x: i32, y: i32) -> (i32, i32) {
        let (w, h) = self.cell();
        ((y - self.inset.1 as i32).div_euclid(h.max(1) as i32), (x - self.inset.0 as i32).div_euclid(w.max(1) as i32) - self.before() as i32)
    }

    /// Columns of the window before its first.
    #[cfg(any(test, wolfos_desktop))]
    fn before(&self) -> usize {
        if self.side == Side::Right { self.all - self.term.size().0 } else { 0 }
    }

    /// Have one part of the window, or all of it, whose size stays.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_side(&mut self, side: Side) {
        let (cols, rows) = self.whole();
        if self.side != side {
            (self.side, self.all) = (side, cols);
            self.term.resize(side.own(cols), rows);
            self.renderer = Renderer::default();
        }
    }

    /// Columns and rows of all the window.
    #[cfg(any(test, wolfos_desktop))]
    pub fn whole(&self) -> (usize, usize) {
        let (cols, rows) = self.term.size();
        (if self.side == Side::Whole { cols } else { self.all }, rows)
    }

    /// Where the cursor's cell is in the window, and how large it is.
    #[cfg(any(test, wolfos_desktop))]
    fn cursor_at(&self) -> gfx_raster::Rect {
        let ((row, col), (width, height)) = (self.term.cursor(), self.cell());
        gfx_raster::Rect { x: self.inset.0 + (self.before() + col) as u32 * width, y: self.inset.1 + row as u32 * height, width, height }
    }

    /// The size of one of its characters.
    pub fn cell(&self) -> (u32, u32) {
        #[cfg(any(test, wolfos_desktop))]
        return larger(self.pitch, self.zoom);
        #[cfg(not(any(test, wolfos_desktop)))]
        (CELL_W as u32, CELL_H as u32)
    }

    /// Show its text `percent` as large. The window takes the size its grid
    /// then has.
    #[cfg(any(test, wolfos_desktop))]
    pub fn set_zoom<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, percent: u16) -> Result<(), Error> {
        self.set_cell(desktop, self.pitch, percent)
    }

    /// The same with cells of another size.
    #[cfg(any(test, wolfos_desktop))]
    fn set_cell<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, pitch: (u32, u32), percent: u16) -> Result<(), Error> {
        self.set_paper(desktop, pitch, percent, self.inset)
    }

    /// The same with another room between the text and the edges.
    #[cfg(any(test, wolfos_desktop))]
    fn set_paper<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>, pitch: (u32, u32), percent: u16, inset: (u32, u32)) -> Result<(), Error> {
        let before = (self.pitch, self.zoom, self.inset);
        if before == (pitch, percent, inset) {
            return Ok(());
        }
        (self.pitch, self.zoom, self.inset) = (pitch, percent, inset);
        let (w, h) = self.pixel_size();
        if let Err(error) = desktop.resize_painted(self.id, w, h) {
            (self.pitch, self.zoom, self.inset) = before;
            return Err(error);
        }
        self.renderer = Renderer::default();
        self.redraw(desktop)
    }

    /// Take the place of `other`, which had this window until now: its size,
    /// its letters, and the keys that are held.
    #[cfg(any(test, wolfos_desktop))]
    pub fn stand_for(&mut self, other: &Self) {
        (self.id, self.pitch, self.zoom, self.inset) = (other.id, other.pitch, other.zoom, other.inset);
        self.keys = other.keys.clone();
        let (cols, rows) = other.whole();
        self.all = cols;
        if self.term.size() != (self.side.own(cols), rows) {
            self.term.resize(self.side.own(cols), rows);
        }
        self.renderer = Renderer::default();
    }

    /// Empty, with nothing kept of what left the top.
    #[cfg(any(test, wolfos_desktop))]
    pub fn clean(&mut self) {
        self.term.reset();
    }

    /// Columns and rows in use.
    #[cfg(any(test, wolfos_desktop))]
    pub fn grid(&self) -> (usize, usize) {
        self.term.size()
    }

    /// Use a `cols` x `rows` grid, at most `COLS` x `ROWS`: the window
    /// takes the new size, which must be a painted one. False, with nothing
    /// changed, for a size the terminal can't take.
    #[cfg(any(test, wolfos_desktop))]
    pub fn resize<const N: usize>(
        &mut self,
        desktop: &mut Compositor<'_, N>,
        cols: usize,
        rows: usize,
    ) -> Result<bool, Error> {
        if self.whole() == (cols, rows) {
            return Ok(true);
        }
        let before = (self.term.size(), self.all);
        if !self.term.resize(self.side.own(cols), rows) {
            return Ok(false);
        }
        self.all = cols;
        let (w, h) = self.pixel_size();
        if let Err(error) = desktop.resize_painted(self.id, w, h) {
            self.term.resize(before.0.0, before.0.1);
            self.all = before.1;
            return Err(error);
        }
        self.renderer = Renderer::default();
        self.redraw(desktop)?;
        Ok(true)
    }

    /// A delivery from the desktop. Key presses for this window come back
    /// as the bytes the program reads; anything else gives nothing.
    pub fn deliver(&mut self, delivery: Delivery) -> Option<Encoded> {
        let Delivery::Key { id, code, down } = delivery else {
            return None;
        };
        if id != self.id {
            return None;
        }
        let usage = u16::try_from(code).ok()?;
        let first = self.keys.key(usage, down);
        // After a dead key, the key that didn't compose comes second.
        let second = self.keys.pending();
        let cursor = self.term.application_cursor();
        let mut bytes = encode(first?.0, first?.1, cursor);
        if let Some((key, mods)) = second {
            // `^` is one byte and no key encodes to more than seven.
            bytes = bytes.then(&encode(key, mods, cursor))?;
        }
        (!bytes.as_bytes().is_empty()).then_some(bytes)
    }
}

/// A fixed desktop session for the emulator smoke: a panel and a terminal
/// window, a click away from the terminal and back, then a line typed on
/// Turkish Q into a program that echoes it and answers. Every step is
/// composed incrementally, the way a real desktop repaints.
#[cfg(any(
    test,
    feature = "qemu-stdvga-desktop-terminal-smoke",
    feature = "ps2-desktop-terminal-smoke",
    feature = "usb-desktop-terminal-smoke"
))]
pub mod scene {
    use super::TerminalWindow;
    use super::compositor::{Compositor, Error};
    use super::desktop_input::{Event, RouteError, Router};
    use super::gfx_raster::{Surface, scene::Fnv};
    use super::hid_keymap::Layout;

    pub const WIDTH: u32 = 320;
    pub const HEIGHT: u32 = 200;
    pub const BACKGROUND: u32 = 0xff20_1c2c;
    pub const SCREEN_PIXELS: usize = (WIDTH * HEIGHT) as usize;

    pub const PANEL_ID: u32 = 1;
    /// x, y, width, height.
    pub const PANEL: (i32, i32, u32, u32) = (12, 14, 150, 90);
    pub const PANEL_PIXELS: usize = (PANEL.2 * PANEL.3) as usize;

    pub const TERMINAL_ID: u32 = 7;
    pub const COLS: usize = 30;
    pub const ROWS: usize = 10;
    /// Clusters of several characters it shows at once. The session is built
    /// on the boot stack, which has no room for the table of a large window.
    const NAMES: usize = 32;
    pub type Term = TerminalWindow<COLS, ROWS, NAMES>;
    pub const TERMINAL_AT: (i32, i32) = (110, 70);
    pub const TERMINAL_PIXELS: usize = Term::PIXELS;

    const MOVE_KEY: u32 = 0xe3;
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    const SHIFT: u32 = 0xe1;
    const PROMPT: &[u8] = b"\x1b[1;32mwolf\x1b[m:~$ ";
    /// What the program says once it has read a line.
    const ANSWER: &[u8] = b"merhaba, d\xc3\xbcnya\r\n";

    /// Turkish Q: "İş çağı", a stray "x" rubbed out, then Enter.
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    const TYPED: [(u32, bool); 22] = [
        (SHIFT, true),
        (0x34, true),
        (0x34, false),
        (SHIFT, false),
        (0x33, true),
        (0x33, false),
        (0x2c, true),
        (0x2c, false),
        (0x37, true),
        (0x37, false),
        (0x04, true),
        (0x04, false),
        (0x2f, true),
        (0x2f, false),
        (0x0c, true),
        (0x0c, false),
        (0x1b, true),
        (0x1b, false),
        (0x2a, true),
        (0x2a, false),
        (0x28, true),
        (0x28, false),
    ];

    /// The bytes the program reads.
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    pub const READ: &[u8] = "İş çağıx\x7f\r".as_bytes();
    /// The screen after the session, composed incrementally.
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    pub const FNV: u64 = 0xbbd8_6d71_ccf5_fa79;
    /// Pixels written by every incremental repaint together, the first
    /// full one included.
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    pub const WRITTEN: u64 = 148_600;
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    pub const REPAINTS: u32 = 13;

    #[derive(Debug)]
    pub enum SceneError {
        Compositor(Error),
        Route(RouteError),
        /// The program read something other than `READ`.
        Read,
    }

    impl SceneError {
        /// The layer that refused and its own error, for a failure line.
        pub fn cause(&self) -> (&'static str, &dyn core::fmt::Debug) {
            match self {
                Self::Compositor(error) => ("compositor", error),
                Self::Route(error) => ("route", error),
                Self::Read => ("read", &()),
            }
        }
    }

    impl From<Error> for SceneError {
        fn from(error: Error) -> Self {
            Self::Compositor(error)
        }
    }

    impl From<RouteError> for SceneError {
        fn from(error: RouteError) -> Self {
            Self::Route(error)
        }
    }

    pub struct Played {
        pub read_len: u32,
        pub read_fnv: u64,
        /// The screen as the incremental repaints left it.
        pub fnv: u64,
        /// The same desktop repainted in full afterwards.
        pub full_fnv: u64,
        pub written: u64,
        pub repaints: u32,
    }

    fn screen_fnv(screen: &[u32]) -> u64 {
        let mut hash = Fnv::new();
        for pixel in screen {
            hash.bytes(&pixel.to_le_bytes());
        }
        hash.0
    }

    pub fn bytes_fnv(bytes: &[u8]) -> u64 {
        let mut hash = Fnv::new();
        hash.bytes(bytes);
        hash.0
    }

    /// A panel with diagonal stripes, so a wrong offset shows.
    fn paint_panel(pixels: &mut [u32]) {
        let (w, h) = (PANEL.2, PANEL.3);
        for y in 0..h {
            for x in 0..w {
                let stripe = if (x + y) / 6 % 2 == 0 { 0x30 } else { 0x00 };
                pixels[(y * w + x) as usize] =
                    0xff00_0000 | ((40 + x * 120 / w) << 16) | ((60 + stripe) << 8) | (90 + y);
            }
        }
    }

    /// The desktop of the session: the panel, the terminal window, the
    /// router, and a program that echoes what it reads and answers a line.
    /// Each step is composed incrementally into a caller-owned screen.
    pub struct Session<'a> {
        desktop: Compositor<'a, 4>,
        term: Term,
        router: Router,
        read: [u8; 32],
        len: usize,
        written: u64,
        repaints: u32,
    }

    impl<'a> Session<'a> {
        /// The panel and the terminal window with its prompt, not composed.
        pub fn open(panel: &'a mut [u32], terminal: &'a mut [u32]) -> Result<Self, SceneError> {
            if panel.len() < PANEL_PIXELS {
                return Err(SceneError::Compositor(Error::InvalidImage));
            }
            paint_panel(panel);
            let mut desktop = Compositor::<4>::new(WIDTH, HEIGHT, BACKGROUND)?;
            let (x, y, w, h) = PANEL;
            desktop.add(PANEL_ID, x, y, w, h, &panel[..PANEL_PIXELS], true)?;
            let (tx, ty) = TERMINAL_AT;
            let mut term = Term::open(
                &mut desktop,
                TERMINAL_ID,
                tx,
                ty,
                terminal,
                Layout::TurkishQ,
            )?;
            term.write(&mut desktop, PROMPT)?;
            Ok(Self {
                desktop,
                term,
                router: Router::new(MOVE_KEY),
                read: [0; 32],
                len: 0,
                written: 0,
                repaints: 0,
            })
        }

        /// Repaint what changed. `screen` is WIDTH x HEIGHT with no padding.
        pub fn compose(&mut self, screen: &mut [u32]) -> Result<(), Error> {
            let mut target = Surface {
                width: WIDTH,
                height: HEIGHT,
                pitch: WIDTH,
                color: screen.get_mut(..SCREEN_PIXELS).ok_or(Error::InvalidImage)?,
                depth: None,
            };
            if let Some(repaint) = self.desktop.compose(&mut target)? {
                self.written += repaint.pixels_written;
                self.repaints += 1;
            }
            Ok(())
        }

        fn click(&mut self, x: i32, y: i32) -> Result<(), RouteError> {
            self.router
                .handle(&mut self.desktop, Event::PointerTo { x, y })?;
            for down in [true, false] {
                self.router
                    .handle(&mut self.desktop, Event::Button { button: 0, down })?;
            }
            Ok(())
        }

        /// Move the pointer to `(x, y)`, repainting whatever that changes.
        #[cfg(any(test, feature = "usb-desktop-pointer-smoke", wolfos_desktop))]
        pub fn pointer_to(&mut self, x: i32, y: i32, screen: &mut [u32]) -> Result<(), SceneError> {
            self.router
                .handle(&mut self.desktop, Event::PointerTo { x, y })?;
            self.compose(screen)?;
            Ok(())
        }

        /// Press or release pointer button `button` (0 is the primary) where
        /// the pointer is, repainting whatever that changes: a press on a
        /// window raises and focuses it.
        #[cfg(any(test, feature = "usb-desktop-pointer-smoke", wolfos_desktop))]
        pub fn button(&mut self, button: u8, down: bool, screen: &mut [u32]) -> Result<(), SceneError> {
            self.router
                .handle(&mut self.desktop, Event::Button { button, down })?;
            self.compose(screen)?;
            Ok(())
        }

        /// The window that keys go to.
        #[cfg(any(test, feature = "usb-desktop-pointer-smoke", wolfos_desktop))]
        pub fn focused(&self) -> Option<u32> {
            self.desktop.focused()
        }

        /// Incremental repaints so far.
        #[cfg(any(test, feature = "usb-desktop-pointer-smoke", wolfos_desktop))]
        pub fn repaints(&self) -> u32 {
            self.repaints
        }

        /// Click the panel, check that a key pressed then is not the
        /// terminal's, and click back into the terminal.
        pub fn focus_terminal(&mut self, screen: &mut [u32]) -> Result<(), SceneError> {
            let (x, y, _, _) = PANEL;
            self.click(x + 20, y + 20)?;
            self.compose(screen)?;
            for down in [true, false] {
                let stray = self
                    .router
                    .handle(&mut self.desktop, Event::Key { code: 0x04, down })?;
                if stray.and_then(|d| self.term.deliver(d)).is_some() {
                    return Err(SceneError::Read);
                }
            }
            // Back to the terminal, where the panel doesn't cover it.
            let (tx, ty) = TERMINAL_AT;
            self.click(tx + 120, ty + 60)?;
            self.compose(screen)?;
            Ok(())
        }

        /// One key press or release (a USB HID usage). Returns how many
        /// bytes the program read; the screen is repainted only then.
        pub fn key(
            &mut self,
            code: u32,
            down: bool,
            screen: &mut [u32],
        ) -> Result<usize, SceneError> {
            let delivery = self
                .router
                .handle(&mut self.desktop, Event::Key { code, down })?;
            let Some(bytes) = delivery.and_then(|d| self.term.deliver(d)) else {
                return Ok(0);
            };
            let bytes = bytes.as_bytes();
            for &byte in bytes {
                *self.read.get_mut(self.len).ok_or(SceneError::Read)? = byte;
                self.len += 1;
                match byte {
                    b'\r' => {
                        self.term.write(&mut self.desktop, b"\r\n")?;
                        self.term.write(&mut self.desktop, ANSWER)?;
                        self.term.write(&mut self.desktop, PROMPT)?;
                    }
                    0x7f => self.term.write(&mut self.desktop, b"\x08 \x08")?,
                    _ => {}
                }
            }
            if bytes != b"\r" && bytes != b"\x7f" {
                self.term.write(&mut self.desktop, bytes)?;
            }
            self.compose(screen)?;
            Ok(bytes.len())
        }

        /// Everything the program has read so far.
        pub fn read(&self) -> &[u8] {
            &self.read[..self.len]
        }

        /// Hash the screen, then repaint the same desktop in full, which
        /// must agree. The full repaint is not counted in `written`.
        pub fn finish(mut self, screen: &mut [u32]) -> Result<Played, SceneError> {
            let screen = screen
                .get_mut(..SCREEN_PIXELS)
                .ok_or(SceneError::Compositor(Error::InvalidImage))?;
            let fnv = screen_fnv(screen);
            self.desktop.damage_all();
            let mut target = Surface {
                width: WIDTH,
                height: HEIGHT,
                pitch: WIDTH,
                color: screen,
                depth: None,
            };
            self.desktop.compose(&mut target)?;
            Ok(Played {
                read_len: self.len as u32,
                read_fnv: bytes_fnv(self.read()),
                fnv,
                full_fnv: screen_fnv(screen),
                written: self.written,
                repaints: self.repaints,
            })
        }
    }

    /// Play the scripted session. `screen` is WIDTH x HEIGHT with no padding.
    #[cfg(any(test, feature = "qemu-stdvga-desktop-terminal-smoke", wolfos_desktop))]
    pub fn play(
        screen: &mut [u32],
        panel: &mut [u32],
        terminal: &mut [u32],
    ) -> Result<Played, SceneError> {
        if screen.len() < SCREEN_PIXELS {
            return Err(SceneError::Compositor(Error::InvalidImage));
        }
        let mut session = Session::open(panel, terminal)?;
        session.compose(screen)?;
        session.focus_terminal(screen)?;
        for (code, down) in TYPED {
            session.key(code, down, screen)?;
        }
        if session.read() != READ {
            return Err(SceneError::Read);
        }
        session.finish(screen)
    }
}

/// The desktop the normal kernel shows after boot (ADR-0328): a status
/// bar and the WolfShell terminal, both compositor windows, with keys
/// routed by the desktop to the focused window and the terminal's bytes
/// run by [`desktop_shell::Shell`]. Composed into a caller-owned screen;
/// what changed comes back as one rectangle for scanout.
#[cfg(any(test, wolfos_desktop))]
pub mod desk {
    use super::{CELL_H, CELL_W, TerminalWindow};
    use super::compositor::{Changes, Compositor, Error, MAX_OFFSET};
    use super::desktop_input::{Delivery, Event, RouteError, Router};
    use super::desktop_shell::{Action, App, CORES, CoreState, CoreTicks, DevicePlace, Facts, Installed, KeyLayout, NoProcesses, Priority, ProcInfo, ProcState, Processes, Programs, Reply, Shell, Spaced, sensor_lines};
    use super::gfx_raster::Rect;
    use core::cell::RefCell;
    use wolfos_model::paint::{Covers, Glyphs, Map, Painter, detailed};
    use super::hid_keymap::{CAPS_LOCK, Layout};
    use super::usage::{self, List, Usage};
    use super::launcher::{self, Choice, Entry, Menu};
    use super::taskbar::{self, State};
    use super::window_frame::{self, OFFSET, Part};
    use super::question_text;
    use super::wolf_editor::{self, Editor, Reach};
    use super::wolf_files::{self, Files, Pick};
    use super::wolf_settings::{self, Change, Guard, NetNow, Settings, Task};
    #[cfg(test)]
    use wolfos_model::habits::Habits;
    use wolfos_model::habits::{Shade, KEYS, OPENS, Opener};
    use wolfos_model::file_seal::Kind as Seals;
    use wolfos_model::net_policy::{self, Name, Policy};
    use wolfos_model::overview::{self, Grid};
    use wolfos_model::power_sensors::Flow;
    use super::app_windows::{self, AppWindows};
    use super::wolfgfx;
    use super::{Keymap, Side, encode};
    use wolfos_model::civil_time::{local, Civil};
    use wolfos_model::console_input::{self, Console};
    use wolfos_model::input_method::{self, InputMethod, Lists, Stroke, Taken};
    use wolfos_model::access_tree::{self, Role, Tree};
    use wolfos_model::words::{Reader, Words};
    use super::terminal_keys::Key;
    use wolfos_model::display_layout;
    use wolfos_model::display_viewport::{self, Area as PixelArea, Viewport};
    use wolfos_model::png;
    use wolfos_model::screenshot::{Shot, What};
    use wolfos_model::write_behind::Progress;
    use wolfos_model::boot_slots::SlotState;
    use wolfos_model::system_disk::{self, Slot};
    use wolfos_model::screen_modes::{self, Info, SCREENS, Trial, Verdict};
    use wolfos_model::device_manager::Dma;
    use wolfos_model::device_profile::Profile;
    use wolfos_model::theme::{SHADOW_REACH, Style, Theme};
    use super::sheet::{self, Mark, Plan, Row};
    use wolfos_model::{bluetooth_page, usb_ledger};
    use wolfos_model::comfort::{Edges, Filter, Ink, Patience};
    use wolfos_model::ease::{Ease, Sticky};
    use wolfos_model::icons::Icon;
    use wolfos_model::typeset::Letters;
    use wolfos_model::paint::shape::{POINT, clear};
    use wolfos_model::lens::{self, Glass, Look, ZOOMS};
    use wolfos_model::narrator::{Kind, Narrator, Place, lines};
    use wolfos_model::snap::{self, Next, Way, Zone};
    use wolfos_model::motion::{Area, Glide, Pace, Slip, Step};
    use wolfos_model::notices::{self, Notices};
    use wolfos_model::questions::{self, Question, Questions};
    use wolfos_model::arrangement::{self, Stood, Watch};
    use wolfos_model::spaces::{self, MOST, Spaces};
    use wolfos_model::speech::{Language, Speaker};
    use wolfos_model::desk_words as words;
    use wolfos_model::screen_keys;
    use wolfos_model::vault::{self, Asking, Purpose, Record, Verdict as Tried, Work};
    use super::lock_screen;
    use wolfos_model::screen_setup::{self, LETTERS, Setup, TYPE, Turn};
    use wolfos_model::{wolfgpu, wolfgpu_memory};

    /// The logical canvas is bounded independently of the physical mode.
    pub use wolfos_model::display_viewport::{MAX_WIDTH, MAX_HEIGHT};
    #[cfg(test)]
    use wolfos_model::display_viewport::{MIN_WIDTH, MIN_HEIGHT};
    /// Behind the windows where nothing is drawn there: the dark theme's.
    pub const BACKGROUND: u32 = Theme::Dark.tokens().ground;

    pub const STATUS_ID: u32 = 1;
    pub const TERMINAL_ID: u32 = 2;
    pub const MONITOR_ID: u32 = 3;
    pub const SETTINGS_ID: u32 = 4;
    pub const TASKBAR_ID: u32 = 5;
    /// The launcher's menu, above the taskbar's Wolf button.
    pub const LAUNCHER_ID: u32 = 6;
    pub const FILES_ID: u32 = 7;
    pub const EDITOR_ID: u32 = 8;
    /// The words an input method offers, beside the cursor (ADR-0452).
    pub const INPUT_ID: u32 = 40;
    /// What the screen reader says, above the taskbar (ADR-0460).
    pub const CAPTION_ID: u32 = 41;
    /// The keyboard on the screen, right above the taskbar (ADR-0512).
    pub const BOARD_ID: u32 = 48;
    /// The outline of where a window moved now would go (ADR-0493).
    pub const SNAP_IDS: [u32; 4] = [42, 43, 44, 45];
    /// All open windows side by side (ADR-0495).
    pub const VIEW_ID: u32 = 46;
    /// No window: what the screen reader calls the passphrase's place.
    const ASKING: u32 = 45;
    pub const PANEL_ID: u32 = 47;
    /// What a program asks of the person (ADR-0536).
    pub const QUESTION_ID: u32 = 49;
    /// A picture of the window whose button the pointer rests on (ADR-0628).
    pub const PREVIEW_ID: u32 = 50;
    /// A frame's window id is its application window's plus this.
    pub const FRAME: u32 = 10;
    /// Windows that Ring 3 programs own (ADR-0349), one per
    /// `app_windows` slot.
    pub const PROGRAM_IDS: [u32; app_windows::SLOTS] = [9, 20, 21, 22];
    /// The applications, in Alt-Tab and taskbar order: the desktop's own,
    /// then the programs' windows.
    pub const APPS: [u32; 5 + app_windows::SLOTS] = [
        TERMINAL_ID, MONITOR_ID, SETTINGS_ID, FILES_ID, EDITOR_ID,
        PROGRAM_IDS[0], PROGRAM_IDS[1], PROGRAM_IDS[2], PROGRAM_IDS[3],
    ];
    /// Every window the desk keeps: each application's and its frame, the
    /// status bar, the taskbar, the launcher, the input method, the screen
    /// reader, the keyboard on the screen, an outline, the task view and a
    /// program's question.
    const WINDOWS: usize = 2 * APPS.len() + 10 + SNAP_IDS.len();
    /// The pixels each program window has at least.
    pub const PROGRAM_PIXELS: usize = (app_windows::SURE_W * app_windows::SURE_H) as usize;
    /// A program window's pixels as a WolfGPU surface: the whole buffer,
    /// whatever size and detail the window shows.
    const fn surface(pixels: usize) -> wolfgpu::Kind {
        // As rows of the longest there can be: 192 to 3072 of them.
        wolfgpu::Kind::Surface { width: wolfgpu::MAX_SIDE, height: (pixels / wolfgpu::MAX_SIDE as usize) as u16 }
    }
    /// Images programs keep in WolfGPU (ADR-0382): this many at once among
    /// all programs, each at most `IMAGE_SIDE` on a side.
    pub const IMAGES: usize = 32;
    pub const IMAGE_SIDE: u32 = 256;
    /// WolfGPU graphics memory for images (ADR-0389): one pool every image
    /// takes a range of, as large as `LARGE_IMAGES` of the largest; twelve
    /// of those fill the largest window (ADR-0443).
    const LARGE_IMAGES: usize = 16;
    pub const IMAGE_POOL: usize = LARGE_IMAGES * (IMAGE_SIDE * IMAGE_SIDE) as usize;
    /// Image ranges start on 64-pixel (256-byte) boundaries.
    pub const IMAGE_ALIGN: u32 = 64;
    /// Blocks the pool can be in: every image's range with a free one on
    /// each side at worst.
    pub const IMAGE_BLOCKS: usize = 2 * IMAGES + 1;
    /// The image pool's ledger, kept beside its pixels.
    pub type ImageMemory = wolfgpu_memory::Memory<IMAGE_BLOCKS>;
    /// What one process may hold in WolfGPU: a surface for each window
    /// slot and the whole image pool.
    const fn gpu_quota(surface: wolfgpu::Kind) -> u64 {
        surface.bytes() * app_windows::SLOTS as u64 + 4 * IMAGE_POOL as u64
    }
    /// What a program window shows before it draws.
    const PROGRAM_BACKGROUND: u32 = 0xff20_2028;

    /// WolfTerminal's grid when it opens.
    pub const COLS: usize = 100;
    pub const ROWS: usize = 40;
    /// The largest grid: the whole work area of the largest desktop.
    pub const MAX_COLS: usize = ((MAX_WIDTH - 2 * window_frame::BORDER) as usize) / CELL_W;
    pub const MAX_ROWS: usize =
        ((MAX_HEIGHT - BELOW_STATUS - taskbar::HEIGHT - window_frame::TITLE_H - window_frame::GRIP) as usize) / CELL_H;
    /// The smallest grid a resize leaves.
    pub const MIN_COLS: usize = 20;
    pub const MIN_ROWS: usize = 5;
    pub type Term = TerminalWindow<MAX_COLS, MAX_ROWS>;
    /// Clusters for the windows that show little but WolfOS's own words.
    const FEW: usize = 16;
    pub type Status = TerminalWindow<COLS, 2, FEW>;
    pub const MONITOR_COLS: usize = 34;
    pub const MONITOR_ROWS: usize = 17;
    /// Processes WolfMonitor lists, one a row.
    const MONITOR_PROCS: usize = 4;
    /// Rows of its first page that tell a share, its first process, and where
    /// its values begin.
    const MEMORY_ROW: usize = 1;
    const VOLUME_ROW: usize = 9;
    const PROCESS_ROW: usize = MONITOR_ROWS - MONITOR_PROCS;
    const MONITOR_VALUES: usize = 15;
    pub type Monitor = TerminalWindow<MONITOR_COLS, MONITOR_ROWS, FEW>;
    pub const SETTINGS_COLS: usize = wolf_settings::COLS;
    pub const SETTINGS_ROWS: usize = wolf_settings::HEIGHT;
    pub type SettingsWindow = TerminalWindow<SETTINGS_COLS, SETTINGS_ROWS>;
    pub type LauncherWindow = TerminalWindow<{ launcher::COLS }, { launcher::ROWS }, FEW>;
    /// The panel (ADR-0499): the quick settings, the notices below them, and
    /// all of the one chosen.
    const PANEL_COLS: usize = 46;
    const PANEL_NOTICES: usize = 8;
    const PANEL_WHOLE: usize = 3;
    /// Its first notice's row, below the titles and the clearing row.
    const PANEL_FIRST: usize = 3 + wolf_settings::QUICK.len();
    const PANEL_ROWS: usize = PANEL_FIRST + PANEL_NOTICES + PANEL_WHOLE;
    type PanelWindow = TerminalWindow<PANEL_COLS, PANEL_ROWS, FEW>;
    type QuestionWindow = TerminalWindow<{ question_text::COLS }, { question_text::ROWS }, FEW>;
    /// A press on a question that came up just now was meant for what lay
    /// there before.
    const QUESTION_TICKS: u64 = 75;
    /// What is being written, and a page of what it could be.
    pub const INPUT_COLS: usize = 44;
    pub const INPUT_ROWS: usize = 1 + input_method::PAGE;
    /// Around its rows, inside its edge; the launcher's and the caption's too.
    const INPUT_MARGIN: i32 = 4;
    /// The screen reader's words, twice as large as other text.
    const CAPTION_COLS: usize = 120;
    const CAPTION_ROWS: usize = 2;
    const CAPTION_ZOOM: u16 = 200;
    const CAPTION_H: u32 = CAPTION_ROWS as u32 * super::cell(CAPTION_ZOOM).1 + 2 * INPUT_MARGIN as u32;
    type CaptionWindow = TerminalWindow<CAPTION_COLS, CAPTION_ROWS, 64>;
    /// Choices of an input method are never smaller than this, in percent:
    /// they are told apart by small strokes.
    const INPUT_ZOOM: u16 = 150;
    type InputWindow = TerminalWindow<INPUT_COLS, INPUT_ROWS, FEW>;
    const SETTINGS_FRAME: (u32, u32) = window_frame::outer(SettingsWindow::WIDTH, SettingsWindow::HEIGHT);
    pub const FILES_COLS: usize = 50;
    pub const FILES_ROWS: usize = 16;
    /// The largest it grows to: a listing needs no more.
    const FILES_MOST: (usize, usize) = (320, 128);
    pub type FilesWindow = TerminalWindow<{ FILES_MOST.0 }, { FILES_MOST.1 }>;
    const FILES_FRAME: (u32, u32) = window_frame::outer_resizable((FILES_COLS * CELL_W) as u32, (FILES_ROWS * CELL_H) as u32);
    /// WolfEditor's grid when it opens; like WolfTerminal's, its window
    /// can grow to the whole work area.
    pub const EDITOR_COLS: usize = 72;
    pub const EDITOR_ROWS: usize = 24;
    pub type EditorWindow = TerminalWindow<MAX_COLS, MAX_ROWS>;
    const EDITOR_FRAME: (u32, u32) =
        window_frame::outer_resizable((EDITOR_COLS * CELL_W) as u32, (EDITOR_ROWS * CELL_H) as u32);
    /// The terminal's frame when it opens.
    const TERMINAL_FRAME: (u32, u32) = window_frame::outer_resizable((COLS * CELL_W) as u32, (ROWS * CELL_H) as u32);
    const MONITOR_FRAME: (u32, u32) = window_frame::outer(Monitor::WIDTH, Monitor::HEIGHT);
    /// Left GUI: held while dragging moves a window by its content.
    const MOVE_KEY: u32 = 0xe3;
    const FIRST_MODIFIER: u8 = 0xe0;
    const LEFT_ALT: u16 = 0xe2;
    const LEFT_SHIFT: u16 = 0xe1;
    const RIGHT_SHIFT: u16 = 0xe5;
    const RIGHT_ALT: u16 = 0xe6;
    const ENTER: u16 = 0x28;
    const TAB: u16 = 0x2b;
    const SPACE: u16 = 0x2c;
    const F4: u16 = 0x3d;
    const F10: u16 = 0x43;
    const MENU_KEY: u16 = 0x65;
    const ESCAPE: u16 = 0x29;
    const LEFT_CTRL: u16 = 0xe0;
    const RIGHT_CTRL: u16 = 0xe4;
    const P: u16 = 0x13;
    const R: u16 = 0x15;
    const T: u16 = 0x17;
    const DIGIT_1: u16 = 0x1e;
    /// The two keys right of 0, and the number pad's signs.
    const MINUS: [u16; 2] = [0x2d, 0x56];
    const ZERO: u16 = 0x27;
    const PLUS: [u16; 2] = [0x2e, 0x57];
    const PAGE_UP: u16 = 0x4b;
    const PAGE_DOWN: u16 = 0x4e;
    const HOME: u16 = 0x4a;
    const END: u16 = 0x4d;
    /// The mark at WolfTerminal's edge, and its least length.
    use super::terminal::Seek;
    /// The longest word WolfTerminal looks for, and the columns to show it in.
    const FINDING: usize = 48;
    const FINDING_COLS: usize = 96;
    struct Finding {
        word: [char; FINDING],
        len: usize,
        /// Which place it is, from the newest on, and how many there are.
        of: (usize, usize),
    }
    impl Default for Finding {
        fn default() -> Self {
            Self { word: ['\0'; FINDING], len: 0, of: (0, 0) }
        }
    }
    const PLACE_WIDTH: u32 = 3;
    /// Between the text of WolfTerminal and WolfEditor and their windows'
    /// edges, with the fonts there; above and below the others' rows.
    const PAPER: (u32, u32) = (8, 6);
    const PLACE_LEAST: u32 = 12;
    /// The number pad's 0 to 9: 1 first, 0 last.
    const PAD_1: u16 = 0x59;
    const PAD_0: u16 = 0x62;
    /// How far a key moves a window at once.
    const NUDGE: i32 = 16;
    const PRINT_SCREEN: u16 = 0x46;
    const UP: u16 = 0x52;
    const DOWN: u16 = 0x51;
    /// Ctrl+V as the keymap encodes it.
    const CTRL_V: u8 = 0x16;
    /// The most a paste adds to the command line.
    const PASTE_BYTES: usize = 120;
    const DELETE: u16 = 0x4c;
    const INSERT: u16 = 0x49;
    const L: u16 = 0x0f;
    const N: u16 = 0x11;
    const V: u16 = 0x19;
    const F1: u16 = 0x3a;
    const Y: u16 = 0x1c;
    const F2: u16 = 0x3b;
    const BACKSPACE: u16 = 0x2a;
    const E: u16 = 0x08;
    const S: u16 = 0x16;
    /// A notice's longest text, and how long it stays (3 s at 100 Hz).
    const NOTICE_BYTES: usize = 80;
    const NOTICE_TICKS: u64 = 300;
    /// How long the screen's edge is lit for a notice.
    const FLASH_TICKS: u64 = 75;
    /// Between two notices of one program.
    const PROGRAM_NOTICE_TICKS: u64 = 500;
    /// What a tick is, in milliseconds.
    const TICK_MS: u64 = 10;
    const K: u16 = 0x0e;
    /// Left and Right arrows (HID keyboard usages): WolfMonitor's pages.
    const LEFT: u16 = 0x50;
    const RIGHT: u16 = 0x4f;
    /// WolfMonitor's pages.
    const MONITOR_PAGES: u8 = 8;
    const DEVICE_PAGE: u8 = 3;
    const RADIO_PAGE: u8 = 5;
    const USAGE_PAGE: u8 = 6;
    const PROGRAMS_PAGE: u8 = 7;
    /// Rows of the list of programs, and the columns its headings begin in.
    const LISTED: usize = MONITOR_ROWS - 3;
    const LIST_COLS: [usize; 4] = [0, 6, 20, 25];
    /// Devices shown at once, between a head of two rows and the last row.
    const DEVICE_ROWS: usize = MONITOR_ROWS - 3;

    /// What the page of devices shows (ADR-0479).
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum DeviceView {
        List,
        One(DevicePlace),
        Troubles,
    }

    /// Status bar and frames sit this far below the top and apart.
    /// The status bar fills the first screen's top edge, as tall as its two
    /// rows and a margin above and below; the work area begins under it.
    const BELOW_STATUS: u32 = 2 * CELL_H as u32 + 2 * STATUS_MARGIN;
    const STATUS_MARGIN: u32 = 6;
    const MARGIN: u32 = 8;
    /// The size of the status bar's letters, in tenths of a unit.
    const STATUS_EM: u32 = 122;
    /// Where WolfSettings' values begin.
    const SETTINGS_VALUES: usize = 20;
    /// The windows in no frame that open over the others.
    const SHEETS: [u32; 4] = [LAUNCHER_ID, PANEL_ID, QUESTION_ID, INPUT_ID];

    /// Whether a window has round corners and a shadow.
    fn casts(id: u32) -> bool {
        SHEETS.contains(&id) || id.checked_sub(FRAME).is_some_and(|app| APPS.contains(&app))
    }

    #[derive(Debug)]
    pub enum DeskError {
        Compositor(Error),
        Route(RouteError),
        /// The screen is smaller than `MIN_WIDTH` x `MIN_HEIGHT`.
        Screen,
    }

    impl core::fmt::Display for DeskError {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            match self {
                Self::Compositor(error) => write!(f, "compositor_{error:?}"),
                Self::Route(error) => write!(f, "route_{error:?}"),
                Self::Screen => f.write_str("screen"),
            }
        }
    }

    impl From<Error> for DeskError {
        fn from(error: Error) -> Self {
            Self::Compositor(error)
        }
    }

    impl From<RouteError> for DeskError {
        fn from(error: RouteError) -> Self {
            Self::Route(error)
        }
    }

    /// The machine's screens, as the kernel drives them (ADR-0436): the one
    /// the desktop started on, then a second.
    pub trait Screens {
        fn info(&self, screen: usize) -> Info;
        /// Show `size`, or nothing. False when the adapter didn't take it and
        /// shows what it did before, if it can.
        fn set(&mut self, screen: usize, size: Option<(u32, u32)>) -> bool;
    }

    /// How a screen shows its part of the canvas.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ScreenView {
        pub view: Viewport,
        /// Where its part begins.
        pub left: i32,
        pub top: i32,
        pub turn: Turn,
        /// How far in from the turned screen's corner the canvas begins.
        pub inset: (u32, u32),
    }

    /// A screen's size, or how the screens stand, waiting to be confirmed.
    struct Trying {
        trial: Trial,
        /// The setup to go back to with it.
        setup: Setup,
        /// Whether a size is tried.
        sized: bool,
        /// The seconds the status bar shows.
        left: u64,
    }

    /// What one input did.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Outcome {
        /// The part of the screen that changed, to show.
        pub repaint: Option<Rect>,
        /// The command the shell ran, by name.
        pub ran: Option<&'static str>,
        /// What the kernel must do now.
        pub action: Action,
    }

    /// Shows the desktop: the kernel on its screens, a test in a picture.
    pub trait Output {
        /// `changes` of the canvas look different now; [`Desk::paint`] draws
        /// them. A window that moved with its pixels need not be drawn where
        /// they are moved to. What a screen shows of the canvas may have
        /// changed too, as [`Desk::seen_view`] says; the changes leave that
        /// out while its scale is the same.
        fn show(&mut self, desk: &Desk<'_>, changes: &Changes);
    }

    /// What is too large for the boot stack; the caller owns it for the
    /// desktop's lifetime. The windows with grids are built with
    /// `TerminalWindow::closed` and opened by the desk.
    pub struct Buffers<'a> {
        pub settings_window: &'a mut SettingsWindow,
        /// It keeps its older lines (`keep_in`).
        pub terminal_window: &'a mut Term,
        /// WolfFiles' volume and browser, started by the caller.
        pub wolf_files: &'a mut Files<'static>,
        pub files_window: &'a mut FilesWindow,
        pub editor_window: &'a mut EditorWindow,
        pub wolf_editor: &'a mut Editor,
        /// The programs' windows (ADR-0349), all as long: `PROGRAM_PIXELS`
        /// at least, and more for more detail on a finer screen (ADR-0457).
        pub programs: [&'a mut [u32]; app_windows::SLOTS],
        /// The depth buffer a program's list draws with (ADR-0359),
        /// as long as a window's pixels; it holds only one list's depths at a time.
        pub program_depth: &'a mut [u16],
        /// The programs' images (ADR-0382, ADR-0389): `IMAGE_POOL` pixels.
        pub program_images: &'a mut [u32],
        /// Which ranges of `program_images` each image holds; reset when
        /// the desktop opens.
        pub image_memory: &'a mut ImageMemory,
        /// The programs' windows' records, with their waiting input.
        pub program_windows: &'a mut AppWindows,
        pub input: &'a mut Input,
        pub reader: &'a mut Reader,
        pub helper: &'a mut Helper,
        /// The screen reader's voice, which whoever has the sound device asks
        /// for its sound.
        pub speaker: &'a RefCell<Speaker>,
        /// What is typed for the program in WolfTerminal.
        pub console: &'a mut Console,
        /// Room for one more tab of WolfTerminal, if there is any: each is
        /// asked for once.
        pub more: fn() -> Option<Tab<'a>>,
        /// The word lists the input methods choose from; may be none.
        pub words: Words<'static>,
    }

    /// The input method and its window. The words themselves and where their
    /// sentences are worked out come apart, as they are large.
    pub struct Input {
        method: InputMethod,
        /// It follows every key, whichever window hears it.
        keys: Keymap,
        words: Words<'static>,
        window: InputWindow,
        /// The window the text being written is for.
        target: Option<u32>,
    }

    impl Input {
        pub const fn new() -> Self {
            Self {
                method: InputMethod::new(),
                keys: Keymap::new(Layout::TurkishQ),
                words: Words::NONE,
                window: InputWindow::small(Layout::Us),
                target: None,
            }
        }
    }

    /// What helps to see and to use the desktop (ADR-0460): the magnifier, the
    /// screen reader, and the keys that stand for a mouse.
    pub struct Helper {
        narrator: Narrator,
        caption: CaptionWindow,
        /// The words the caption shows, by `Narrator::count`, and from which
        /// screenful of them on.
        shown: (u64, usize),
        /// The screenful the voice was at.
        followed: usize,
        /// The words given to the voice: `Narrator::count` and how many bytes.
        spoken: (u64, usize),
        /// Where the part of the canvas a screen magnifies begins.
        lens: [Option<(i32, i32)>; SCREENS],
        /// The part of a screen that shows a part of the canvas larger, and
        /// whether it changed since that was shown.
        glass: [Option<Glass>; SCREENS],
        turned: bool,
        /// The keyboard was used last, not the pointer.
        typed: bool,
        /// Hundredths of a unit the pointer has yet to go.
        rest: (i32, i32),
        /// The buttons the number pad holds, and how often its last key
        /// repeated.
        buttons: u8,
        last: (u16, u8),
        /// The taskbar's button the keyboard is on.
        bar: Option<usize>,
        /// What Tab was when it was pressed.
        tab: u16,
        /// The keyboard on the screen: itself, whether the desktop is laid
        /// out with it, and what its keys show.
        board: screen_keys::Board,
        boarded: bool,
        keyed: Keyed,
        /// The words each program's window shows.
        words: [Line<256>; app_windows::SLOTS],
        /// What each program says its window is made of (ADR-0460).
        trees: [access_tree::Kept; app_windows::SLOTS],
        /// Until when changes of a program's words are said: a while after a
        /// key or a click.
        listen: u64,
        /// The last press in one of the desktop's own windows.
        clicked: Option<Clicked>,
        /// The parts of the screen windows fill (ADR-0493), and which the one
        /// moved now would get.
        snaps: [Option<Snap>; APPS.len()],
        snap_to: Option<(u8, Zone)>,
        view: Option<View>,
        /// What the person was told, and the panel that shows it with the
        /// quick settings; open, the window that had the keyboard (ADR-0499).
        notices: Notices,
        /// Which keys count (ADR-0500), and until when the screen's edge is
        /// lit for a notice.
        /// The launcher's menu.
        menu: Menu,
        /// What its entries do if it is about something, and what of.
        acts: [Do; launcher::ACTS],
        usage: Usage,
        /// WolfMonitor's page and look when it was last written.
        monitor_shown: Option<(u8, Style)>,
        list: List,
        cpu: CpuSample,
        about: (u32, i32, i32),
        patience: Patience,
        /// The outline on its way (ADR-0501), and where each window shown
        /// stood last, and whether as a part of the screen.
        glide: Option<Glide>,
        /// How much moves, the application whose window is seen once the card
        /// is there, and the desktop that comes in from a side (ADR-0625).
        motion: Pace,
        veiled: Option<u32>,
        sliding: Option<(u8, Slip)>,
        stood: [Option<(Area, bool)>; APPS.len()],
        flash: Option<u64>,
        /// The tab of WolfTerminal that something is done in does not show.
        unseen: bool,
        /// The window whose button the pointer is on, and when its picture is
        /// to be shown; 0 once it is.
        rests: Option<(u32, u64)>,
        launcher_window: LauncherWindow,
        panel: PanelWindow,
        panel_from: Option<Option<u32>>,
        /// What programs ask, and the window of the first of them (ADR-0536).
        questions: Questions,
        question: QuestionWindow,
        shown_question: Option<Shown>,
        /// The look each program's window was told (ADR-0505), and when it
        /// may tell the person something again.
        told: [Option<(u16, u16)>; app_windows::SLOTS],
        notice_from: [u64; app_windows::SLOTS],
        /// The button the pointer is on (ADR-0504): the window, 0 for none,
        /// and which of its buttons.
        lit: (u32, usize),
        /// What the status bar's signs show.
        signs: taskbar::Signs,
        /// The passphrase being asked for (ADR-0524): nothing else is shown
        /// or takes a key then. The seconds left as they were shown, and
        /// whether the machine that hibernated is to come back, once that is
        /// decided.
        asking: Option<Asking>,
        asked: u64,
        letters: Keymap,
        back: Option<bool>,
        /// Nobody has been let in since the machine started or somebody
        /// signed out (ADR-0531): another person may be chosen, and who has
        /// no passphrase chooses one.
        door: bool,
        /// Who comes next, once this desktop is to end.
        next: Option<usize>,
        /// The files are to be sealed, or opened (ADR-0534).
        #[cfg(any(test, wolfos_desktop))]
        seal: Option<bool>,
        /// The desktops the windows are on (ADR-0490).
        spaces: Spaces<{ APPS.len() }>,
        /// The screen whose desktop was changed last, while no window has
        /// the keyboard.
        screen: Option<u8>,
        /// How the windows stood when that was written (ADR-0498).
        watch: Watch,
        /// Programs' images (ADR-0382): WolfGPU textures, each in the range
        /// of `image_pixels` that `image_memory` gave it (ADR-0389).
        images: [Option<Image>; IMAGES],
    }

    /// The question that is shown: which, since when, the button the keyboard
    /// is on, and the window that had it before.
    #[derive(Clone, Copy)]
    struct Shown {
        number: u32,
        since: u64,
        yes: bool,
        from: Option<u32>,
    }

    /// WolfTerminal, where the keys for a program are shown.
    struct OnTerminal<'t, 'a> {
        window: &'t mut Term,
        desktop: &'t mut Compositor<'a, WINDOWS>,
    }

    impl console_input::Screen for OnTerminal<'_, '_> {
        fn put(&mut self, bytes: &[u8]) {
            // Refused only for a window that is not there; the letters are in
            // the terminal then, and drawn with the next ones.
            let _ = self.window.write(self.desktop, bytes);
        }
        fn place(&self) -> (usize, bool, usize) {
            (self.window.term.cursor().1, self.window.term.wraps_next(), self.window.grid().0)
        }
        fn rows(&self) -> usize {
            self.window.grid().1
        }
    }

    impl Helper {
        pub const fn new() -> Self {
            Self {
                questions: Questions::new(),
                question: QuestionWindow::small(Layout::Us),
                launcher_window: LauncherWindow::small(Layout::Us),
                shown_question: None,
                narrator: Narrator::new(),
                caption: CaptionWindow::small(Layout::Us),
                shown: (0, 0),
                followed: 0,
                spoken: (0, 0),
                lens: [None; SCREENS],
                glass: [None; SCREENS],
                turned: false,
                typed: true,
                rest: (0, 0),
                buttons: 0,
                last: (0, 0),
                bar: None,
                tab: TAB,
                board: screen_keys::Board::NEW,
                boarded: false,
                keyed: Keyed { held: (false, false, false), layout: KeyLayout::Us },
                words: [const { Line::new() }; app_windows::SLOTS],
                trees: [const { access_tree::Kept::new() }; app_windows::SLOTS],
                listen: 0,
                asking: None,
                asked: 0,
                letters: Keymap::new(Layout::Us),
                back: None,
                door: false,
                next: None,
                #[cfg(any(test, wolfos_desktop))]
                seal: None,
                spaces: Spaces::new(),
                notices: Notices::new(wolf_settings::QUICK.len()),
                menu: Menu::new(),
                acts: [Do::Lock; launcher::ACTS],
                usage: Usage::new(),
                monitor_shown: None,
                list: List::new(),
                cpu: CpuSample::new(),
                about: (0, 0, 0),
                patience: Patience::NEW,
                glide: None,
                motion: Pace::NEW,
                veiled: None,
                sliding: None,
                stood: [None; APPS.len()],
                flash: None,
                unseen: false,
                rests: None,
                panel: PanelWindow::small(Layout::Us),
                panel_from: None,
                told: [None; app_windows::SLOTS],
                notice_from: [0; app_windows::SLOTS],
                lit: (0, 0),
                signs: taskbar::Signs { notices: 0, quiet: false, network: None, sound: None, battery: None },
                screen: None,
                watch: Watch::NEW,
                snaps: [None; APPS.len()],
                snap_to: None,
                view: None,
                clicked: None,
                images: [None; IMAGES],
            }
        }
    }

    /// What an entry of a menu about something does (ADR-0623).
    #[derive(Clone, Copy, PartialEq)]
    enum Do {
        Files(wolf_files::Act),
        /// What a key that writes this would do in WolfEditor.
        Edit(&'static [u8]),
        /// The same in WolfTerminal.
        Type(&'static [u8]),
        Find,
        /// Larger letters, or smaller ones.
        Letters(u16),
        /// Bring up, or start.
        Go(u32),
        Settings(&'static str),
        Hide(u32),
        Whole(u32),
        Side(u32, Way),
        /// To the desktop after this one, or before it.
        Send(u32, bool),
        Close(u32),
        View,
        Lock,
        /// Another window, desktop or place for the keyboard.
        Next,
        Beside,
        Panel,
        Bar,
        /// All of the screen larger.
        Larger,
        /// On the taskbar also while it is closed, or not.
        Pin(u32),
        /// What was copied, or before it: have it in the window in use.
        Clip(usize),
        Forget,
        Clips,
        /// About a program in WolfMonitor's list.
        End(u64),
        Share(u64, Priority),
        Tab(TabDo),
        /// What else opens the file that is chosen in WolfFiles.
        With,
        Open(Opener),
    }

    /// What decides what the keys of the keyboard on the screen show: Shift,
    /// AltGr, Caps Lock and the layout.
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Keyed {
        held: (bool, bool, bool),
        layout: KeyLayout,
    }

    const fn share_of(priority: Priority) -> i8 {
        match priority {
            Priority::Low => -1,
            Priority::Normal => 0,
            Priority::High => 1,
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum TabDo {
        Split,
        New,
        Next,
        Close,
    }

    /// One tab of WolfTerminal: what it shows, its shell, and the keys of the
    /// program that it waits for.
    pub struct Tab<'a> {
        pub term: &'a mut Term,
        pub shell: &'a mut Shell,
        pub console: &'a mut Console,
    }

    /// The most there are.
    pub const TABS: usize = 4;
    /// The least columns of a window with two beside each other.
    const SPLIT_LEAST: usize = 60;
    /// How wide one is in the title bar at most, and the sign for another.
    const TAB_W: u32 = 150;
    const TAB_MORE: u32 = 26;

    /// How long the pointer rests on a button until its window is shown, how
    /// large that is at most, the row of its name and the margin.
    const REST_TICKS: u64 = 40;
    const PREVIEW: (u32, u32) = (240, 150);
    const PREVIEW_NAME: u32 = 26;
    const PREVIEW_PAD: u32 = 8;

    /// The most programs that are offered for a file: a menu's entries.
    const OPENERS: usize = launcher::ACTS;

    /// The beginning of a copied text on one line, to know it by.
    fn clip_name(text: &str, name: &mut Line<{ launcher::NAME }>) {
        const COLS: usize = 26;
        let (mut cols, mut blank) = (0, false);
        for ch in text.trim_start().chars() {
            if ch.is_whitespace() || ch.is_control() {
                blank = true;
                continue;
            }
            let wide = wolfos_model::unicode_text::width(ch) + usize::from(blank);
            if cols + wide > COLS || name.as_bytes().len() + ch.len_utf8() + 1 > launcher::NAME - '…'.len_utf8() {
                name.put("…".as_bytes());
                return;
            }
            if core::mem::take(&mut blank) {
                name.put(b" ");
            }
            name.put(ch.encode_utf8(&mut [0; 4]).as_bytes());
            cols += wide;
        }
    }

    /// Draw what closes what it is on, in the middle of a place.
    fn cross(painter: &mut Painter<'_, '_>, (x, y, w, h): (i32, i32, u32, u32), colour: u32) {
        let (x, y) = ((2 * x + w as i32) * POINT / 2, (2 * y + h as i32) * POINT / 2);
        const HALF: i32 = 3 * POINT;
        painter.stroke((x - HALF, y - HALF), (x + HALF, y + HALF), 20, colour);
        painter.stroke((x - HALF, y + HALF), (x + HALF, y - HALF), 20, colour);
    }

    /// Draw one character on a `ground` of one colour: by its design here, or by a
    /// font.
    pub fn paint_char(painter: &mut Painter<'_, '_>, x: i32, ch: char, (ink, ground): (u32, u32)) {
        use super::terminal_render::{has_glyph, paint_letter};
        let mut setter = painter.take_typesetter();
        if !has_glyph(ch) && let Some(setter) = setter.take() {
            setter.begin();
            if setter.push(&[ch], 1, false, (ink, ground, false)) {
                setter.arrange();
                setter.draw(painter, x, 0, |painter, setter, x, ch, ink| paint_letter(painter, Some(setter), (x, 0), super::TIGHT, ch, (ink, false)));
            }
            painter.put_typesetter(setter);
            return;
        }
        paint_letter(painter, setter.as_deref_mut(), (x, 0), super::TIGHT, ch, (ink, false));
        if let Some(setter) = setter {
            painter.put_typesetter(setter);
        }
    }

    /// A press of the primary button in a window: in which, at which row and
    /// column, and when, if another soon after makes two of it.
    #[derive(Clone, Copy)]
    struct Clicked {
        id: u32,
        at: (i32, i32),
        when: Option<u64>,
    }

    /// Where a window was before it filled a part of the screen: its frame's
    /// corner, and its content's size.
    type Before = (i32, i32, u32, u32);

    /// A window that fills a part of a screen, as its frame stood then.
    #[derive(Clone, Copy)]
    struct Snap {
        zone: Zone,
        at: (i32, i32, u32, u32),
        before: Before,
    }

    /// The task view while it is open.
    #[derive(Clone, Copy)]
    struct View {
        /// The application that had the keyboard.
        from: Option<u32>,
        chosen: Option<u32>,
        /// What the primary button went down on.
        held: Option<Held>,
        /// The desktop's box the pointer has carried that to.
        over: Option<u8>,
        /// The screen it is on.
        on: u8,
        /// The name being written for the desktop shown (ADR-0497).
        naming: Option<spaces::Name>,
        /// What it showed last.
        shown: Option<([u32; APPS.len()], usize, Option<u32>, [u8; MOST as usize], u32, Option<u8>)>,
    }

    /// What is carried in the task view.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Held {
        App(u32),
        Space(u8),
    }

    /// The file with the desktops and how the windows stood, at the volume's
    /// root, and the most bytes it has when written here.
    const SPACES_FILE: &str = "desktops.conf";
    const SPACES_BYTES: usize = spaces::STORED + 16 + arrangement::WINDOWS.len() * arrangement::LINE + wolf_editor::PATH_BYTES;

    /// How far the pointer moves before it takes a window out of its part.
    const AWAY: i32 = 8;
    /// The outline of the part a window would go to is this thick.
    const STRIP: u32 = 3;
    /// The most ticks between two presses that are one double click.
    /// Ticks for which a program's answer to a key or a click is waited for.
    const LISTEN_TICKS: u64 = 200;
    /// Lines a step of the wheel goes on, and the steps taken from one report.
    const WHEEL_LINES: u32 = 3;
    const WHEEL_MOST: u32 = 8;

    /// The row of a window's grid with a part in inverse video, its chosen
    /// entry, if there is one.
    fn chosen_row<const C: usize, const R: usize, const N: usize>(window: &TerminalWindow<C, R, N>) -> Option<usize> {
        let (cols, rows) = window.term.size();
        (0..rows).find(|&row| (0..cols).any(|col| window.term.cell(row, col).attrs() & super::terminal::INVERSE != 0))
    }

    /// Put the text of a row into `out`, at least up to column `least`.
    fn read_row<const C: usize, const R: usize, const N: usize, const B: usize>(window: &TerminalWindow<C, R, N>, row: usize, least: usize, out: &mut Line<B>) {
        let term = &window.term;
        let (cols, _) = term.size();
        let end = (0..cols).rfind(|&col| term.cell(row, col).ch() != ' ').map_or(0, |col| col + 1).max(least.min(cols));
        for col in 0..end {
            read_cell(window, row, col, out);
        }
    }

    fn read_cell<const C: usize, const R: usize, const N: usize, const B: usize>(window: &TerminalWindow<C, R, N>, row: usize, col: usize, out: &mut Line<B>) {
        let cell = window.term.cell(row, col);
        if cell.ch() == super::terminal::WIDE_TAIL {
            return;
        }
        let mut chars = ['\0'; super::terminal::CLUSTER];
        let count = window.term.cluster(cell, &mut chars);
        for ch in &chars[..count] {
            out.put(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
    }

    /// A window being moved by its title bar, or resized by its grip.
    #[derive(Clone, Copy, Debug)]
    struct Drag {
        app: u32,
        /// Moving: pointer minus the frame's top-left corner when the
        /// press came. Resizing: pointer minus its bottom-right corner.
        grab: (i32, i32),
        /// The frame's corner before.
        from: (i32, i32),
        resize: bool,
    }

    /// Where a maximised window goes back to: its frame's corner and grid.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct Restore {
        x: i32,
        y: i32,
        cols: usize,
        rows: usize,
    }

    pub struct Desk<'a> {
        desktop: Compositor<'a, WINDOWS>,
        status: Status,
        term: &'a mut Term,
        monitor: Monitor,
        settings_window: &'a mut SettingsWindow,
        files_window: &'a mut FilesWindow,
        files: &'a mut Files<'static>,
        /// Files read in WolfFiles so far, and the last one's size.
        opened: (u64, usize),
        editor_window: &'a mut EditorWindow,
        editor: &'a mut Editor,
        /// Files WolfEditor saved so far, and the last one's size.
        saves: (u64, usize),
        /// The change WolfEditor's last save was, while the disk writes it.
        saving: Option<u64>,
        /// How far the disk was when the windows last said so.
        progress: Progress,
        /// The person asked to leave, in WolfTerminal or not, when the disk
        /// had this much still to come (ADR-0482).
        leaving: Option<(Action, bool, u64)>,
        /// They were told what is lost if they leave now.
        told: bool,
        /// The check of the disk need not wait for it to go on.
        checking: bool,
        /// Whether the last settings change was written to WolfFS.
        stored: Option<bool>,
        /// It was `network.conf`.
        stored_network: bool,
        /// Settings written to WolfFS so far.
        settings_saves: u64,
        settings: Settings,
        audio: wolfos_model::audio_service::Controls,
        /// While the launcher is open: the window that had the focus.
        launched_from: Option<Option<u32>>,
        /// Left GUI is down and nothing else happened yet: its release
        /// opens or closes the launcher.
        gui_tap: bool,
        /// Pointer motion is multiplied by this (WolfSettings).
        speed: u8,
        /// The physical screen's size, once known, and the interface scale
        /// chosen for each, in percent.
        display: Option<(u64, u64)>,
        /// How the user has the screens stand (ADR-0455).
        setup: Setup,
        /// What the desktop is laid out for.
        laid: Setup,
        /// Whether that was done at all since the desk was opened.
        dressed: bool,
        /// Whether there is a font whose letters are all as wide (ADR-0621).
        even: bool,
        /// The screen with the bars.
        main: u8,
        /// Pixels to the inch of each screen, where it says so.
        densities: [Option<u32>; SCREENS],
        /// The screens themselves, if the kernel can set their sizes; the
        /// second one's size while it is on; and where each one's canvas is.
        screens: Option<&'a mut dyn Screens>,
        second: Option<(u64, u64)>,
        outputs: display_layout::Layout,
        /// A size being tried, and those the user has chosen.
        trying: Option<Trying>,
        chosen: wolf_settings::Screens,
        /// Enter is held.
        enter: bool,
        /// The user's time zone, minutes east of UTC, and the minute the
        /// status bar shows, counted from 1970 (ADR-0433).
        zone: i16,
        minute: Option<u64>,
        /// Which applications are running, in `APPS` order.
        running: [bool; APPS.len()],
        /// What the taskbar shows now, to redraw it only on a change.
        shown: Option<([State; APPS.len()], bool, Option<usize>)>,
        /// What a launcher entry chosen by the pointer asked for, until
        /// the session takes it.
        pending: (Option<&'static str>, Action),
        /// The machine as last read, for redraws that read nothing.
        facts: Facts,
        /// Keyboard and mouse interrupts taken so far, as last read.
        irqs: (usize, usize),
        router: Router,
        shell: Shell,
        width: u32,
        height: u32,
        layout: KeyLayout,
        /// The layout Left GUI+Space changes to.
        other: KeyLayout,
        input: &'a mut Input,
        reader: &'a mut Reader,
        helper: &'a mut Helper,
        speaker: &'a RefCell<Speaker>,
        console: &'a mut Console,
        /// WolfTerminal's other tabs (ADR-0628), of which `term`, `shell` and
        /// `console` are number `tab`: its place is empty, and what stands
        /// after the last of the `tab_count` waits to be used again.
        tabs: [Option<Tab<'a>>; TABS],
        tab: usize,
        tab_count: usize,
        /// The two that stand side by side, if any do.
        pair: Option<(usize, usize)>,
        more: fn() -> Option<Tab<'a>>,
        alt: bool,
        altgr: bool,
        shift: bool,
        ctrl: bool,
        caps: bool,
        /// Left GUI is held.
        gui: bool,
        /// Modifiers that wait for the next key (ADR-0458).
        sticky: Sticky,
        /// The Tab release that belongs to an Alt-Tab, kept from the window.
        swallow_tab: bool,
        drag: Option<Drag>,
        /// Set while WolfTerminal (0) or WolfEditor (1) is maximised.
        restore: [Option<Restore>; 3],
        /// The application whose frame is drawn as active.
        active: Option<u32>,
        commands: u64,
        /// The kernel's Ring 3 processes; none until the session sets them.
        procs: Option<&'a mut dyn Processes>,
        /// Processes that have ended so far.
        ended: u64,
        /// The process row WolfMonitor has selected.
        selected: usize,
        /// WolfMonitor's page (ADR-0366): the machine, its processors, or
        /// where each program runs. Left and Right turn them.
        monitor_page: u8,
        device_view: DeviceView,
        /// The chosen row of its list, and what came of the last wish.
        device_row: usize,
        device_said: &'static str,
        radio_page: bluetooth_page::Page,
        /// What is looked for in WolfTerminal, while that is.
        finding: Option<Finding>,
        /// The batteries' charge as the status bar shows it.
        charge: Option<(u8, Flow)>,
        /// The program that sees through the camera.
        watching: Option<u64>,
        /// CPU use per process: the ticks each had at the last sample,
        /// the tick that sample was taken at, and the share each used
        /// since the one before, in percent.
        cores: CoreSample,
        /// The clock tick of the last process sample.
        now: u64,
        /// A background process's end, shown in the status bar until this
        /// tick in place of the usual hint.
        notice: Option<(Line<NOTICE_BYTES>, u64)>,
        /// A blank persistent disk found at boot, for `disk format`.
        spare: Option<&'static mut dyn wolf_files::Disk>,
        /// The programs' windows (ADR-0349): owner, size, title, input.
        windows: &'a mut AppWindows,
        /// The keyboard layout for keys a program window receives.
        program_keys: Keymap,
        /// Where a maximised program window goes back to: frame corner
        /// and content size.
        program_restore: [Option<(i32, i32, u32, u32)>; app_windows::SLOTS],
        /// Depths for the list being drawn (ADR-0359).
        program_depth: &'a mut [u16],
        /// WolfGPU (ADR-0380): each program window's pixels are a surface
        /// its process owns, and every list drawn on it is a fenced
        /// submission the software renderer finishes at once.
        gpu: wolfgpu::Gpu<{ app_windows::SLOTS + IMAGES }, 1>,
        surfaces: [Option<wolfgpu::Handle>; app_windows::SLOTS],
        /// The pixels of `Helper::images`.
        image_pixels: &'a mut [u32],
        image_memory: &'a mut ImageMemory,
        /// What text in programs' lists is set with, as the screens' is.
        glyphs: Option<&'a RefCell<Glyphs<'static>>>,
    }

    /// One program image: its WolfGPU texture, owner and size.
    #[derive(Clone, Copy, Debug)]
    struct Image {
        handle: wolfgpu::Handle,
        pid: u64,
        width: u32,
        height: u32,
        /// Its first pixel in the image pool.
        offset: usize,
    }

    /// The images `pid` may draw from, for WolfGFX's IMAGE.
    struct OwnImages<'i> {
        pid: u64,
        images: &'i [Option<Image>; IMAGES],
        pixels: &'i [u32],
    }

    impl wolfgfx::Images for OwnImages<'_> {
        fn image(&self, id: u32) -> Option<(u32, u32, &[u32])> {
            let slot = self.images.iter().position(|image| {
                image.is_some_and(|image| image.pid == self.pid && image.handle.raw() == id)
            })?;
            let image = self.images[slot]?;
            let start = image.offset;
            Some((image.width, image.height, &self.pixels[start..start + (image.width * image.height) as usize]))
        }
    }

    /// Why a program's window call failed.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum ProgramError {
        /// It told the person something a moment ago.
        Later,
        Window(app_windows::Fail),
        List(wolfgfx::Error),
        /// WolfGPU refused the window's surface, an image or the draw.
        Gpu(wolfgpu::Error),
        /// No image of this process has this handle.
        NoImage,
        /// The image pool has no free range that large (ADR-0389).
        Memory(wolfgpu_memory::Error),
        /// An image size, or rows that don't fit the image.
        ImageSize,
        /// A list of a window's parts that is none.
        Access,
        /// The desktop could not take the change.
        Desk,
    }

    /// The desktop's logical canvas on a physical screen.
    #[cfg(test)]
    pub fn size(width: u64, height: u64) -> Option<(u32, u32)> {
        Some(Viewport::chosen(width, height, display_viewport::AUTO, None)?.logical_size())
    }

    /// The application a window belongs to: itself or the one it frames.
    pub fn app_of(id: u32) -> Option<u32> {
        if APPS.contains(&id) {
            Some(id)
        } else {
            id.checked_sub(FRAME).filter(|app| APPS.contains(app))
        }
    }

    /// Whether an application's window can be maximised and resized:
    /// WolfTerminal's, WolfEditor's and WolfFiles' grids can change, and so
    /// can a program's window; WolfMonitor and WolfSettings lay out fixed
    /// text.
    const fn resizable(app: u32) -> bool {
        matches!(app, TERMINAL_ID | EDITOR_ID | FILES_ID) || program(app).is_some()
    }

    /// The `app_windows` slot of a program window.
    const fn program(app: u32) -> Option<usize> {
        let mut slot = 0;
        while slot < PROGRAM_IDS.len() {
            if app == PROGRAM_IDS[slot] {
                return Some(slot);
            }
            slot += 1;
        }
        None
    }

    /// A resizable application's place in `Desk::restore`.
    const fn sized(app: u32) -> usize {
        match app {
            EDITOR_ID => 1,
            FILES_ID => 2,
            _ => 0,
        }
    }

    const fn title(app: u32) -> &'static [u8] {
        match app {
            MONITOR_ID => b"WolfMonitor",
            SETTINGS_ID => b"WolfSettings",
            FILES_ID => b"WolfFiles",
            EDITOR_ID => b"WolfEditor",
            _ => b"WolfTerminal",
        }
    }

    /// The buttons of a title bar that light up under the pointer.
    const BUTTONS: [Part; 3] = [Part::Minimize, Part::Maximize, Part::Close];

    const fn icon(app: u32) -> Icon {
        match app {
            TERMINAL_ID => Icon::Terminal,
            MONITOR_ID => Icon::Monitor,
            SETTINGS_ID => Icon::Settings,
            FILES_ID => Icon::Files,
            EDITOR_ID => Icon::Editor,
            _ => Icon::Program,
        }
    }

    /// The title an application's frame and taskbar button show: a
    /// program window's own, the others' fixed.
    fn label(windows: &AppWindows, app: u32) -> &[u8] {
        match program(app) {
            Some(slot) => windows.title(slot),
            None => title(app),
        }
    }

    /// An application's place in `APPS`.
    fn slot(app: u32) -> usize {
        APPS.iter().position(|&a| a == app).expect("an application")
    }


    /// WolfFS as WolfShell's file commands use it.
    fn installed(state: system_disk::State) -> Installed {
        let standing = |slot| state.standing(slot);
        Installed {
            active: state.active,
            previous: state.previous,
            trial: matches!(standing(state.active), Some(SlotState::Pending { .. })),
            gave_up: standing(state.active.other()) == Some(SlotState::Bad),
        }
    }

    /// WolfFiles' volume, and a blank persistent disk waiting for
    /// `disk format` (ADR-0342) or `disk install` (ADR-0437).
    /// Where the package is that a question is about: a file of the program's
    /// own to install, or just the name of the one to remove.
    fn package_place(kind: questions::Kind, program: &str, name: &questions::Name) -> Line<80> {
        let mut path = Line::new();
        if kind == questions::Kind::Install {
            for part in ["data/", program, "/"] {
                path.put(part.as_bytes());
            }
        }
        path.put(name.as_str().as_bytes());
        path
    }

    struct ShellVolume<'f>(&'f mut Files<'static>, &'f mut Option<&'static mut dyn wolf_files::Disk>);

    impl ShellVolume<'_> {
        fn mounted(&self) -> bool {
            #[cfg(wolfos_desktop)]
            { !self.0.exists(crate::app_files::mount::ROOT) }
            #[cfg(not(wolfos_desktop))]
            { false }
        }

        /// The disk is everybody's: who is not the owner leaves it as it is.
        fn owner_only(&self) -> Result<(), &'static [u8]> {
            #[cfg(any(test, wolfos_desktop))]
            if !self.0.all_seen() {
                return Err(b"only_the_owner_may");
            }
            Ok(())
        }

        fn system(&self, path: &str) -> bool {
            #[cfg(wolfos_desktop)]
            { self.mounted() && crate::app_files::mount::is_system_path(path) }
            #[cfg(not(wolfos_desktop))]
            { let _ = path; false }
        }

        #[cfg(wolfos_desktop)]
        fn boot() -> crate::app_files::mount::BootFiles {
            crate::desktop_session::boot_files()
        }

        #[cfg(wolfos_desktop)]
        fn boot_error(error: crate::app_files::Fail) -> &'static [u8] {
            use crate::app_files::Fail;
            match error {
                Fail::Permission => b"read_only",
                Fail::NotFound => b"not_found",
                Fail::Folder => b"is_a_folder",
                Fail::TooLarge => b"too_large",
                Fail::Io => b"io",
                Fail::Full => b"no_space",
                Fail::Exists => b"already_exists",
                Fail::NotEmpty => b"not_empty",
                Fail::BadPlace => b"into_itself",
            }
        }
    }

    impl super::desktop_shell::Volume for ShellVolume<'_> {
        fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), &'static [u8]> {
            #[cfg(wolfos_desktop)]
            if self.system(path) {
                return Self::boot().list(path, each).map_err(Self::boot_error);
            }
            let mut add_mount = path.is_empty() && self.mounted();
            self.0.folder(path, &mut |entry| {
                if add_mount && (!entry.is_dir() || entry.name() > "system") {
                    each("system", true, 0);
                    add_mount = false;
                }
                each(entry.name(), entry.is_dir(), entry.size);
            }).map_err(wolf_files::error_name)?;
            if add_mount { each("system", true, 0); }
            Ok(())
        }
        fn kind(&mut self, path: &str) -> Option<bool> {
            #[cfg(wolfos_desktop)]
            if self.system(path) {
                return match Self::boot().bytes(path) {
                    Ok(_) => Some(false),
                    Err(crate::app_files::Fail::Folder) => Some(true),
                    Err(_) => None,
                };
            }
            self.0.entry(path).map(|entry| entry.is_dir())
        }
        fn program_for(&mut self, path: &str) -> Option<&'static str> {
            if self.system(path) { wolfos_model::file_kinds::shown_by(path) } else { self.0.program_for(path) }
        }
        fn writable(&mut self, path: &str) -> bool {
            !self.system(path)
        }
        fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, &'static [u8]> {
            #[cfg(wolfos_desktop)]
            if self.system(path) {
                return crate::app_files::mount::read_boot(&Self::boot(), path, out).map_err(Self::boot_error);
            }
            self.0.read_file(path, out).map_err(wolf_files::error_name)
        }
        fn write(&mut self, path: &str, data: &[u8]) -> Result<(), &'static [u8]> {
            if self.system(path) { return Err(b"read_only"); }
            self.0.write_file(path, data).map_err(wolf_files::error_name)
        }
        fn make_folder(&mut self, path: &str) -> Result<(), &'static [u8]> {
            if self.system(path) { return Err(b"read_only"); }
            self.0.make_folder(path).map_err(wolf_files::error_name)
        }
        fn remove(&mut self, path: &str) -> Result<(), &'static [u8]> {
            if self.system(path) { return Err(b"read_only"); }
            self.0.remove(path).map_err(wolf_files::error_name)
        }
        fn rename(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]> {
            if self.system(from) || self.system(to) { return Err(b"read_only"); }
            self.0.rename(from, to).map_err(wolf_files::error_name)
        }
        fn copy(&mut self, from: &str, to: &str) -> Result<(), &'static [u8]> {
            if self.system(to) { return Err(b"read_only"); }
            #[cfg(wolfos_desktop)]
            if self.system(from) {
                let bytes = Self::boot().bytes(from).map_err(Self::boot_error)?;
                return self.0.write_file(to, bytes).map_err(wolf_files::error_name);
            }
            self.0.copy_file(from, to).map_err(wolf_files::error_name)
        }
        fn trash(&mut self, path: &str) -> Result<(), &'static [u8]> {
            self.0.trash(path).map_err(wolf_files::error_name)
        }
        fn put_back(&mut self, name: &str) -> Result<(), &'static [u8]> {
            self.0.put_back(name).map_err(wolf_files::error_name)
        }
        fn trashed(&mut self, each: &mut dyn FnMut(&str, Option<&str>)) {
            self.0.trashed(each);
        }
        fn empty_trash(&mut self) -> Result<(), &'static [u8]> {
            self.0.empty_trash().map_err(wolf_files::error_name)
        }
        fn trash_ready(&mut self) -> bool {
            self.0.trash_ready(wolf_files::BY_SHELL)
        }
        fn ready(&mut self, path: &str, copies: bool) -> bool {
            self.system(path) || self.0.ready(wolf_files::BY_SHELL, path, copies) && self.0.package_ready(wolf_files::BY_SHELL, path)
        }
        fn settled(&mut self) -> bool {
            self.0.settled()
        }
        fn checked(&mut self) -> bool {
            self.0.checked()
        }
        fn eject(&mut self) -> Result<(), &'static [u8]> {
            self.owner_only()?;
            self.0.eject().map_err(wolf_files::error_name)
        }
        fn settle(&mut self) -> Result<(), &'static [u8]> {
            self.0.settle().map_err(wolf_files::error_name)
        }
        fn check(&mut self, bad: &mut dyn FnMut(&str, &'static [u8])) -> Result<(u32, u64, u32), &'static [u8]> {
            let read = self.0.check(&mut |path, why| bad(path, wolf_files::error_name(why))).map_err(wolf_files::error_name)?;
            Ok((read.files, read.bytes, read.bad))
        }
        #[cfg(any(test, wolfos_desktop))]
        fn sealing(&mut self) -> Seals {
            self.0.seal_kind()
        }
        #[cfg(any(test, wolfos_desktop))]
        fn people(&mut self, each: &mut dyn FnMut(&str, bool)) {
            if self.0.all_seen() {
                self.0.read_people();
            }
            let people = &self.0.people;
            for person in 0..people.count() {
                each(people.name(person), person == people.now());
            }
        }
        #[cfg(any(test, wolfos_desktop))]
        fn change_people(&mut self, change: super::desktop_shell::PeopleChange, name: &str) -> Result<(), &'static [u8]> {
            use super::desktop_shell::PeopleChange;
            self.owner_only()?;
            match change {
                PeopleChange::Add => self.0.add_person(name),
                PeopleChange::Remove => self.0.remove_person(name),
                PeopleChange::Call => self.0.name_owner(name),
            }.map_err(wolf_files::error_name)
        }
        fn storage(&mut self) -> super::desktop_shell::Storage {
            super::desktop_shell::Storage {
                persistent: self.0.on_disk(),
                kib: self.0.capacity_kib(),
                progress: self.0.progress(),
                spare_sectors: self.1.as_ref().map(|disk| disk.blocks()),
                system: self.0.system().map(|state| match state {
                    Ok(state) => Ok(installed(state)),
                    Err(why) => Err(wolf_files::system_error_name(wolf_files::SystemError::Disk(why))),
                }),
            }
        }
        fn install_system(&mut self) -> Result<u64, &'static [u8]> {
            self.owner_only()?;
            let disk = self.1.take().ok_or(&b"no_blank_disk"[..])?;
            match self.0.install(disk) {
                Ok(()) => Ok(self.0.capacity_kib()),
                Err((disk, why)) => {
                    *self.1 = Some(disk);
                    Err(wolf_files::system_error_name(why))
                }
            }
        }
        fn update_system(&mut self) -> Result<Installed, &'static [u8]> {
            self.owner_only()?;
            self.0.update_system().map(installed).map_err(wolf_files::system_error_name)
        }
        fn rollback_system(&mut self) -> Result<Installed, &'static [u8]> {
            self.owner_only()?;
            self.0.rollback_system().map(installed).map_err(wolf_files::system_error_name)
        }
        fn start_is_measured(&mut self) -> Result<(), &'static [u8]> {
            self.0.start_is_measured().map_err(str::as_bytes)
        }
        fn trust_medium(&mut self) -> Result<Installed, &'static [u8]> {
            self.owner_only()?;
            self.0.trust_medium().map(installed).map_err(wolf_files::system_error_name)
        }
        fn check_system(&mut self, each: &mut dyn FnMut(Slot, bool)) -> Result<(), &'static [u8]> {
            self.0.check_kernels(each).map_err(wolf_files::system_error_name)
        }
        fn format_spare(&mut self) -> Result<u64, &'static [u8]> {
            self.owner_only()?;
            let disk = self.1.take().ok_or(&b"no_blank_disk"[..])?;
            match self.0.format_disk(disk) {
                Ok(()) => Ok(self.0.capacity_kib()),
                Err((disk, why)) => {
                    *self.1 = Some(disk);
                    Err(match why {
                        wolf_files::DiskError::BlockSize => b"block_size",
                        wolf_files::DiskError::NotBlank => b"not_blank_left_untouched",
                        wolf_files::DiskError::Fs(error) => wolf_files::error_name(error),
                    })
                }
            }
        }
    }

    /// `untitled.txt`, then `untitled2.txt` and on; its length in `out`.
    fn untitled(n: u32, out: &mut [u8; 24]) -> usize {
        let mut len = 0;
        let mut put = |bytes: &[u8]| {
            out[len..len + bytes.len()].copy_from_slice(bytes);
            len += bytes.len();
        };
        put(b"untitled");
        if n > 1 {
            let digits = [b'0' + (n / 10) as u8 % 10, b'0' + (n % 10) as u8];
            put(if n >= 10 { &digits } else { &digits[1..] });
        }
        put(b".txt");
        len
    }

    impl<'a> Desk<'a> {
        /// The status bar at the top, the terminal centred below it and
        /// the monitor at the right, each application in its frame, the
        /// terminal on top and focused. Nothing is composed yet.
        // Out of line: its temporaries are large, and inlined into the
        // session they would stay on the boot stack for good.
        #[inline(never)]
        pub fn open(width: u32, height: u32, buffers: Buffers<'a>) -> Result<Self, DeskError> {
            if !wolfos_model::display_viewport::logical_valid(width, height) {
                return Err(DeskError::Screen);
            }
            let Buffers {
                settings_window,
                terminal_window,
                wolf_files,
                files_window,
                editor_window,
                wolf_editor,
                programs,
                program_depth,
                program_images,
                image_memory,
                program_windows,
                input,
                reader,
                helper,
                speaker,
                console,
                words,
                more,
            } = buffers;
            let room = program_depth.len();
            if program_images.len() < IMAGE_POOL {
                return Err(Error::InvalidImage.into());
            }
            let mut desktop = Compositor::<WINDOWS>::new(width, height, BACKGROUND)?;
            let mut status = Status::small(Layout::Us);
            status.open_painted(&mut desktop, STATUS_ID, 0, 0, (COLS, 2))?;
            desktop.resize_painted(STATUS_ID, width, BELOW_STATUS)?;
            // Raised whenever it is shown.
            input.window.open_painted(&mut desktop, INPUT_ID, 0, 0, (INPUT_COLS, INPUT_ROWS))?;
            desktop.set_hidden(INPUT_ID, true)?;
            helper.caption.open_painted(&mut desktop, CAPTION_ID, 0, 0, (CAPTION_COLS, CAPTION_ROWS))?;
            helper.caption.set_zoom(&mut desktop, CAPTION_ZOOM)?;
            desktop.set_hidden(CAPTION_ID, true)?;
            desktop.add_painted(BOARD_ID, 0, 0, width, screen_keys::height(height))?;
            desktop.set_hidden(BOARD_ID, true)?;
            for id in SNAP_IDS {
                desktop.add_painted(id, 0, 0, STRIP, STRIP)?;
                desktop.let_through(id)?;
                desktop.set_hidden(id, true)?;
            }
            let (pw, ph) = (PanelWindow::WIDTH + 2 * INPUT_MARGIN as u32, PanelWindow::HEIGHT + 2 * INPUT_MARGIN as u32);
            helper.panel.open_painted(&mut desktop, PANEL_ID, width as i32 - pw as i32, BELOW_STATUS as i32, (PANEL_COLS, PANEL_ROWS))?;
            desktop.resize_painted(PANEL_ID, pw, ph)?;
            desktop.set_hidden(PANEL_ID, true)?;
            let qw = (question_text::COLS * CELL_W) as u32 + 2 * INPUT_MARGIN as u32;
            let qh = (question_text::ROWS * CELL_H) as u32 + 2 * INPUT_MARGIN as u32;
            let (qx, qy) = (width.saturating_sub(qw) as i32 / 2, (BELOW_STATUS + MARGIN) as i32);
            helper.question.open_painted(&mut desktop, QUESTION_ID, qx, qy, (question_text::COLS, question_text::ROWS))?;
            desktop.resize_painted(QUESTION_ID, qw, qh)?;
            desktop.set_hidden(QUESTION_ID, true)?;
            desktop.add_painted(VIEW_ID, 0, 0, 1, 1)?;
            desktop.set_hidden(VIEW_ID, true)?;
            desktop.add_painted(PREVIEW_ID, 0, 0, 1, 1)?;
            desktop.let_through(PREVIEW_ID)?;
            desktop.set_hidden(PREVIEW_ID, true)?;
            let work = height - BELOW_STATUS - taskbar::HEIGHT;
            // The programs' windows wait hidden at their smallest size
            // until a program asks for one (ADR-0349), below every other
            // window.
            for (slot, pixels) in programs.into_iter().enumerate() {
                let app = PROGRAM_IDS[slot];
                let (w, h) = (app_windows::MIN_W, app_windows::MIN_H);
                let (fw, fh) = window_frame::outer_resizable(w, h);
                if pixels.len() < PROGRAM_PIXELS || pixels.len() != room {
                    return Err(Error::InvalidImage.into());
                }
                pixels[..(w * h) as usize].fill(PROGRAM_BACKGROUND);
                let (fx, fy) = (MARGIN as i32 + 60 + 40 * slot as i32, (BELOW_STATUS + MARGIN + 40) as i32 + 30 * slot as i32);
                desktop.add_painted(app + FRAME, fx, fy, fw, fh)?;
                desktop.add_editable(app, fx + OFFSET.0, fy + OFFSET.1, w, h, pixels, true)?;
                desktop.set_hidden(app + FRAME, true)?;
                desktop.set_hidden(app, true)?;
            }
            let (mw, mh) = MONITOR_FRAME;
            let (mx, my) = ((width - mw - MARGIN) as i32, (BELOW_STATUS + MARGIN) as i32);
            desktop.add_painted(MONITOR_ID + FRAME, mx, my, mw, mh)?;
            let mut monitor = Monitor::small(Layout::Us);
            monitor.open_painted(&mut desktop, MONITOR_ID, mx + OFFSET.0, my + OFFSET.1, (MONITOR_COLS, MONITOR_ROWS))?;
            // WolfSettings starts closed, its windows hidden in place.
            let (sw, sh) = SETTINGS_FRAME;
            let (ex, ey) = (((width - sw) / 2) as i32 + 40, (BELOW_STATUS + (work / 4).min(work - sh)) as i32);
            desktop.add_painted(SETTINGS_ID + FRAME, ex, ey, sw, sh)?;
            settings_window.open_painted(
                &mut desktop, SETTINGS_ID, ex + OFFSET.0, ey + OFFSET.1, (SETTINGS_COLS, SETTINGS_ROWS),
            )?;
            desktop.set_hidden(SETTINGS_ID + FRAME, true)?;
            desktop.set_hidden(SETTINGS_ID, true)?;
            // WolfFiles starts closed too, at the left of the work area.
            let (fw, fh) = FILES_FRAME;
            let (fx, fy) = (MARGIN as i32, (BELOW_STATUS + work - fh - MARGIN) as i32);
            desktop.add_painted(FILES_ID + FRAME, fx, fy, fw, fh)?;
            files_window.open_painted(&mut desktop, FILES_ID, fx + OFFSET.0, fy + OFFSET.1, (FILES_COLS, FILES_ROWS))?;
            desktop.set_hidden(FILES_ID + FRAME, true)?;
            desktop.set_hidden(FILES_ID, true)?;
            // WolfEditor starts closed, near the top of the work area.
            let (dw, dh) = EDITOR_FRAME;
            let (dx, dy) = (((width - dw) / 2) as i32, (BELOW_STATUS + MARGIN) as i32);
            desktop.add_painted(EDITOR_ID + FRAME, dx, dy, dw, dh)?;
            editor_window.open_painted(&mut desktop, EDITOR_ID, dx + OFFSET.0, dy + OFFSET.1, (EDITOR_COLS, EDITOR_ROWS))?;
            desktop.set_hidden(EDITOR_ID + FRAME, true)?;
            desktop.set_hidden(EDITOR_ID, true)?;
            // The launcher starts closed, right above the Wolf button.
            let by = (height - taskbar::HEIGHT) as i32;
            let (lw, lh) = (LauncherWindow::WIDTH + 2 * INPUT_MARGIN as u32, LauncherWindow::HEIGHT + 2 * INPUT_MARGIN as u32);
            let lx = (taskbar::start_x(width) + taskbar::START_W) as i32 - lw as i32;
            let ly = by - lh as i32;
            helper.launcher_window.open_painted(&mut desktop, LAUNCHER_ID, lx, ly, (launcher::COLS, launcher::ROWS))?;
            desktop.resize_painted(LAUNCHER_ID, lw, lh)?;
            desktop.set_hidden(LAUNCHER_ID, true)?;
            let (tw, th) = TERMINAL_FRAME;
            let tx = ((width - tw) / 2) as i32;
            // The smallest canvas has no room for all rows.
            let rows = ROWS.min(((work - window_frame::TITLE_H - window_frame::GRIP) / CELL_H as u32) as usize);
            let th = th - ((ROWS - rows) * CELL_H) as u32;
            let ty = (BELOW_STATUS + (work - th) / 2) as i32;
            desktop.add_painted(TERMINAL_ID + FRAME, tx, ty, tw, th)?;
            terminal_window.open_painted(&mut desktop, TERMINAL_ID, tx + OFFSET.0, ty + OFFSET.1, (COLS, rows))?;
            let term = terminal_window;
            desktop.add_painted(TASKBAR_ID, 0, by, width, taskbar::HEIGHT)?;
            input.words = words;
            desktop.focus(TERMINAL_ID)?;
            desktop.raise(TASKBAR_ID)?;
            for id in APPS.map(|app| app + FRAME).into_iter().chain(SHEETS) {
                desktop.set_margin(id, SHADOW_REACH)?;
            }
            Ok(Self {
                desktop,
                status,
                term,
                monitor,
                settings_window,
                files_window,
                files: wolf_files,
                opened: (0, 0),
                editor_window,
                editor: wolf_editor,
                saves: (0, 0),
                saving: None,
                progress: Progress::default(),
                leaving: None,
                told: false,
                checking: false,
                stored: None,
                stored_network: false,
                settings_saves: 0,
                settings: Settings::new(),
                audio: wolfos_model::audio_service::Controls::new(),
                launched_from: None,
                gui_tap: false,
                speed: 1,
                display: None,
                setup: Setup::PLAIN,
                laid: Setup::PLAIN,
                dressed: false,
                even: false,
                main: 0,
                densities: [None; SCREENS],
                screens: None,
                second: None,
                outputs: Setup::PLAIN.arrange([Some((width, height)), None]).ok_or(DeskError::Screen)?.1,
                trying: None,
                chosen: [None; SCREENS],
                enter: false,
                zone: 0,
                minute: None,
                running: APPS.map(|app| app == TERMINAL_ID || app == MONITOR_ID),
                shown: None,
                pending: (None, Action::None),
                facts: Facts::default(),
                irqs: (0, 0),
                router: Router::new(MOVE_KEY).framed(FRAME),
                shell: Shell::new(),
                tabs: [const { None }; TABS],
                tab: 0,
                tab_count: 1,
                pair: None,
                more,
                width,
                height,
                layout: KeyLayout::TurkishQ,
                other: KeyLayout::Us,
                input,
                reader,
                helper,
                speaker,
                console,
                alt: false,
                altgr: false,
                caps: false,
                shift: false,
                ctrl: false,
                gui: false,
                sticky: Sticky::NEW,
                swallow_tab: false,
                drag: None,
                restore: [None; 3],
                active: None,
                commands: 0,
                procs: None,
                ended: 0,
                selected: 0,
                monitor_page: 0,
                device_view: DeviceView::List,
                device_row: 0,
                device_said: "",
                radio_page: bluetooth_page::Page::new(),
                finding: None,
                charge: None,
                watching: None,
                cores: CoreSample::new(),
                now: 0,
                notice: None,
                spare: None,
                windows: {
                    *program_windows = AppWindows::new();
                    program_windows
                },
                program_keys: Keymap::new(Layout::TurkishQ),
                program_restore: [None; app_windows::SLOTS],
                program_depth,
                gpu: wolfgpu::Gpu::new(gpu_quota(surface(room))),
                surfaces: [None; app_windows::SLOTS],
                image_pixels: program_images,
                image_memory: {
                    *image_memory = ImageMemory::new(IMAGE_POOL as u32, IMAGE_ALIGN);
                    image_memory
                },
                glyphs: None,
            })
        }

        /// The programs WolfShell's `run` lists, and the processes it
        /// starts them as.
        pub fn set_programs(&mut self, programs: Programs, procs: &'a mut dyn Processes) {
            self.shell.set_programs(programs);
            self.procs = Some(procs);
            self.apply_network();
        }

        /// A blank persistent disk the shell's `disk format` may use.
        pub fn set_spare_disk(&mut self, disk: &'static mut dyn wolf_files::Disk) {
            self.spare = Some(disk);
        }

        /// A whole file, for a program's READ call (ADR-0343).
        pub fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, wolf_files::Error> {
            self.files.read_file(path, out)
        }

        /// How far the changes made so far have come (ADR-0482); `None` if they
        /// are only in memory.
        #[cfg(any(test, wolfos_desktop))]
        pub fn progress(&self) -> Option<Progress> {
            self.files.on_disk().then(|| self.files.progress())
        }

        /// Whether `read_file` of `path` would not wait for the disk, nor
        /// starting it if it is a program (ADR-0481).
        #[cfg(wolfos_desktop)]
        pub fn ready(&mut self, who: u64, path: &str) -> bool {
            self.files.ready(who, path, false) && self.files.package_ready(who, path)
        }

        /// Whether a file of `bytes` can be written without waiting for it.
        #[cfg(wolfos_desktop)]
        pub fn room(&mut self, who: u64, bytes: usize) -> bool {
            self.files.room(who, bytes)
        }

        /// The files themselves, for those programs read and write in parts
        /// (ADR-0532).
        #[cfg(wolfos_desktop)]
        pub fn files(&mut self) -> &mut Files<'static> {
            self.files
        }

        /// Start the installed program at `path` for another program
        /// (ADR-0439), as `run` would.
        #[cfg(wolfos_desktop)]
        pub fn spawn_installed(&mut self, procs: &mut dyn Processes, name: &str, path: &str, args: &[u8]) -> Result<u64, &'static str> {
            procs.spawn_file(name, path, &mut ShellVolume(&mut *self.files, &mut self.spare), args)
        }

        /// A program's own folder, for its CREATE calls (ADR-0345).
        pub fn make_folder(&mut self, path: &str) -> Result<(), wolf_files::Error> {
            self.files.make_folder(path)
        }

        /// Remove a file or empty folder for a program (ADR-0442).
        #[cfg(wolfos_desktop)]
        pub fn remove_entry(&mut self, path: &str) -> Result<(), wolf_files::Error> {
            self.files.remove(path)
        }

        /// Rename a file or folder for a program.
        #[cfg(wolfos_desktop)]
        pub fn rename_entry(&mut self, from: &str, to: &str) -> Result<(), wolf_files::Error> {
            self.files.rename(from, to)
        }

        /// The size of what is at `path`, and whether it is a folder.
        #[cfg(wolfos_desktop)]
        pub fn entry_info(&self, path: &str) -> Option<(u64, bool)> {
            self.files.entry(path).map(|entry| (entry.size, entry.is_dir()))
        }

        /// When what is at `path` was last written, if that is known.
        #[cfg(wolfos_desktop)]
        pub fn entry_date(&self, path: &str) -> Option<u64> {
            self.files.entry(path)?.date()
        }

        /// Check the primary volume for a mount-name collision.
        #[cfg(wolfos_desktop)]
        pub fn primary_entry_exists(&self, path: &str) -> bool {
            self.files.entry(path).is_some()
        }

        /// Whether `path` is a folder.
        pub fn is_folder(&self, path: &str) -> bool {
            self.files.entry(path).is_some_and(|entry| entry.is_dir())
        }

        /// Each entry of the folder at `path` (`""` is the root), as
        /// WolfFiles lists it: folders first, then files by name (ADR-0354).
        pub fn list_folder(&self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), wolf_files::Error> {
            self.files.folder(path, &mut |entry| each(entry.name(), entry.is_dir()))
        }

        /// A whole file a program saved (ADR-0345), in one transaction.
        pub fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), wolf_files::Error> {
            self.files.write_file(path, data)
        }

        /// A program changed the volume: WolfFiles shows it.
        pub fn files_changed(&mut self) -> Result<(), DeskError> {
            self.files.refresh();
            self.show_files()
        }

        /// Whether WolfFiles' volume is on a persistent disk.
        #[cfg(protected_desktop)]
        pub fn disk_mark(&mut self) -> Option<[u8; 2 * crate::wolf_files::BLOCK]> {
            self.files.disk_mark()
        }

        /// WolfFiles itself, for its disk's sake.
        #[cfg(wolfos_desktop)]
        pub fn volume_files(&mut self) -> &mut crate::wolf_files::Files<'static> {
            self.files
        }

        pub fn files_on_disk(&self) -> bool {
            self.files.on_disk()
        }

        /// The tab of WolfTerminal that waits for a program for which `runs`
        /// is true.
        pub fn tab_of(&self, runs: &dyn Fn(u64) -> bool) -> Option<usize> {
            (0..self.tab_count).find(|&n| self.shell_of(n).and_then(Shell::foreground).is_some_and(runs))
        }

        fn shell_of(&self, n: usize) -> Option<&Shell> {
            if n == self.tab { Some(&self.shell) } else { self.tabs.get(n)?.as_ref().map(|tab| &*tab.shell) }
        }

        /// Do something in tab `n`, whether it shows or not.
        pub fn in_tab<T>(&mut self, n: usize, does: impl FnOnce(&mut Self) -> T) -> T {
            let now = self.tab;
            if n == now || !self.exchange(n) {
                return does(self);
            }
            self.helper.unseen = true;
            let done = does(self);
            self.helper.unseen = false;
            self.exchange(now);
            done
        }

        /// Have tab `n` be the one that is in the window. Whether there is one.
        fn exchange(&mut self, n: usize) -> bool {
            let Some(mut other) = self.tabs.get_mut(n).filter(|_| n < self.tab_count).and_then(Option::take) else { return false };
            core::mem::swap(&mut self.term, &mut other.term);
            core::mem::swap(&mut self.console, &mut other.console);
            core::mem::swap(&mut self.shell, other.shell);
            self.term.stand_for(other.term);
            self.tabs[self.tab] = Some(other);
            self.tab = n;
            true
        }

        /// Which part of the window tab `n` has when it shows.
        fn side(&self, n: usize) -> Side {
            match self.pair {
                Some((left, _)) if left == n => Side::Left,
                Some((_, right)) if right == n => Side::Right,
                _ => Side::Whole,
            }
        }

        /// The tab that stands beside the one that has the keyboard.
        fn beside(&self) -> Option<usize> {
            let (left, right) = self.pair?;
            [(left, right), (right, left)].into_iter().find(|&(own, _)| own == self.tab).map(|(_, other)| other)
        }

        /// Give the tabs the parts of the window they have, at its size.
        fn set_sides(&mut self) {
            self.term.set_side(self.side(self.tab));
            for n in 0..self.tab_count {
                let side = self.side(n);
                if let Some(tab) = &mut self.tabs[n] {
                    tab.term.side = side;
                    tab.term.stand_for(self.term);
                }
            }
        }

        /// The tab that is at a place of the window across.
        fn pane_at(&self, x: i32) -> usize {
            let Some(other) = self.beside() else { return self.tab };
            let col = self.term.at(x, 0).1;
            if (0..self.term.grid().0 as i32).contains(&col) || self.tabs[other].as_ref().is_none_or(|tab| !(0..tab.term.grid().0 as i32).contains(&tab.term.at(x, 0).1)) { self.tab } else { other }
        }

        /// Have another tab stand beside the one that shows, or no longer.
        #[inline(never)]
        fn split(&mut self) -> Result<(), DeskError> {
            if self.beside().is_some() {
                self.pair = None;
            } else {
                if self.term.whole().0 < SPLIT_LEAST {
                    return self.hint(b"The window is too narrow for two beside each other");
                }
                let left = self.tab;
                if self.tab_count == 1 {
                    self.new_tab()?;
                }
                let right = if left + 1 < self.tab_count { left + 1 } else { 0 };
                self.pair = Some((left, right));
            }
            self.set_sides();
            self.tabs_changed()
        }

        /// Show tab `n`.
        fn show_tab(&mut self, n: usize) -> Result<(), DeskError> {
            // What was looked for was in the other one.
            self.finding = None;
            if n != self.tab {
                self.exchange(n);
            }
            self.tabs_changed()
        }

        fn tabs_changed(&mut self) -> Result<(), DeskError> {
            for id in [TERMINAL_ID, TERMINAL_ID + FRAME] {
                let (_, _, width, height) = self.desktop.bounds(id)?;
                self.desktop.changed(id, Rect { x: 0, y: 0, width, height })?;
            }
            if self.setup.ease.reader {
                let mut line = Line::<40>::new();
                line.say(b"Tab", self.setup.words);
                line.put(b" ");
                line.number(self.tab as u64 + 1);
                line.put(b"/");
                line.number(self.tab_count as u64);
                self.hear(line.as_bytes());
            }
            Ok(())
        }

        /// One more, in the same folder, beside the one that shows.
        #[inline(never)]
        fn new_tab(&mut self) -> Result<(), DeskError> {
            let last = self.tab_count;
            if last == TABS {
                return self.hint(b"There is no room for more tabs");
            }
            if self.tabs[last].is_none() {
                self.tabs[last] = (self.more)();
            }
            let Some(new) = &mut self.tabs[last] else { return self.hint(b"There is no room for more tabs") };
            new.shell.begin_beside(&self.shell);
            *new.console = Console::new();
            new.term.clean();
            self.tab_count += 1;
            self.set_sides();
            self.show_tab(last)?;
            self.term.look_back(&mut self.desktop, isize::MIN)?;
            self.term.write(&mut self.desktop, b"\x1b[2J\x1b[H")?;
            let reply = self.shell.start();
            Ok(self.term.write(&mut self.desktop, reply.as_bytes())?)
        }

        /// Close tab `n`, or the window with its last. Nothing is ended that
        /// still runs in it.
        #[inline(never)]
        fn close_tab(&mut self, n: usize) -> Result<(), DeskError> {
            if self.shell_of(n).is_none_or(|shell| shell.foreground().is_some()) {
                return self.hint(b"A program runs in this tab: end it first");
            }
            if self.tab_count == 1 {
                return self.close(TERMINAL_ID);
            }
            if n == self.tab {
                self.show_tab(if n + 1 < self.tab_count { n + 1 } else { n - 1 })?;
            }
            // It waits after the last one, to be used again.
            self.tabs[n..self.tab_count].rotate_left(1);
            self.tab_count -= 1;
            if self.tab > n {
                self.tab -= 1;
            }
            self.pair = self.pair.filter(|pair| pair.0 != n && pair.1 != n).map(|(left, right)| (left - usize::from(left > n), right - usize::from(right > n)));
            self.set_sides();
            self.tabs_changed()
        }

        /// Where the tabs are in a title bar `width` wide: the first one's left
        /// edge, how wide each is, and the left edge of the sign for another.
        fn tab_places(&self, width: u32) -> (u32, u32, u32) {
            let (from, to) = window_frame::title_room(width);
            let more = to.saturating_sub(TAB_MORE);
            (from, (more.saturating_sub(from) / self.tab_count as u32).min(TAB_W), more)
        }

        /// A press on WolfTerminal's title bar: whether it was on a tab.
        fn tab_press(&mut self, x: i32, width: u32) -> Result<bool, DeskError> {
            let (from, each, more) = self.tab_places(width);
            let x = x.max(0) as u32;
            if (more..more + TAB_MORE).contains(&x) {
                self.focus_app(TERMINAL_ID)?;
                self.new_tab()?;
                return Ok(true);
            }
            let Some(n) = x.checked_sub(from).map(|x| (x / each.max(1)) as usize).filter(|&n| self.tab_count > 1 && n < self.tab_count) else { return Ok(false) };
            self.focus_app(TERMINAL_ID)?;
            // The one that shows has a cross at its end.
            if n == self.tab && x + TAB_MORE - 4 >= from + (n as u32 + 1) * each && each > 3 * TAB_MORE {
                self.close_tab(n)?;
            } else {
                self.show_tab(n)?;
            }
            Ok(true)
        }

        /// The tabs by their folders in WolfTerminal's title bar, and the sign
        /// for another.
        #[inline(never)]
        fn paint_tabs(&self, width: u32, focused: bool, painter: &mut Painter<'_, '_>) {
            let (style, (from, each, more)) = (self.style(), self.tab_places(width));
            let (t, high) = (style.tokens(), window_frame::TITLE_H);
            let ink = if focused && !style.strong() { t.ink } else { t.soft };
            let letters = Letters { em: STATUS_EM, colour: ink, bold: true };
            let ink = if style.strong() && focused { t.surface } else { ink };
            let wide = window_frame::words_width(painter, b"+", STATUS_EM + 40);
            window_frame::words(painter, ((more + TAB_MORE.saturating_sub(wide) / 2) as i32, 0), high, wide + 2, b"+", Letters { em: STATUS_EM + 40, colour: ink, ..letters });
            if self.tab_count == 1 {
                return;
            }
            for n in 0..self.tab_count {
                let (x, now) = ((from + n as u32 * each) as i32, n == self.tab);
                let (ground, ink) = if now { (t.surface, t.ink) } else { (if style.strong() { t.surface } else { t.raised }, t.soft) };
                painter.round(x, 4, each - 4, high - 6, style.inner(), ground);
                if now {
                    painter.fill(x + 6, high as i32 - 4, each - 16, 2, style.accent());
                }
                let Some(shell) = self.shell_of(n) else { continue };
                let mut line = Line::<64>::new();
                line.number(n as u64 + 1);
                line.put(if shell.foreground().is_some() { b" \xe2\x80\xa2 " } else { b" " });
                line.put(shell.folder().as_bytes());
                let close = if now && each > 3 * TAB_MORE { TAB_MORE - 6 } else { 0 };
                window_frame::words(painter, (x + 8, 2), high - 4, each.saturating_sub(16 + close), line.as_bytes(), Letters { colour: ink, bold: now, ..letters });
                if close != 0 {
                    cross(painter, (x + each as i32 - 4 - close as i32, 4, close, high - 6), t.soft);
                }
            }
        }

        /// Serve a call for WolfTerminal's keys of a program that `may` have
        /// them, made and served at these ticks (ADR-0551).
        pub fn console_call(
            &mut self, may: bool, number: u64, args: [u64; 3], ticks: (u64, u64), memory: &mut (impl console_input::UserMemory + ?Sized),
        ) -> console_input::Answer {
            self.console.belongs_to(self.shell.foreground());
            self.console.call(may, number, args, ticks, &OnTerminal { window: &mut self.term, desktop: &mut self.desktop }, memory)
        }

        /// It changes when there is something new for `pid` in its windows or in
        /// WolfTerminal, if it `may` have its keys (ADR-0567).
        pub fn news(&mut self, pid: u64, may: bool) -> [u64; 2] {
            self.console.belongs_to(self.shell.foreground());
            let keys = if may { self.console.news(&OnTerminal { window: &mut self.term, desktop: &mut self.desktop }) } else { 0 };
            [self.windows.news(pid), keys]
        }

        /// Keys for the program WolfTerminal waits for. Whether it is to end.
        fn console_typed(&mut self, bytes: &[u8]) -> bool {
            self.console.belongs_to(self.shell.foreground());
            let mut screen = OnTerminal { window: &mut self.term, desktop: &mut self.desktop };
            self.console.typed(bytes, self.now, &mut screen) == console_input::Typed::Stop
        }

        /// Output of the program WolfTerminal waits for, or one it started: it
        /// may move the cursor and choose colours.
        pub fn console_output(&mut self, bytes: &[u8]) -> Result<(), DeskError> {
            self.console.belongs_to(self.shell.foreground());
            let returns = self.console.returns();
            for part in bytes.split_inclusive(|&b| b == b'\n') {
                match part.strip_suffix(b"\n") {
                    Some(line) if returns => {
                        self.term.write(&mut self.desktop, line)?;
                        self.term.write(&mut self.desktop, b"\r\n")?;
                    }
                    _ => self.term.write(&mut self.desktop, part)?,
                }
                if self.term.term.take_asked() {
                    let (row, column) = self.term.term.cursor();
                    let mut told = Line::<24>::new();
                    told.put(b"\x1b[");
                    told.number(row as u64 + 1);
                    told.put(b";");
                    told.number(column as u64 + 1);
                    told.put(b"R");
                    self.console.answered(told.as_bytes());
                }
            }
            self.hear(bytes);
            Ok(())
        }

        /// Output a process wrote, shown in WolfTerminal.
        pub fn process_output(&mut self, bytes: &[u8], dropped: bool) -> Result<(), DeskError> {
            let reply = self.shell.output(bytes, dropped);
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            self.hear(reply.as_bytes());
            Ok(())
        }

        /// A process ended: WolfTerminal says how, and the prompt returns
        /// if it was the foreground. The program that started it (`heard`)
        /// says itself what came of one it uses, unless it broke.
        pub fn process_ended(&mut self, info: &ProcInfo, heard: bool) -> Result<(), DeskError> {
            let tab = self.tab_of(&|pid| pid == info.pid).unwrap_or(self.tab);
            self.in_tab(tab, |desk| desk.ended_here(info, heard))?;
            // Whether something runs in it is seen in its tab.
            if self.tab_count > 1 { self.tabs_changed() } else { Ok(()) }
        }

        fn ended_here(&mut self, info: &ProcInfo, heard: bool) -> Result<(), DeskError> {
            if heard && info.exited() {
                self.ended += 1;
                return Ok(());
            }
            let background = self.shell.foreground() != Some(info.pid);
            if !background {
                self.term.term.calm();
            }
            let reply = self.shell.ended(info);
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            self.hear(reply.as_bytes());
            self.ended += 1;
            // A background process's end is also a notice: its first
            // line, "[pid] name ...".
            if background || self.helper.unseen {
                let text = reply.as_bytes();
                self.notify(text.strip_prefix(b"\r\n").unwrap_or(text))?;
            }
            Ok(())
        }

        /// Show WolfFiles' selected file, or the one the shell named, with
        /// `program` (ADR-0444).
        #[inline(never)]
        fn show_file(&mut self, program: &'static str, from_shell: bool) -> Result<(), DeskError> {
            let mut path = [0u8; wolf_files::PATH_BYTES];
            let mut named = Line::<{ wolf_files::PATH_BYTES }>::new();
            let path = if from_shell {
                named.put(self.shell.edit_path().as_bytes());
                named.as_str()
            } else {
                let Some(path) = self.files.shown_path(&mut path) else { return Ok(()) };
                path
            };
            let mut none = NoProcesses;
            let procs: &mut dyn Processes = match self.procs.as_deref_mut() {
                Some(procs) => procs,
                None => &mut none,
            };
            let reply = self.shell.show_file(program, path, procs);
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            let text = reply.as_bytes();
            self.notify(text.strip_prefix(b"\r\n").unwrap_or(text))
        }

        /// Start a program of /apps with the file that was opened.
        #[inline(never)]
        fn show_file_with(&mut self, opener: Opener) -> Result<(), DeskError> {
            let mut path = [0u8; wolf_files::PATH_BYTES];
            let mut named = Line::<{ wolf_files::PATH_BYTES }>::new();
            named.put(self.files.shown_path(&mut path).unwrap_or("").as_bytes());
            let mut none = NoProcesses;
            let procs: &mut dyn Processes = match self.procs.as_deref_mut() {
                Some(procs) => procs,
                None => &mut none,
            };
            let reply = self.shell.show_file_with(opener.name(), named.as_str(), &mut ShellVolume(&mut *self.files, &mut self.spare), procs);
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            let text = reply.as_bytes();
            self.notify(text.strip_prefix(b"\r\n").unwrap_or(text))
        }

        /// After processes ran: WolfMonitor again, and what to repaint.
        pub fn after_processes(&mut self, now: u64, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            if let Some(procs) = self.procs.as_deref_mut() {
                self.helper.cpu.take(now, procs);
                self.cores.take(procs.cores());
            }
            if self.helper.usage.due(now) {
                self.count_usage(now);
            }
            self.now = now;
            match self.trying.as_ref().map(|trying| (trying.trial.left(now), trying.left)) {
                // Not confirmed: whoever is there may see nothing.
                Some((None, _)) => self.put_screen_back()?,
                Some((Some(left), shown)) if left != shown => self.show_status()?,
                _ => {}
            }
            if self.notice.as_ref().is_some_and(|(_, until)| now >= *until) {
                self.notice = None;
                self.show_status()?;
            }
            if self.helper.flash.is_some_and(|until| now >= until) {
                self.helper.flash = None;
                if self.drag.is_none() {
                    self.outline(None)?;
                }
            }
            if self.helper.watch.due(now) {
                self.watch_windows();
            }
            self.show_monitor()?;
            if self.network_now() != self.settings.net || self.radio().map(|now| now.counts()) != self.settings.radio {
                self.show_settings()?;
            }
            self.caption_follows()?;
            if self.helper.narrator.waiting() || now < self.helper.listen && self.focused().and_then(program).is_some() {
                self.narrate()?;
            }
            self.compose(screen)
        }

        /// WolfMonitor's keys: Left and Right turn its pages; on the first,
        /// Up and Down choose a process and Delete or K ends it.
        fn monitor_key(&mut self, code: u16) -> Result<(), DeskError> {
            match code {
                LEFT => {
                    self.monitor_page = (self.monitor_page + MONITOR_PAGES - 1) % MONITOR_PAGES;
                    return self.show_monitor();
                }
                RIGHT => {
                    self.monitor_page = (self.monitor_page + 1) % MONITOR_PAGES;
                    return self.show_monitor();
                }
                _ if self.monitor_page == DEVICE_PAGE => return self.device_key(code),
                _ if self.monitor_page == RADIO_PAGE => {
                    let ask = self.radio().and_then(|now| self.radio_page.key(code, &now));
                    return self.ask_radio(ask);
                }
                _ if self.monitor_page == PROGRAMS_PAGE => {
                    let ask = self.helper.list.key(code, b"");
                    return self.list_asks(ask);
                }
                _ if self.monitor_page != 0 => return Ok(()),
                _ => {}
            }
            let mut pids = [0u64; MONITOR_PROCS];
            let mut count = 0;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.each(&mut |info| {
                    if count < MONITOR_PROCS {
                        pids[count] = info.pid;
                        count += 1;
                    }
                });
            }
            match code {
                UP => self.selected = self.selected.saturating_sub(1),
                DOWN => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
                DELETE | K if self.selected < count => {
                    if let Some(procs) = self.procs.as_deref_mut() {
                        let _ = procs.kill(pids[self.selected]);
                    }
                }
                _ => return Ok(()),
            }
            self.show_monitor()
        }

        /// Where an application stands, as its taskbar button shows it.
        pub fn state(&self, app: u32) -> State {
            if !self.running[slot(app)] {
                State::Closed
            } else if self.helper.spaces.away(slot(app)) {
                State::Away
            } else if self.desktop.hidden(app).unwrap_or(true) {
                State::Minimized
            } else if self.focused() == Some(app) {
                State::Focused
            } else {
                State::Open
            }
        }

        /// Say how large the one screen is, before `start`.
        #[cfg(test)]
        pub fn set_display(&mut self, width: u64, height: u64) {
            self.display = Some((width, height));
        }

        /// The kernel's hold on the screens, before `start`: their sizes can
        /// then be changed, and a second one shows more desktop.
        pub fn set_screens(&mut self, screens: &'a mut dyn Screens) {
            self.screens = Some(screens);
            self.read_screens();
        }

        fn infos(&self) -> [Info; SCREENS] {
            match self.screens.as_deref() {
                Some(screens) => core::array::from_fn(|n| screens.info(n)),
                None => {
                    let size = self.display.map(|(w, h)| (w as u32, h as u32));
                    [Info { size, ..Info::default() }, Info::default()]
                }
            }
        }

        fn read_screens(&mut self) {
            let [first, second] = self.infos();
            let wide = |(w, h): (u32, u32)| (w.into(), h.into());
            if let Some(size) = first.size {
                self.display = Some(wide(size));
            }
            self.second = second.size.map(wide);
            self.densities = [first, second].map(|info| display_viewport::density(info.size?, info.millimetres?));
        }

        /// The size of the canvas both screens show, and which part of it
        /// each one does.
        pub fn canvas(&self) -> (u32, u32) {
            self.desktop.size()
        }

        /// How a screen shows its part of the canvas, or the first's again.
        pub fn screen_view(&self, screen: usize) -> Option<ScreenView> {
            let size = self.sizes()[screen]?;
            let turn = self.setup.turns[screen];
            let (view, (left, top), inset) = match self.outputs.area(screen as u8) {
                Some(area) => (self.shown_as(screen, size, self.setup.scales[screen])?, (area.x, area.y), (0, 0)),
                None => {
                    let (width, height) = turn.facing(size);
                    let (view, inset) = Viewport::mirrored((width as u32, height as u32), self.canvas())?;
                    (view, (0, 0), inset)
                }
            };
            Some(ScreenView { view, left, top, turn, inset })
        }

        /// The same with what the magnifier makes of it.
        pub fn seen_view(&self, screen: usize) -> Option<ScreenView> {
            let plain = self.screen_view(screen)?;
            Some(match self.helper.lens[screen] {
                Some((left, top)) => ScreenView { view: plain.view.magnified(self.setup.ease.zoom), left, top, ..plain },
                None => plain,
            })
        }

        /// What of that the magnifier's glass covers, and what is in it.
        pub fn glass(&self, screen: usize) -> Option<Glass> {
            self.helper.glass[screen]
        }

        /// What is around the glass.
        pub fn rim_colour(&self) -> u32 {
            self.style().accent()
        }

        /// Whether the number pad moves the pointer.
        pub fn pointer_by_keys(&self) -> bool {
            self.setup.ease.keys
        }

        /// Where a picture of `what` gets its pixels: how a screen shows the
        /// canvas, and which part of that screen. Several screens together
        /// are shown at the scale of the finest.
        pub fn picture_of(&self, what: What) -> Result<(Map, PixelArea), &'static str> {
            let views = || (0..SCREENS).filter_map(|n| self.screen_view(n));
            let map = |on: ScreenView| Map::new(on.view, on.left, on.top);
            let whole = |on: ScreenView| (map(on), on.view.physical());
            let around = |(x, y): (i32, i32)| views().find(|&on| map(on).area(x, y, 1, 1).is_some());
            match what {
                What::Screen(Some(screen)) => self.screen_view(screen).map(whole).ok_or("no such screen"),
                What::Screen(None) => around(self.pointer_at()).map(whole).ok_or("no screen"),
                What::Window => {
                    let (x, y, width, height) = self.focused().and_then(|id| self.window(id)).ok_or("no window is in use")?;
                    // On the screen with the most of it.
                    let part = |on: ScreenView| map(on).area(x, y, width, height).map(|area| (map(on), area));
                    let seen = |(map, area): &(Map, PixelArea)| {
                        let units = |pixels: u32| u64::from(pixels) * 100 / u64::from(map.percent());
                        units(area.width) * units(area.height)
                    };
                    views().filter_map(part).max_by_key(seen).ok_or("the window is on no screen")
                }
                What::All => {
                    // The parts of the canvas; a mirror has none.
                    let mut parts = (0..SCREENS).filter(|&n| self.outputs.area(n as u8).is_some());
                    if let (Some(only), None) = (parts.next(), parts.next()) {
                        return self.screen_view(only).map(whole).ok_or("no screen");
                    }
                    let finest = views().map(|on| on.view.percent()).max().ok_or("no screen")?;
                    let view = Viewport::whole(self.canvas(), finest, png::MAX_SIDE).ok_or("the picture is too large")?;
                    Ok((Map::new(view, 0, 0), view.physical()))
                }
            }
        }

        fn sizes(&self) -> [Option<(u64, u64)>; SCREENS] {
            [self.display, self.second]
        }

        /// Set a screen's size now and lay the desktop out for it. False, with
        /// the desktop as it was, when the adapter refuses.
        fn set_screen(&mut self, screen: usize, size: Option<(u32, u32)>) -> Result<bool, DeskError> {
            let Some(screens) = self.screens.as_deref_mut() else { return Ok(false) };
            let took = screens.set(screen, size);
            // Whatever it shows now, taken or not, is what there is to fill.
            self.read_screens();
            self.lay_out()?;
            self.desktop.damage_all();
            Ok(took)
        }

        /// Try a size the user asked for: it goes back by itself unless it is
        /// confirmed. Switching the second screen off needs no trial.
        fn try_screen(&mut self, screen: usize, size: Option<(u32, u32)>) -> Result<(), DeskError> {
            let info = self.infos()[screen];
            if info.size == size || self.trying.is_some() || size.is_some_and(|size| !info.offers(size)) || (size.is_none() && screen == 0) {
                return Ok(());
            }
            let setup = self.setup;
            if !self.set_screen(screen, size)? {
                self.setup = setup;
                self.lay_out()?;
                self.notify(b"The screen did not take that size")?;
            } else if size.is_none() {
                self.chosen[screen] = Some(None);
                self.store_settings()?;
            } else {
                let trial = Trial::new(screen, info.size, self.now, self.enter);
                self.trying = Some(Trying { trial, setup, sized: true, left: 0 });
                self.show_status()?;
            }
            self.show_settings()
        }

        /// Have the screens stand as asked. What could leave the user with
        /// nothing to read goes back by itself unless it is confirmed; a
        /// scale the screen has room for could not.
        fn change_setup(&mut self, setup: Setup) -> Result<(), DeskError> {
            if self.trying.is_some() || setup == self.setup {
                return Ok(());
            }
            let before = core::mem::replace(&mut self.setup, setup);
            if (0..SCREENS).any(|n| self.sizes()[n].is_some_and(|size| self.shown_as(n, size, display_viewport::AUTO).is_none())) {
                self.setup = before;
                self.hint(b"A screen is too narrow to stand like that")?;
                return self.show_settings();
            }
            self.lay_out()?;
            if setup.habits.shade != before.habits.shade {
                let (_, _, width, height) = self.desktop.bounds(TERMINAL_ID)?;
                self.desktop.changed(TERMINAL_ID, Rect { x: 0, y: 0, width, height })?;
            }
            let safe = Setup { scales: before.scales, letters: before.letters, typed: before.typed, ease: before.ease, device: before.device, apart: before.apart, keep: before.keep, quiet: before.quiet, power: before.power, lid: before.lid, bright: before.bright, words: before.words, exposed: before.exposed, vault: before.vault, patient: before.patient, off_bar: before.off_bar, known: before.known, habits: before.habits, ..setup } == before;
            if safe {
                self.store_settings()?;
            } else {
                let trial = Trial::new(self.main.into(), None, self.now, self.enter);
                self.trying = Some(Trying { trial, setup: before, sized: false, left: 0 });
                self.show_status()?;
            }
            self.show_settings()
        }

        fn keep_screen(&mut self) -> Result<(), DeskError> {
            let Some(trying) = self.trying.take() else { return Ok(()) };
            let screen = trying.trial.screen;
            if trying.sized {
                self.chosen[screen] = Some(self.infos()[screen].size);
            }
            self.show_status()?;
            self.store_settings()
        }

        fn put_screen_back(&mut self) -> Result<(), DeskError> {
            let Some(trying) = self.trying.take() else { return Ok(()) };
            self.setup = trying.setup;
            if trying.sized {
                self.set_screen(trying.trial.screen, trying.trial.before)?;
                self.notify(b"The screen has its size from before again")?;
            } else {
                self.lay_out()?;
                self.notify(b"The screens stand as before again")?;
            }
            self.show_settings()
        }

        /// Something happened that the person did not just do: its first line
        /// is kept (ADR-0499), and shown for a few seconds unless they don't
        /// want to be disturbed.
        pub fn notify(&mut self, text: &[u8]) -> Result<(), DeskError> {
            let minute = self.this_minute();
            let mut line = Line::<256>::new();
            line.say(text.split(|&b| b == b'\r').next().unwrap_or(b""), self.setup.words);
            self.helper.notices.add(line.as_bytes(), minute);
            self.show_panel()?;
            if self.setup.quiet {
                return self.show_signs();
            }
            self.alert()?;
            self.hint(text)
        }

        /// Tell of a notice in the ways chosen (ADR-0500).
        #[inline(never)]
        fn alert(&mut self) -> Result<(), DeskError> {
            let mut speaker = self.speaker.borrow_mut();
            let (flash, sound) = self.setup.ease.alert.does(speaker.heard);
            if sound {
                speaker.chime();
            }
            drop(speaker);
            if flash && self.drag.is_none() {
                self.helper.flash = Some(self.now + FLASH_TICKS);
                self.outline(Some((self.main, Zone::Whole)))?;
            }
            Ok(())
        }

        /// The same for what must not be missed.
        pub fn warn(&mut self, text: &[u8]) -> Result<(), DeskError> {
            self.notify(text)?;
            if !self.setup.quiet {
                return Ok(());
            }
            self.alert()?;
            self.hint(text)
        }

        /// Show the first line of `text` in the status bar for a few seconds,
        /// as an answer to what was done.
        fn hint(&mut self, text: &[u8]) -> Result<(), DeskError> {
            let mut line = Line::new();
            line.say(text.split(|&b| b == b'\r').next().unwrap_or(b""), self.setup.words);
            self.hear(line.as_bytes());
            self.notice = Some((line, self.now + NOTICE_TICKS));
            self.show_status()
        }

        /// The kernel that runs on trial works: tell the disk it came from.
        pub fn confirm_start(&mut self) -> Result<bool, wolf_files::SystemError> {
            self.files.confirm_start()
        }

        /// It is clock tick `now`: a size tried from here on has its time
        /// counted from it, however long the desktop was busy with input.
        pub fn tell_ticks(&mut self, now: u64) {
            self.now = now;
        }

        /// The tick by which something is to go on though no key is pressed: a
        /// key held long enough, an outline on its way, a light to go out,
        /// a passphrase being tried.
        pub fn wakes(&self) -> Option<u64> {
            let held = self.helper.patience.until(self.setup.ease.slow).map(|at| at.div_ceil(TICK_MS));
            let moves = (self.helper.glide.is_some() || self.helper.sliding.is_some()).then_some(self.now + 1);
            let tries = self.to_try().map(|_| self.now + 1);
            let rests = self.helper.rests.map(|rests| rests.1).filter(|&at| at != 0);
            [held, moves, tries, rests, self.helper.flash].into_iter().flatten().min().map(|at| at.max(self.now + 1))
        }

        /// The size being tried, for the status bar.
        pub fn trying(&self) -> Option<(usize, (u32, u32))> {
            let screen = self.trying.as_ref()?.trial.screen;
            Some((screen, self.infos()[screen].size?))
        }

        /// `facts` with what only the desktop knows.
        fn complete(&self, facts: Facts) -> Facts {
            let (width, height) = self.display.unwrap_or((facts.width, facts.height));
            Facts { panel: self.facts.panel, width, height, sound: self.speaker.borrow().heard, setup: self.setup, zone: self.zone, screens: self.infos(), ..facts }
        }

        /// How the desktop is shown on that screen now.
        pub fn view(&self) -> Option<Viewport> {
            Some(self.screen_view(0)?.view)
        }

        /// How a screen of that size, turned as it is, shows the desktop at
        /// `scale`, if it can.
        fn shown_as(&self, screen: usize, size: (u64, u64), scale: u16) -> Option<Viewport> {
            let (width, height) = self.setup.turns[screen].facing(size);
            Viewport::chosen(width, height, scale, self.densities[screen])
        }

        /// The user's time zone, in minutes east of UTC.
        pub const fn zone(&self) -> i16 {
            self.zone
        }

        /// What the user chose about power and the lid.
        #[cfg(wolfos_desktop)]
        pub fn power(&self) -> (wolfos_model::power_policy::Profile, wolfos_model::power_policy::Lid) {
            (self.setup.power, self.setup.lid)
        }

        /// Why the memory may not be put on the disk, if nobody allowed that:
        /// whoever has the disk could read it (ADR-0513).
        #[cfg(protected_desktop)]
        pub fn guarded(&self) -> Option<&'static str> {
            if self.comes_back() {
                return Some("another_session_is_on_the_disk");
            }
            (self.setup.vault.is_none() && !self.setup.exposed).then_some(crate::desktop_shell::NOT_ALLOWED)
        }

        /// How bright the machine's own screen is to be, 0 as it was found.
        #[cfg(wolfos_desktop)]
        pub fn bright(&self) -> u8 {
            self.setup.bright
        }

        /// How bright that is, where it can be set (ADR-0510).
        pub fn tell_panel(&mut self, panel: Option<wolfos_model::panel_light::Now>) -> Result<(), DeskError> {
            if self.facts.panel == panel {
                return Ok(());
            }
            self.facts.panel = panel;
            self.show_settings()
        }

        /// Brighter (+1) or darker (-1), if there is such a screen.
        pub fn brighten(&mut self, step: i8) -> Result<(), DeskError> {
            let Some(now) = self.facts.panel else { return Ok(()) };
            self.change_setup(Setup { bright: now.stepped(step), ..self.setup })
        }

        /// It is `unix` now, if the machine knows: the status bar follows
        /// each minute.
        pub fn tell_time(&mut self, unix: Option<u64>) -> Result<(), DeskError> {
            self.facts.unix = unix;
            let charge = self.procs.as_deref_mut().and_then(|procs| procs.sensors().charge()).map(|charge| (charge.percent, charge.flow));
            let watching = self.procs.as_deref_mut().and_then(|procs| procs.watching());
            if self.minute != self.this_minute() || self.charge != charge || self.watching != watching {
                (self.charge, self.watching) = (charge, watching);
                self.show_status()?;
                self.show_signs()?;
                if self.helper.asking.is_some() {
                    self.desktop.damage_all();
                }
            }
            Ok(())
        }

        fn this_minute(&self) -> Option<u64> {
            self.facts.unix.map(|unix| local(unix, self.zone) / 60)
        }

        /// The interface scale in percent, or `AUTO`.
        pub const fn scale(&self) -> u16 {
            self.setup.scales[0]
        }

        /// Show the interface at `percent`; false, with nothing changed,
        /// when this screen has no room for it.
        fn set_scale(&mut self, percent: u16) -> Result<bool, DeskError> {
            if self.display.and_then(|size| self.shown_as(0, size, percent)).is_none() {
                return Ok(false);
            }
            self.setup.scales = [percent; SCREENS];
            self.lay_out()?;
            Ok(true)
        }

        /// Have each window that is open write the language chosen.
        #[inline(never)]
        fn speak(&mut self) -> Result<(), DeskError> {
            let words = self.setup.words;
            if core::mem::replace(&mut self.files.words, words) == words {
                return Ok(());
            }
            (self.editor.words, self.helper.menu.words) = (words, words);
            self.show_status()?;
            self.show_monitor()?;
            self.show_settings()?;
            self.show_files()?;
            self.show_editor()?;
            self.show_panel()
        }

        /// Lay the desktop out for the screens and the scale there are now:
        /// windows keep their size and place on their screen where they fit,
        /// maximised ones fill its new work area, and nothing is left where
        /// it can't be reached. A scale the first screen has no room for
        /// becomes automatic.
        fn lay_out(&mut self) -> Result<(), DeskError> {
            self.speak()?;
            self.files.habits = self.setup.habits;
            if self.display.is_none() {
                return Ok(());
            }
            let mut canvases = [None; SCREENS];
            for (n, size) in self.sizes().into_iter().enumerate() {
                let Some(size) = size else { continue };
                if self.shown_as(n, size, self.setup.scales[n]).is_none() {
                    self.setup.scales[n] = display_viewport::AUTO;
                }
                canvases[n] = Some(self.shown_as(n, size, self.setup.scales[n]).ok_or(DeskError::Screen)?.logical_size());
            }
            let old = self.outputs;
            let (main, outputs) = self.setup.arrange(canvases).ok_or(DeskError::Screen)?;
            let same = [0, 1].map(|n| outputs.area(n)) == [0, 1].map(|n| old.area(n));
            let board = self.helper.board.shown(self.setup.ease.board);
            // The first time the windows take the cells this canvas has room for.
            let first = !core::mem::replace(&mut self.dressed, true);
            if !first && same && self.laid.looks_as(self.setup) && self.helper.boarded == board {
                self.laid = self.setup;
                self.set_voice();
                return Ok(());
            }
            let bars = outputs.area(main).ok_or(DeskError::Screen)?;
            let (width, height) = (bars.w, bars.h);
            // Each window stays on its screen while that is there.
            let mut homes = [0u8; APPS.len()];
            for (home, app) in homes.iter_mut().zip(APPS) {
                *home = Some(self.home(app)?).filter(|&n| outputs.area(n).is_some()).unwrap_or(main);
            }
            let canvas = outputs.bounds().ok_or(DeskError::Screen)?;
            self.desktop.set_size(canvas.w, canvas.h)?;
            // A maximised window is told by the work area it was given.
            (self.outputs, self.main, self.laid) = (outputs, main, self.setup);
            if self.helper.boarded && !board {
                self.helper.board.put_away();
            }
            self.helper.boarded = board;
            (self.width, self.height) = (width, height);
            self.drag = None;
            self.close_view(true)?;
            self.desktop.resize_painted(TASKBAR_ID, width, taskbar::HEIGHT)?;
            // Its buttons are laid out in `taskbar`.
            self.shown = None;
            let bar = bars.y + (height - taskbar::HEIGHT) as i32;
            self.desktop.move_to(TASKBAR_ID, bars.x, bar)?;
            self.desktop.resize_painted(STATUS_ID, width, BELOW_STATUS)?;
            self.desktop.move_to(STATUS_ID, bars.x, bars.y)?;
            self.set_letters()?;
            self.fit_menu()?;
            let (_, _, panel_w, _) = self.desktop.bounds(PANEL_ID)?;
            self.desktop.move_to(PANEL_ID, bars.x + width as i32 - panel_w as i32, bars.y + BELOW_STATUS as i32)?;
            let (_, _, question_w, _) = self.desktop.bounds(QUESTION_ID)?;
            let middle = (width as i32 - question_w as i32).max(0) / 2;
            self.desktop.move_to(QUESTION_ID, bars.x + middle, bars.y + (BELOW_STATUS + MARGIN) as i32)?;
            let cols = ((width - 2 * INPUT_MARGIN as u32) / super::cell(CAPTION_ZOOM).0) as usize;
            self.helper.caption.resize(&mut self.desktop, cols.min(CAPTION_COLS), CAPTION_ROWS)?;
            self.desktop.resize_painted(CAPTION_ID, width, CAPTION_H)?;
            let keys = screen_keys::height(height);
            let above = bar - if board { keys as i32 } else { 0 };
            self.desktop.move_to(CAPTION_ID, bars.x, above - CAPTION_H as i32)?;
            self.desktop.set_hidden(CAPTION_ID, !self.setup.ease.reader)?;
            self.desktop.resize_painted(BOARD_ID, width, keys)?;
            self.desktop.move_to(BOARD_ID, bars.x, bar - keys as i32)?;
            self.desktop.set_hidden(BOARD_ID, !board)?;
            self.raise_bars()?;
            self.helper.narrator.restart();
            self.set_voice();
            for (app, on) in APPS.into_iter().zip(homes) {
                let (_, _, w0, h0) = self.work(on);
                let filled = if let Some(slot) = program(app) {
                    let filled = self.program_restore[slot].is_some();
                    if let Some((w, h)) = self.windows.size(slot) {
                        // `program_resize` keeps it within the work area.
                        let (w, h) = if filled { (w0, h0) } else { (w, h) };
                        self.program_resize(slot, on, w, h)?;
                    }
                    filled
                } else if resizable(app) {
                    let filled = self.restore[sized(app)].is_some();
                    let (cols, rows) = if filled {
                        self.fit(app, on)
                    } else {
                        self.grid_of(app)
                    };
                    self.resize_app(app, on, cols, rows)?;
                    filled
                } else {
                    false
                };
                let (x, y, w, h) = self.desktop.bounds(app + FRAME)?;
                let (left, top, _, _) = self.work(on);
                let gap = if first { MARGIN as i32 } else { 0 };
                let (right, bottom) = (left + w0 as i32 - w as i32 - gap, top + h0 as i32 - h as i32 - gap);
                // Its place on its screen, from under the bars if it had them.
                let area = self.outputs.area(on).ok_or(DeskError::Screen)?;
                let from = old.area(on).map_or((0, 0), |from| (from.x - area.x, from.y - area.y));
                let (x, y) = if filled {
                    (left, top)
                } else {
                    ((x - from.0).clamp(left, right.max(left)), (y - from.1).clamp(top, bottom.max(top)))
                };
                self.place(app, x, y)?;
            }
            // The pointer stays over the same part of its screen.
            let (x, y) = self.router.pointer();
            let (x, y) = old.locate(x, y)
                .and_then(|on| {
                    let (was, is) = (old.area(on.connector)?, self.outputs.area(on.connector)?);
                    Some((is.x + (on.x * is.w / was.w) as i32, is.y + (on.y * is.h / was.h) as i32))
                })
                .unwrap_or((bars.x + (width / 2) as i32, bars.y + (height / 2) as i32));
            self.router.handle(&mut self.desktop, Event::PointerTo { x, y })?;
            self.desktop.damage_all();
            Ok(())
        }

        /// The pointer speed WolfSettings chose.
        pub const fn speed(&self) -> u8 {
            self.speed
        }

        /// Where the pointer's tip is.
        pub fn pointer_at(&self) -> (i32, i32) {
            self.router.pointer()
        }

        /// A window's corner and size, if it is open.
        pub fn window(&self, id: u32) -> Option<(i32, i32, u32, u32)> {
            self.desktop.bounds(id).ok()
        }

        pub fn terminal(&self) -> &super::terminal::Terminal<MAX_COLS, MAX_ROWS> {
            self.term.terminal()
        }

        #[cfg(test)]
        pub fn status(&self) -> &super::terminal::Terminal<COLS, 2, FEW> {
            self.status.terminal()
        }

        #[cfg(test)]
        pub fn monitor(&self) -> &super::terminal::Terminal<MONITOR_COLS, MONITOR_ROWS, FEW> {
            self.monitor.terminal()
        }

        /// Window ids from bottom to top.
        #[cfg(test)]
        pub fn order(&self) -> impl Iterator<Item = u32> + '_ {
            self.desktop.order()
        }

        /// The window keys go to.
        pub fn focused(&self) -> Option<u32> {
            self.desktop.focused()
        }

        pub const fn layout(&self) -> KeyLayout {
            self.layout
        }

        /// Banner, prompt, status line, monitor, frames and taskbar,
        /// composed in full.
        pub fn start(&mut self, facts: Facts, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            self.lay_out()?;
            for app in [TERMINAL_ID, EDITOR_ID] {
                self.first_size(app)?;
            }
            if self.even {
                self.first_size(FILES_ID)?;
            }
            self.facts = self.complete(facts);
            let reply = self.shell.start();
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            self.show_status()?;
            self.show_monitor()?;
            self.show_settings()?;
            // Settings kept from before, if WolfFS holds them.
            self.apply_stored()?;
            if !self.comes_back() {
                self.put_windows()?;
            }
            self.frames()?;
            self.taskbar()?;
            let (left, top) = self.corner();
            let (x, y) = (left + (self.width / 2) as i32, top + (self.height / 2) as i32);
            self.router.handle(&mut self.desktop, Event::PointerTo { x, y })?;
            // Switching the machine off and on is no way around it.
            self.meet()?;
            self.desktop.damage_all();
            self.compose(screen)
        }

        /// Have what changed shown on `screen`, and say where it was.
        pub fn compose(&mut self, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            // The window may have another size or other letters by now.
            if let Some(other) = self.beside().and_then(|n| self.tabs[n].as_mut())
                && (other.term.whole(), other.term.pitch, other.term.zoom, other.term.inset) != (self.term.whole(), self.term.pitch, self.term.zoom, self.term.inset)
            {
                other.term.stand_for(self.term);
            }
            self.view_changes()?;
            if let Some((app, 0)) = self.helper.rests
                && (self.desktop.touched(app)? || self.desktop.touched(app + FRAME)?)
            {
                let (_, _, width, height) = self.desktop.bounds(PREVIEW_ID)?;
                self.desktop.changed(PREVIEW_ID, Rect { x: 0, y: 0, width, height })?;
            }
            let changes = self.desktop.take_changes();
            let bounds = changes.bounds(self.desktop.size());
            if core::mem::take(&mut self.helper.turned) || bounds.is_some() {
                screen.show(self, &changes);
            }
            Ok(bounds)
        }

        /// The pointer's size, in percent, and its colour; and what is done
        /// to every colour on the screens, and to letters' edges.
        pub fn looks(&self) -> ((u16, Ink), (Filter, Edges)) {
            let Ease { pointer, ink, filter, edges, .. } = self.setup.ease;
            ((pointer, ink), (filter, edges))
        }

        fn theme(&self) -> Theme {
            self.setup.ease.theme()
        }

        /// How everything is drawn.
        fn style(&self) -> Style {
            self.setup.ease.style()
        }

        /// How much of the painter's tile a window hides: not where its
        /// corners are round or the bars are seen through.
        fn hides(&self, id: u32, (x, y, w, h): (i32, i32, u32, u32), painter: &Painter<'_, '_>) -> Covers {
            if self.gone(id) {
                return Covers::Nothing;
            }
            match painter.covers_round(x, y, w, h, self.round(id)) {
                Covers::All if self.clear(id) => Covers::Some,
                covers => covers,
            }
        }

        /// Whether a window is not seen yet, or lets the ground show.
        fn gone(&self, id: u32) -> bool {
            app_of(id).is_some_and(|app| self.helper.veiled == Some(app) || self.aside(app) != 0)
                || SNAP_IDS.contains(&id) && self.helper.motion.carded()
        }

        /// Whether what is under a window shows through all of it.
        fn clear(&self, id: u32) -> bool {
            self.style().rich() && matches!(id, TASKBAR_ID | STATUS_ID | CAPTION_ID)
        }

        /// How round a window's corners are.
        fn round(&self, id: u32) -> u32 {
            if casts(id) { self.style().corner() } else { 0 }
        }

        /// Do `draw` with each part of (`x0`, `y0`, `x1`, `y1`) that no window
        /// from `below` the topmost on hides all of.
        fn open_parts(&self, below: usize, (x0, y0, x1, y1): (i32, i32, i32, i32), draw: &mut dyn FnMut((i32, i32, u32, u32))) {
            if x0 >= x1 || y0 >= y1 {
                return;
            }
            for (n, (id, x, y, width, height)) in self.desktop.shown().rev().enumerate().skip(below) {
                let round = self.round(id) as i32;
                // All of it but the rows of its corners.
                let (left, top, right, foot) = (x.max(x0), (y + round).max(y0), (x + width as i32).min(x1), (y + height as i32 - round).min(y1));
                if left < right && top < foot && !self.gone(id) && !self.clear(id) {
                    for part in [(x0, y0, x1, top), (x0, top, left, foot), (right, top, x1, foot), (x0, foot, x1, y1)] {
                        self.open_parts(n + 1, part, draw);
                    }
                    return;
                }
            }
            draw((x0, y0, (x1 - x0) as u32, (y1 - y0) as u32));
        }

        /// How far each window's shadow reaches.
        fn set_margins(&mut self) -> Result<(), DeskError> {
            let style = self.style();
            let margin = if style.rich() { SHADOW_REACH } else { u32::from(style.corner() != 0) };
            for id in APPS.map(|app| app + FRAME).into_iter().chain(SHEETS) {
                self.desktop.set_margin(id, margin)?;
            }
            Ok(())
        }

        /// Where a window's shadow may fall: on the screen the window is on, if
        /// it is on one alone, and not on the bar at its top.
        fn shadow_room(&self, (x, y, width, height): (i32, i32, u32, u32)) -> Option<(i32, i32, i32, i32)> {
            let (right, foot) = (x + width as i32, y + height as i32);
            let area = (0..SCREENS as u8).filter_map(|n| self.outputs.area(n)).find(|area| {
                x >= area.x && y >= area.y && right <= area.x + area.w as i32 && foot <= area.y + area.h as i32
            })?;
            let mut top = area.y;
            if let Ok((bar, over, _, high)) = self.desktop.bounds(STATUS_ID)
                && (bar, over) == (area.x, area.y)
                && y >= over + high as i32
            {
                top = over + high as i32;
            }
            Some((area.x, top, area.x + area.w as i32, area.y + area.h as i32))
        }

        /// What is behind all windows: a plain ground, or WolfOS's own land
        /// on every screen.
        #[inline(never)]
        fn paint_ground(&self, painter: &mut Painter<'_, '_>) {
            let style = self.style();
            painter.clear(if style.theme == Theme::Dark { self.desktop.background() } else { style.tokens().ground });
            let Some(land) = style.land() else { return };
            for area in (0..SCREENS as u8).filter_map(|n| self.outputs.area(n)) {
                if painter.covers(area.x, area.y, area.w, area.h) != Covers::Nothing {
                    self.open_parts(0, (area.x, area.y, area.x + area.w as i32, area.y + area.h as i32), &mut |(x, y, width, height)| {
                        if painter.covers(x, y, width, height) != Covers::Nothing {
                            painter.enter(area.x, area.y, area.w, area.h);
                            painter.only(x, y, width, height);
                            painter.scenery(area.w, area.h, land);
                        }
                    });
                }
            }
        }

        /// Draw what the painter's tile shows of the desktop.
        pub fn paint(&self, painter: &mut Painter<'_, '_>) {
            if let Some(asking) = &self.helper.asking {
                return self.paint_asking(asking, painter);
            }
            // Everything below the topmost window that fills the tile is
            // hidden.
            let covers = |&(id, x, y, w, h): &(u32, i32, i32, u32, u32)| self.hides(id, (x, y, w, h), painter);
            let hidden = self.desktop.shown().rev().position(|window| covers(&window) == Covers::All);
            let count = self.desktop.shown().count();
            let first = hidden.map_or(0, |from_top| count - 1 - from_top);
            if hidden.is_none() {
                self.paint_ground(painter);
            }
            let style = self.style();
            for window in self.desktop.shown().skip(first) {
                let (id, x, y, width, height) = window;
                let aside = match app_of(id) {
                    Some(app) if self.helper.veiled == Some(app) => continue,
                    Some(app) => self.aside(app),
                    None => 0,
                };
                let x = x + aside;
                if style.rich() && casts(id) {
                    let more = SHADOW_REACH as i32;
                    if painter.covers(x - more, y - more, width + 2 * more as u32, height + 2 * more as u32) != Covers::Nothing
                        && painter.covers_round(x, y, width, height, style.corner()) != Covers::All
                    {
                        window_frame::shadow(painter, (x, y, width, height), self.shadow_room((x, y, width, height)), style);
                    }
                }
                if painter.covers(x, y, width, height) != Covers::Nothing {
                    painter.enter(x, y, width, height);
                    self.paint_window(id, width, height, painter);
                    // Below 100% the content's first pixels may be those of
                    // the edge around it, which must not have gaps.
                    if let Some(app) = app_of(id)
                        && let Ok((left, top, wide, high)) = self.desktop.bounds(app + FRAME)
                    {
                        // Only there: twice elsewhere its corners were darker.
                        painter.enter(x, y, width, height);
                        painter.start_at(left + aside, top);
                        let (width, height) = (wide, high);
                        // What a program drew stays its own to the last pixel.
                        if program(app).is_none() || painter.percent() < 100 {
                            window_frame::edge(painter, width, height, (self.active == Some(app), style));
                        }
                    }
                }
            }
        }

        /// Draw the ground of a window of rows that is in no frame, and be
        /// where its rows are.
        fn on_sheet(&self, id: u32, (width, height): (u32, u32), painter: &mut Painter<'_, '_>) -> bool {
            window_frame::sheet(painter, width, height, self.style());
            let Ok((x, y, ..)) = self.desktop.bounds(id) else { return false };
            painter.enter(x + INPUT_MARGIN, y + INPUT_MARGIN, width - 2 * INPUT_MARGIN as u32, height - 2 * INPUT_MARGIN as u32);
            true
        }

        fn paint_window(&self, id: u32, width: u32, height: u32, painter: &mut Painter<'_, '_>) {
            let (theme, style) = (self.theme(), self.style());
            match id {
                STATUS_ID => self.paint_status(width, height, painter),
                PANEL_ID => {
                    if self.on_sheet(id, (width, height), painter) {
                        let clear = PANEL_FIRST - 2;
                        let plan = Plan { columns: &[SETTINGS_VALUES], ends: usize::MAX, sign: 1, card: (1, clear), ..Plan::default() };
                        let first = self.helper.notices.first(PANEL_NOTICES);
                        let count = self.helper.notices.list().len();
                        let row = |n: usize| match n {
                            _ if (1..clear).contains(&n) => self.settings.shown(wolf_settings::QUICK[n - 1], self.audio, self.setup),
                            _ if n >= PANEL_FIRST && n - PANEL_FIRST < PANEL_NOTICES && n - PANEL_FIRST + first < count => {
                                Row { sign: Some(Icon::Bell), ..Row::default() }
                            }
                            _ => Row::default(),
                        };
                        self.helper.panel.paint_sheet(style, plan, &row, painter);
                    }
                }
                QUESTION_ID => {
                    if self.on_sheet(id, (width, height), painter) {
                        self.helper.question.paint_sheet(style, Plan { ends: usize::MAX, ..Plan::default() }, &|_| Row::default(), painter);
                    }
                }
                VIEW_ID => self.paint_view(width, painter),
                PREVIEW_ID => self.paint_preview((width, height), painter),
                LAUNCHER_ID => {
                    if self.on_sheet(id, (width, height), painter) {
                        let menu = &self.helper.menu;
                        let plan = Plan { ends: usize::MAX, sign: 2, rule: launcher::rule(menu), ..Plan::default() };
                        self.helper.launcher_window.paint_sheet(style, plan, &|n| launcher::sign(menu, n), painter);
                    }
                }
                CAPTION_ID => {
                    painter.round(0, 0, width, height, 0, style.glass());
                    painter.fill(0, 0, width, 1, taskbar::ground(style).1);
                    if let Ok((x, y, ..)) = self.desktop.bounds(id) {
                        painter.enter(x + INPUT_MARGIN, y + INPUT_MARGIN, width - 2 * INPUT_MARGIN as u32, height - 2 * INPUT_MARGIN as u32);
                        self.helper.caption.paint(theme, painter);
                    }
                }
                BOARD_ID => {
                    if let Ok((x, y, ..)) = self.desktop.bounds(id) {
                        self.paint_board((x, y), (width, height), painter);
                    }
                }
                _ if SNAP_IDS.contains(&id) => match self.helper.motion.card {
                    Some(app) => window_frame::card(painter, width, height, icon(app), style),
                    None => window_frame::strip(painter, width, height, style),
                },
                INPUT_ID => {
                    // The words offered are told apart by their strokes: they
                    // stay in their cells.
                    if self.on_sheet(id, (width, height), painter) {
                        self.input.window.paint_on((style.tokens().surface, theme, super::terminal_render::palette(theme)), painter);
                    }
                }
                TASKBAR_ID => {
                    let (states, open, chosen) = self.shown.unwrap_or(([State::Closed; APPS.len()], false, None));
                    let (apps, count) = self.bar_apps();
                    let buttons: [taskbar::Button<'_>; APPS.len()] =
                        core::array::from_fn(|i| (label(self.windows, apps[i]), states[slot(apps[i])], icon(apps[i])));
                    let lit = matches!(self.helper.lit, (TASKBAR_ID, _)).then_some(self.helper.lit.1);
                    // `bar_apps` gives as many as fit.
                    let _ = taskbar::paint(painter, width, &buttons[..count], taskbar::Look { open, style, chosen, lit });
                }
                _ if APPS.contains(&id) => self.paint_content(id, width, height, painter),
                _ => {
                    if let Some(app) = app_of(id) {
                        // No window is smaller than its frame's buttons.
                        let lit = BUTTONS.into_iter().enumerate().find(|&(n, _)| self.helper.lit == (id, n)).map(|(_, part)| part);
                        let whole = resizable(app) && self.is_maximized(app);
                        let dress = window_frame::Dress { icon: Some(icon(app)), lit, whole };
                        // Its tabs stand where its name would.
                        let name = if app == TERMINAL_ID && self.tab_count > 1 { b"" } else { label(self.windows, app) };
                        let _ = window_frame::paint(
                            painter, width, height, name, (self.active == Some(app), style), (resizable(app), dress),
                        );
                        if app == TERMINAL_ID {
                            self.paint_tabs(width, self.active == Some(app), painter);
                        }
                    }
                }
            }
        }

        /// Draw the status bar: whose it is, what there is to say, and at its
        /// right end what is held down, who sees through the camera, the
        /// layout, the time and the signs. Its text says the same, and more,
        /// to the screen reader.
        #[inline(never)]
        fn paint_status(&self, width: u32, height: u32, painter: &mut Painter<'_, '_>) {
            let style = self.style();
            taskbar::paint_status(painter, width, height, style);
            let signs = self.helper.signs;
            let (ink, soft) = (style.tokens().ink, style.tokens().soft);
            let high = height - 1;
            taskbar::paint_signs(painter, (width as i32 - taskbar::SIGNS_END, ((high - taskbar::SIGN) / 2) as i32), signs, style);
            Icon::Wolf.draw(painter, (10, (high as i32 - 16) / 2), 16, (if style.strong() { ink } else { style.accent() }, ink));
            let name = Letters { em: STATUS_EM, colour: ink, bold: true };
            let mut left = 32 + window_frame::words(painter, (32, 0), high, 80, b"WolfOS", name) as i32 + 14;
            let mut right = width as i32 - taskbar::signs_width(signs) - 4;
            let mut put = |text: &[u8], (ground, colour): (Option<u32>, u32), painter: &mut Painter<'_, '_>| {
                let wide = window_frame::words_width(painter, text, STATUS_EM) as i32;
                let around = if ground.is_some() { 7 } else { 0 };
                right -= wide + 2 * around;
                if let Some(ground) = ground {
                    painter.round(right, 6, (wide + 2 * around) as u32, high - 11, style.inner(), ground);
                }
                window_frame::words(painter, (right + around, 0), high, wide as u32 + 2, text, Letters { em: STATUS_EM, colour, bold: false });
                right -= 10;
            };
            if let Some(now) = self.minute.and_then(|minute| Civil::at(minute * 60)) {
                let (text, len) = now.clock(self.setup.habits.half);
                put(&text[..len], (None, ink), painter);
            }
            put(self.layout.code().as_bytes(), (None, soft), painter);
            let space = self.space_now();
            if space > 0 || APPS.into_iter().any(|app| self.state(app) == State::Away) {
                let mut line = Line::<24>::new();
                line.say(b"Desktop ", self.setup.words);
                line.number(u64::from(space) + 1);
                put(line.as_bytes(), (None, soft), painter);
            }
            let (waiting, locked) = self.sticky.held();
            for (bit, name) in [&b"Ctrl"[..], b"Shift", b"Alt", b"", b"Ctrl", b"Shift", b"AltGr"].into_iter().enumerate() {
                if (waiting | locked) & 1 << bit != 0 {
                    // One that stays down is whole.
                    let stays = locked & 1 << bit != 0;
                    put(name, if stays { (Some(style.accent()), style.on_accent()) } else { (Some(style.tokens().raised), ink) }, painter);
                }
            }
            if let Some(pid) = self.watching {
                let mut line = Line::<40>::new();
                line.say(b"camera: PID ", self.setup.words);
                line.number(pid);
                put(line.as_bytes(), (Some(style.tokens().danger.0), style.tokens().danger.1), painter);
            }
            // What there is to say is the text's second row.
            let plain = self.notice.is_none() && self.trying.is_none();
            sheet::line(self.status.terminal(), 1, (&mut left, right), high, (style, if plain { soft } else { ink }), STATUS_EM, painter);
        }

        /// The colours of WolfTerminal.
        fn shades(&self) -> &'static [u32; 16] {
            super::terminal_render::shades(self.theme(), self.setup.habits.shade)
        }

        /// Where in all its lines WolfTerminal is, at its right edge, while
        /// that is not the end.
        fn paint_place(&self, width: u32, height: u32, painter: &mut Painter<'_, '_>) {
            let ((back, all), (_, rows)) = (self.term.term.back(), self.term.grid());
            if back == 0 {
                return;
            }
            let whole = (all + rows) as u32;
            let long = (height * rows as u32 / whole).clamp(PLACE_LEAST, height);
            let top = (height - long) * (all - back) as u32 / all as u32;
            let colours = self.shades();
            painter.zoom(100);
            painter.fill((width - PLACE_WIDTH) as i32, 0, PLACE_WIDTH, height, colours[8]);
            painter.fill((width - PLACE_WIDTH) as i32, top as i32, PLACE_WIDTH, long, colours[15]);
        }

        /// What is looked for in WolfTerminal, over its last line; over its
        /// first where the word is in the last.
        fn paint_finding(&self, width: u32, painter: &mut Painter<'_, '_>) {
            let Some(finding) = &self.finding else { return };
            let (term, (_, line), inset) = (&self.term.term, self.term.cell(), self.term.inset.1);
            let (cols, rows) = term.size();
            let covered = (0..cols).any(|col| term.is_chosen(rows - 1, col));
            let mut bar = super::Terminal::<FINDING_COLS, 2, { FINDING / 2 }>::new();
            let language = self.setup.ease.language;
            let mut put = |part: &[u8]| bar.feed(part);
            put(b"\x1b[7m ");
            words::say(b"Find:", language, &mut put);
            put(b" ");
            // A long one from its end, where it is written on.
            for ch in &finding.word[finding.len.saturating_sub(30)..finding.len] {
                put(ch.encode_utf8(&mut [0; 4]).as_bytes());
            }
            put(b"\x1b[4m \x1b[24m  ");
            let mut said = Line::<40>::new();
            if finding.of.1 != 0 {
                let _ = core::fmt::Write::write_fmt(&mut said, format_args!("{} / {}", finding.of.0, finding.of.1));
            } else if finding.len != 0 {
                said.say(b"not there", language);
            }
            put(said.as_bytes());
            // To its end, where the last one stays in its place.
            while !bar.wraps_next() {
                bar.feed(b" ");
            }
            let colours = self.shades();
            let ground = colours[usize::from(super::terminal::DEFAULT_FG)];
            let top = if covered { 0 } else { ((rows - 1) as u32 * line + 2 * inset) as i32 };
            painter.zoom(100);
            painter.fill(0, top, width, line, ground);
            painter.enter_part(0, top, width, line);
            painter.zoom(self.term.zoom);
            super::terminal_render::paint(&bar, None, (colours[0], self.theme(), colours), super::TIGHT, painter);
        }

        /// Look for a word in WolfTerminal from now on, or for the next one.
        fn find_in_terminal(&mut self, look: Seek) -> Result<(), DeskError> {
            let finding = self.finding.get_or_insert_default();
            finding.of = self.term.find(&mut self.desktop, &finding.word[..finding.len], look)?;
            let (_, _, width, height) = self.desktop.bounds(TERMINAL_ID)?;
            self.desktop.changed(TERMINAL_ID, Rect { x: 0, y: 0, width, height })?;
            Ok(())
        }

        /// What is typed while a word is looked for: letters of it, Enter and
        /// the arrows for another place, Ctrl+C to copy it and Escape to end.
        #[inline(never)]
        fn find_typed(&mut self, typed: &[u8]) -> Result<(), DeskError> {
            let Some(finding) = &mut self.finding else { return Ok(()) };
            let look = match typed {
                b"\r" if self.shift => Seek::Newer,
                b"\x1b[B" | b"\x1bOB" => Seek::Newer,
                b"\r" | b"\x1b[A" | b"\x1bOA" | b"\x06" => Seek::Older,
                b"\x08" | b"\x7f" => {
                    finding.len = finding.len.saturating_sub(1);
                    Seek::Here
                }
                // The word stays chosen, to be copied.
                b"\x1b" => {
                    self.finding = None;
                    let (_, _, width, height) = self.desktop.bounds(TERMINAL_ID)?;
                    return Ok(self.desktop.changed(TERMINAL_ID, Rect { x: 0, y: 0, width, height })?);
                }
                b"\x03" => return self.copy_chosen(),
                _ => {
                    let letters = core::str::from_utf8(typed).unwrap_or("").chars();
                    let mut new = false;
                    for (room, ch) in finding.word[finding.len..].iter_mut().zip(letters.take_while(|ch| !ch.is_control())) {
                        *room = ch;
                        finding.len += 1;
                        new = true;
                    }
                    if !new {
                        return Ok(());
                    }
                    Seek::Here
                }
            };
            self.find_in_terminal(look)
        }

        fn copy_chosen(&mut self) -> Result<(), DeskError> {
            let term = self.term.terminal();
            if !self.editor.clip().set_from(&|put| { term.chosen_text(put); }) {
                self.notify(b"Not copied: it is longer than the clipboard.")?;
            }
            Ok(())
        }

        /// Shift with a key that goes through WolfTerminal's older lines, a
        /// screen less a line at a time or to either end. Whether it was one.
        fn look_back(&mut self, usage: u16) -> Result<bool, DeskError> {
            let page = self.term.grid().1 as isize - 1;
            let lines = match usage {
                PAGE_UP => page,
                PAGE_DOWN => -page,
                HOME => isize::MAX,
                END => isize::MIN,
                _ => return Ok(false),
            };
            self.term.look_back(&mut self.desktop, lines)?;
            Ok(true)
        }

        /// Draw WolfMonitor: beside what is used of the machine how much of
        /// all there is that is, and which page it shows.
        #[inline(never)]
        fn paint_monitor(&self, painter: &mut Painter<'_, '_>) {
            let page = self.monitor_page;
            let pages = |n: usize| if n == 0 { Row { mark: Mark::Pages(page, MONITOR_PAGES), ..Row::default() } } else { Row::default() };
            if page != 0 {
                let card = if page == USAGE_PAGE { (0, 0) } else { (1, MONITOR_ROWS) };
                let plan = Plan { ends: usize::MAX, card, values: true, ..Plan::default() };
                self.monitor.paint_sheet(self.style(), plan, &pages, painter);
                if page == USAGE_PAGE {
                    self.paint_usage(painter);
                }
                return;
            }
            let share = |part: u64, all: u64| (part * 100).checked_div(all).unwrap_or(0).min(100) as u8;
            let row = |n: usize| match n {
                MEMORY_ROW => {
                    let all = self.facts.total_frames as u64 / 256;
                    Row { mark: Mark::Meter(share(all.saturating_sub(free_mib(&self.facts)), all)), ..Row::default() }
                }
                VOLUME_ROW => self.files.summary().map_or(Row::default(), |(_, _, free)| {
                    let all = self.files.capacity_kib();
                    let used = all.saturating_sub(free * wolf_files::BLOCK as u64 / 1024);
                    Row { mark: Mark::Meter(share(used, all)), ..Row::default() }
                }),
                n => pages(n),
            };
            let live = (PROCESS_ROW..MONITOR_ROWS).filter(|&row| self.monitor.term.cell(row, 2).ch().is_ascii_digit()).count();
            let plan = Plan { columns: &[MONITOR_VALUES], ends: usize::MAX, card: (PROCESS_ROW, PROCESS_ROW + live), values: true, ..Plan::default() };
            self.monitor.paint_sheet(self.style(), plan, &row, painter);
        }

        /// Draw what is in an application's window, in the window the painter
        /// is at.
        fn paint_content(&self, app: u32, width: u32, height: u32, painter: &mut Painter<'_, '_>) {
            let (theme, style) = (self.theme(), self.style());
            // What is written in stands a little deeper than what is around.
            let ground = style.tokens().sunk;
            let look = (ground, theme, super::terminal_render::palette(theme));
            match app {
                TERMINAL_ID => {
                    let colours = self.shades();
                    let ground = if self.setup.habits.shade == Shade::Own { ground } else { colours[0] };
                    let look = (ground, theme, colours);
                    if let Some(other) = self.beside().and_then(|n| self.tabs[n].as_ref()) {
                        let place = painter.place();
                        // The bigger part first: what is between them too.
                        let ((x, y), (w, _)) = (self.term.inset, self.term.cell());
                        painter.fill(x as i32, y as i32, width - 2 * x, height - 2 * y, ground);
                        let at = (x + other.term.grid().0.min(self.term.grid().0) as u32 * w + w / 2) as i32;
                        painter.fill(at, 0, 1, height, style.tokens().line);
                        other.term.paint_on(look, painter);
                        painter.back_to(place);
                        self.term.paint_on(look, painter);
                        painter.back_to(place);
                        // Which of them has the keyboard.
                        let (from, to) = if self.side(self.tab) == Side::Left { (0, at) } else { (at, width as i32) };
                        painter.fill(from, 0, (to - from) as u32, 2, style.accent());
                    } else {
                        self.term.paint_on(look, painter);
                    }
                    self.paint_place(width, height, painter);
                    self.paint_finding(width, painter);
                }
                MONITOR_ID => self.paint_monitor(painter),
                SETTINGS_ID => {
                    use wolf_settings::{FIRST, KINDS, SIDE};
                    let (count, on) = self.settings.shows();
                    let signs = KINDS.map(|kind| kind.1);
                    let pane = sheet::Pane { cols: SIDE, first: FIRST, signs: &signs, on };
                    let plan = Plan { columns: &[SIDE + SETTINGS_VALUES], ends: usize::MAX, sign: SIDE + 1, card: (FIRST, FIRST + count), pane: Some(pane), field: Some((0, SIDE, wolf_settings::COLS - SIDE)), soft: wolf_settings::HELP, ..Plan::default() };
                    let row = |n: usize| match n {
                        0 => Row { sign: Some(Icon::Search), ..Row::default() },
                        _ => self.settings.seen(n).map_or(Row::default(), |row| self.settings.shown(row, self.audio, self.setup)),
                    };
                    self.settings_window.paint_sheet(style, plan, &row, painter);
                }
                FILES_ID if self.files.viewed().is_some() => self.files_window.paint_on(look, painter),
                FILES_ID => {
                    self.paint_files(style, painter);
                }
                EDITOR_ID => self.editor_window.paint_on(look, painter),
                _ => {
                    if let (Ok(pixels), Ok(detail)) = (self.desktop.pixels(app), self.desktop.detail(app)) {
                        painter.image(width, height, detail, pixels);
                    }
                }
            }
        }

        /// Draw WolfFiles' list, or its large signs, between the places and
        /// what the chosen entry is like (ADR-0623).
        #[inline(never)]
        fn paint_files(&self, style: Style, painter: &mut Painter<'_, '_>) {
            let (side, split) = (self.files.side(), self.files.split());
            let (cols, _) = self.files_window.grid();
            let listed = self.files.listed();
            let (signs, count, on) = self.files.place_signs();
            let end = if split == 0 { cols } else { split };
            let plan = Plan {
                ends: end - wolf_files::SIZE,
                sign: side + 1,
                card: if split == 0 { (0, 0) } else { listed },
                pane: (side != 0).then_some(sheet::Pane { cols: side, first: 1, signs: &signs[..count], on }),
                field: (side != 0).then(|| (listed.0 - 2, side + wolf_files::PATH_FROM - 1, cols - side - wolf_files::PATH_FROM - wolf_files::LOOKS)),
                split,
                bare: if self.files.tiled() { listed } else { (0, 0) },
                ..Plan::default()
            };
            self.files_window.paint_sheet(style, plan, &|n| self.files.sign(n), painter);
            let (cw, ch) = self.files_window.pitch;
            let t = style.tokens();
            let (_, seen) = painter.cells((cw, ch));
            for tile in (0..).map_while(|n| self.files.tile(n)) {
                let (x, y) = ((tile.at.1 as u32 * cw) as i32 + 4, (tile.at.0 as u32 * ch) as i32 + 3);
                let (w, h) = (wolf_files::TILE.0 as u32 * cw - 8, wolf_files::TILE.1 as u32 * ch - 6);
                if tile.at.0 >= seen.end + 1 || tile.at.0 + wolf_files::TILE.1 < seen.start {
                    continue;
                }
                if tile.chosen || tile.marked {
                    painter.round(x, y, w, h, style.corner(), style.tinted(t.surface, if tile.chosen { 70 } else { 40 }));
                }
                if tile.chosen {
                    painter.ring(x, y, w, h, style.corner(), (if style.strong() { 2 } else { 1 }, style.accent()));
                }
                let sign = (h - ch - 10).min(64);
                let ink = if tile.folder { style.accent() } else { t.soft };
                tile.sign.draw(painter, (x + ((w - sign) / 2) as i32, y + 5), sign, (ink, style.accent()));
                if tile.marked {
                    painter.round(x + 6, y + 6, 10, 10, 5, style.accent());
                }
                let em = sheet::em(ch);
                let name = tile.name().as_bytes();
                let room = w - 8;
                let wide = window_frame::words_width(painter, name, em).min(room);
                let _ = window_frame::words(painter, (x + ((w - wide) / 2) as i32, y + (h - ch) as i32 - 2), ch, room, name, Letters { em, colour: t.ink, bold: false });
            }
        }

        /// The windows open on the desktop shown, minimised ones too, and
        /// their places in the task view.
        fn view_grid(&self) -> (Grid, [u32; APPS.len()], usize) {
            let (mut apps, mut sizes, mut count) = ([0; APPS.len()], [(0, 0); APPS.len()], 0);
            for app in APPS {
                if self.running[slot(app)] && !self.helper.spaces.away(slot(app)) && self.in_view(app)
                    && let Ok((_, _, w, h)) = self.desktop.bounds(app)
                {
                    (apps[count], sizes[count]) = (app, (w, h));
                    count += 1;
                }
            }
            let (_, _, width, height) = self.desktop.bounds(VIEW_ID).unwrap_or_default();
            (Grid::new((width, height), &sizes[..count]), apps, count)
        }

        /// Whether the task view is of the screen `app` is on: with desktops
        /// of their own each screen has its own view.
        fn in_view(&self, app: u32) -> bool {
            !self.setup.apart || self.helper.view.is_none_or(|view| self.home(app).is_ok_and(|on| on == view.on))
        }

        /// The screen the person is at: that of the window that has the
        /// keyboard, else where a desktop was changed last, else the
        /// pointer's.
        fn in_use(&self) -> u8 {
            let there = |on: &u8| self.outputs.area(*on).is_some();
            let (px, py) = self.router.pointer();
            self.helper.view.map(|view| view.on)
                .or_else(|| self.home(self.focused().and_then(app_of)?).ok())
                .or(self.helper.screen)
                .filter(there)
                .or_else(|| self.outputs.locate(px, py).map(|on| on.connector))
                .unwrap_or(self.main)
        }

        /// What desktop `n` is called.
        fn space_name<const L: usize>(&self, n: u8, line: &mut Line<L>) {
            match self.helper.spaces.name(n) {
                "" => {
                    line.say(b"Desktop ", self.setup.words);
                    line.number(u64::from(n) + 1);
                }
                name => line.put(name.as_bytes()),
            }
        }

        /// The boxes in the task view's strip: one for each desktop, and one
        /// that adds another while there can be more.
        fn boxes(&self) -> u8 {
            (self.helper.spaces.count() + 1).min(MOST)
        }

        /// The place in the task view of the window chosen there.
        fn view_chosen(&self, apps: &[u32]) -> Option<usize> {
            let chosen = self.helper.view?.chosen;
            apps.iter().position(|&app| Some(app) == chosen)
        }

        /// How many windows are open on each desktop.
        fn space_counts(&self) -> [u8; MOST as usize] {
            let mut counts = [0; MOST as usize];
            for app in APPS.into_iter().filter(|&app| self.running[slot(app)]) {
                counts[usize::from(self.helper.spaces.of(slot(app)))] += 1;
            }
            counts
        }

        /// Draw the task view: the desktops, and each window as it is now,
        /// but small.
        #[inline(never)]
        fn paint_view(&self, width: u32, painter: &mut Painter<'_, '_>) {
            let style = self.style();
            let Ok((left, top, _, height)) = self.desktop.bounds(VIEW_ID) else { return };
            let t = style.tokens();
            let on = self.helper.view.and_then(|view| self.outputs.area(view.on));
            if let (Some(area), Some(land)) = (on, style.land()) {
                // The land goes on behind it, further away.
                painter.start_at(area.x, area.y);
                painter.scenery(area.w, area.h, land);
                painter.enter(left, top, width, height);
                painter.round(0, 0, width, height, 0, clear(t.bar, 0xa8));
            } else {
                painter.fill(0, 0, width, height, t.bar);
            }
            self.paint_spaces(width, painter);
            let (grid, apps, count) = self.view_grid();
            let chosen = self.view_chosen(&apps[..count]);
            for (n, &app) in apps[..count].iter().enumerate() {
                let (x, y, w, h) = grid.cell(n);
                if painter.covers(left + x, top + y, w, h) == Covers::Nothing {
                    continue;
                }
                let Ok((_, _, wide, high)) = self.desktop.bounds(app) else { continue };
                let (px, py, pw, ph) = grid.picture(n, (wide, high));
                let marked = chosen == Some(n);
                let (x, y, w, h) = grid.card(n);
                painter.round(x, y, w, h, style.corner(), if marked { style.tinted(t.raised, 60) } else { t.surface });
                painter.ring(x, y, w, h, style.corner(), if marked { (2, style.accent()) } else { (1, t.line) });
                painter.enter(left + px, top + py, pw, ph);
                painter.shrink(grid.percent(n));
                painter.fill(0, 0, wide, high, t.surface);
                self.paint_content(app, wide, high, painter);
                painter.enter(left, top, width, height);
                // Around the picture, not over its first letters.
                painter.outline(px - 1, py - 1, pw + 2, ph + 2, t.line);
                let (nx, ny, nw, nh) = grid.name(n);
                let letters = Letters { em: STATUS_EM, colour: if marked { t.ink } else { t.soft }, bold: marked };
                icon(app).draw(painter, (nx, ny + (nh as i32 - 14) / 2), 14, (letters.colour, style.accent()));
                let room = nw.saturating_sub(nh + 20);
                let used = window_frame::words(painter, (nx + 20, ny), nh, room, label(self.windows, app), letters);
                if self.desktop.hidden(app) == Ok(true) {
                    let mut line = Line::<40>::new();
                    line.say(b"(minimised)", self.setup.words);
                    let letters = Letters { colour: t.soft, bold: false, ..letters };
                    window_frame::words(painter, (nx + 24 + used as i32, ny), nh, room.saturating_sub(used + 4), line.as_bytes(), letters);
                }
                let (cx, cy, cw, ch) = grid.close(n);
                cross(painter, (cx, cy, cw, ch), t.soft);
            }
        }

        /// The strip with the desktops: the one shown is framed in the accent,
        /// and so is the one that something is carried to.
        #[inline(never)]
        fn paint_spaces(&self, width: u32, painter: &mut Painter<'_, '_>) {
            let Some(view) = self.helper.view else { return };
            let (style, spaces) = (self.style(), &self.helper.spaces);
            let t = style.tokens();
            for (n, count) in (0..self.boxes()).zip(self.space_counts()) {
                let (x, y, w, h) = overview::space(n, self.boxes(), width);
                let now = n == spaces.now(view.on);
                painter.round(x, y, w, h, style.inner(), if now { style.tinted(t.raised, 60) } else { t.surface });
                painter.round_edge(x, y, w, h, style.inner(), if now { style.accent() } else { t.line });
                if view.over == Some(n) {
                    painter.ring(x - 2, y - 2, w + 4, h + 4, style.corner(), (2, style.accent()));
                }
                let letters = Letters { em: STATUS_EM, colour: if now { t.ink } else { t.soft }, bold: now };
                if n >= spaces.count() {
                    let wide = window_frame::words_width(painter, b"+", STATUS_EM);
                    window_frame::words(painter, (x + (w - wide) as i32 / 2, y), h, w, b"+", letters);
                    continue;
                }
                let (left, room) = (x + 8, w.saturating_sub(14));
                if let Some(name) = view.naming.filter(|_| now) {
                    let name = name.as_str();
                    let before = &name[..view.naming.map_or(0, |name| name.cursor())];
                    let at = window_frame::words_width(painter, before.as_bytes(), STATUS_EM).min(room);
                    window_frame::words(painter, (left, y), h, room, name.as_bytes(), Letters { bold: false, ..letters });
                    painter.fill(left + at as i32, y + 5, 1, h.saturating_sub(10), style.accent());
                    continue;
                }
                let room = if let Some(close) = overview::closes_space(n, self.boxes(), width).filter(|_| spaces.count() > 1) {
                    cross(painter, close, t.soft);
                    room.saturating_sub(close.2)
                } else {
                    room
                };
                let mut line = Line::<40>::new();
                self.space_name(n, &mut line);
                // How many windows it has stands behind a name cut short.
                let used = window_frame::words(painter, (left, y), h, if count == 0 { room } else { room.saturating_sub(18) }, line.as_bytes(), letters);
                if count != 0 {
                    let mut line = Line::<8>::new();
                    line.number(count.into());
                    window_frame::words(painter, (left + used as i32 + 6, y), h, 16, line.as_bytes(), Letters { colour: style.accent(), ..letters });
                }
            }
        }

        /// Have the task view show what is new before all of it is drawn.
        #[inline(never)]
        fn view_changes(&mut self) -> Result<(), DeskError> {
            let Some(view) = self.helper.view else { return Ok(()) };
            let (grid, apps, count) = self.view_grid();
            let now = (apps, count, view.chosen, self.space_counts(), self.helper.spaces.changes(), view.over);
            let whole = view.shown.is_none_or(|was| (was.0, was.1, was.3, was.4, was.5) != (now.0, now.1, now.3, now.4, now.5));
            // Asked of all before the view adds what it changes itself.
            let mut again = [false; APPS.len()];
            for (again, &app) in again.iter_mut().zip(&apps[..count]) {
                let turned = view.shown.is_some_and(|was| was.2 != view.chosen && [was.2, view.chosen].contains(&Some(app)));
                *again = whole || turned || self.desktop.touched(app)? || self.desktop.touched(app + FRAME)?;
            }
            for n in (0..count).filter(|&n| again[n] && !whole) {
                let (x, y, width, height) = grid.cell(n);
                self.desktop.changed(VIEW_ID, Rect { x: x as u32, y: y as u32, width, height })?;
            }
            if whole {
                let (_, _, width, height) = self.desktop.bounds(VIEW_ID)?;
                self.desktop.changed(VIEW_ID, Rect { x: 0, y: 0, width, height })?;
            }
            self.helper.view = Some(View { shown: Some(now), ..view });
            Ok(())
        }

        #[inline(never)]
        fn open_view(&mut self) -> Result<(), DeskError> {
            self.close_launcher(true)?;
            self.drag = None;
            self.helper.bar = None;
            let on = if self.setup.apart { self.in_use() } else { self.main };
            let from = self.focused().and_then(|id| APPS.contains(&id).then_some(id)).or_else(|| self.topmost_on(on));
            let (x, top, width, height) = self.work(on);
            self.desktop.resize_painted(VIEW_ID, width, height)?;
            self.desktop.move_to(VIEW_ID, x, top)?;
            self.desktop.set_hidden(VIEW_ID, false)?;
            self.desktop.front(VIEW_ID)?;
            self.desktop.raise_all(&[TASKBAR_ID])?;
            self.helper.view = Some(View { from, chosen: from, held: None, over: None, on, naming: None, shown: None });
            self.view_settle()
        }

        /// Something open is chosen, if anything is.
        fn view_settle(&mut self) -> Result<(), DeskError> {
            let (_, apps, count) = self.view_grid();
            if self.view_chosen(&apps[..count]).is_none() && let Some(view) = &mut self.helper.view {
                view.chosen = apps[..count].first().copied();
            }
            Ok(())
        }

        /// Close the task view. With `refocus`, the keyboard goes back where
        /// it was, or to the topmost application.
        fn close_view(&mut self, refocus: bool) -> Result<(), DeskError> {
            let Some(view) = self.helper.view.take() else { return Ok(()) };
            self.desktop.set_hidden(VIEW_ID, true)?;
            let from = view.from.filter(|&app| self.desktop.hidden(app) == Ok(false));
            match from.or_else(|| self.topmost_on(view.on)) {
                Some(app) if refocus => self.focus_app(app),
                _ => Ok(()),
            }
        }

        fn toggle_view(&mut self) -> Result<(), DeskError> {
            if self.helper.view.is_some() { self.close_view(true) } else { self.open_view() }
        }

        /// Go to the window chosen in the task view.
        fn view_go(&mut self) -> Result<(), DeskError> {
            let chosen = self.helper.view.and_then(|view| view.chosen).filter(|&app| self.running[slot(app)]);
            self.close_view(chosen.is_none())?;
            chosen.map_or(Ok(()), |app| self.show(app))
        }

        /// Have `app` closed from the task view. One that asks something
        /// first is gone to.
        fn view_close(&mut self, app: u32) -> Result<(), DeskError> {
            self.close_button(app)?;
            if app == EDITOR_ID && self.running[slot(app)] {
                self.close_view(false)?;
                return self.show(app);
            }
            self.view_settle()
        }

        /// Put `app` on desktop `to`, from the task view.
        fn view_send(&mut self, app: u32, to: u8) -> Result<(), DeskError> {
            if to >= self.helper.spaces.count() {
                self.add_space()?;
            }
            self.helper.spaces.send(slot(app), to);
            if self.helper.spaces.away(slot(app)) {
                self.desktop.set_hidden(app, true)?;
                self.desktop.set_hidden(app + FRAME, true)?;
            }
            self.view_settle()
        }

        /// Show desktop `to` in the task view.
        fn view_space(&mut self, to: u8) -> Result<(), DeskError> {
            let on = self.in_use();
            self.close_view(true)?;
            self.go_to_space(on, to)?;
            self.open_view()
        }

        /// The desktop the task view shows.
        fn space_now(&self) -> u8 {
            self.helper.spaces.now(self.in_use())
        }

        /// Keep the desktops in WolfFS, and say what was done with one.
        #[inline(never)]
        fn spaces_changed(&mut self, n: u8, done: &[u8]) -> Result<(), DeskError> {
            let mut line = Line::<64>::new();
            self.space_name(n, &mut line);
            line.say(done, self.setup.words);
            self.keep_spaces();
            self.hint(line.as_bytes())
        }

        #[inline(never)]
        fn keep_spaces(&mut self) {
            let mut text = Line::<SPACES_BYTES>::new();
            self.helper.spaces.store(&mut |part| text.put(part));
            if self.setup.keep {
                self.windows_stand(&mut text);
            }
            // Without a volume they last as long as the session, as all does.
            let _ = self.files.write_file(SPACES_FILE, text.as_bytes());
        }

        /// How the desktop's own windows stand, a line each, and the
        /// desktops the screens show.
        fn windows_stand(&self, text: &mut Line<SPACES_BYTES>) {
            for app in self.desktop.order().filter(|app| APPS[..arrangement::WINDOWS.len()].contains(app)) {
                let at = slot(app);
                let (true, Ok(screen), Ok((x, y, ..))) = (self.running[at], self.home(app), self.desktop.bounds(app + FRAME)) else { continue };
                let (left, top, ..) = self.work(screen);
                let (zone, (x, y, w, h)) = match self.snapped(app) {
                    Some((zone, before)) => (Some(zone), before),
                    None => { let (w, h) = self.size_of(app); (None, (x, y, w, h)) }
                };
                let spaces = &self.helper.spaces;
                let stood = Stood { window: at, screen, space: spaces.of(at), minimised: spaces.minimised(at), zone, at: (x - left, y - top), size: (w, h) };
                stood.store(if app == EDITOR_ID { self.editor.path() } else { "" }, &mut |part| text.put(part));
            }
            text.put(b"shown=");
            for screen in 0..SCREENS as u8 {
                text.put(&[b'0' + self.helper.spaces.now(screen)]);
            }
            text.put(b"\n");
        }

        /// Write how the windows stand once they have stood so for a while,
        /// so that a machine that loses its power has them too.
        #[inline(never)]
        fn watch_windows(&mut self) {
            if !self.setup.keep || self.drag.is_some() || self.leaving.is_some() || self.comes_back() {
                return;
            }
            let mut text = Line::<SPACES_BYTES>::new();
            self.windows_stand(&mut text);
            if self.helper.watch.look(arrangement::mark(text.as_bytes()), self.now) {
                self.keep_spaces();
            }
        }

        /// Open the desktop's own windows as they were left, if the person
        /// wants that and the file says how. Those it does not name stay
        /// closed.
        #[inline(never)]
        fn put_windows(&mut self) -> Result<(), DeskError> {
            let mut file = [0u8; 2 * SPACES_BYTES];
            let read = if self.setup.keep { self.files.read_file(SPACES_FILE, &mut file).unwrap_or(0) } else { 0 };
            let lines = || file[..read].split(|&b| b == b'\n');
            if !lines().any(|line| Stood::load(line).is_some()) {
                return Ok(());
            }
            self.settle_spaces()?;
            for app in &APPS[..arrangement::WINDOWS.len()] {
                if self.running[slot(*app)] && !lines().filter_map(Stood::load).any(|(stood, _)| APPS[stood.window] == *app) {
                    self.close(*app)?;
                }
            }
            for (stood, file) in lines().filter_map(Stood::load) {
                self.put_window(stood, file)?;
            }
            let shown = lines().find_map(|line| line.strip_prefix(b"shown="));
            for (screen, to) in (0..SCREENS as u8).zip(shown.unwrap_or(b"")) {
                if self.outputs.area(screen).is_some() {
                    self.helper.spaces.go(screen, to.wrapping_sub(b'0'), None);
                }
            }
            for app in APPS {
                self.seen_or_not(app)?;
            }
            match self.topmost_on(self.main).or_else(|| self.topmost()) {
                Some(app) => self.focus_app(app),
                None => Ok(self.desktop.unfocus()),
            }
        }

        /// Open one window as it stood, as far as the screens allow it now.
        fn put_window(&mut self, stood: Stood, file: &str) -> Result<(), DeskError> {
            let app = APPS[stood.window];
            let on = Some(stood.screen).filter(|&n| self.outputs.area(n).is_some()).unwrap_or(self.main);
            let (left, top, ..) = self.work(on);
            self.unsnap(app);
            self.place(app, left + stood.at.0, top + stood.at.1)?;
            if resizable(app) {
                self.set_size(app, on, (stood.size.0.max(1), stood.size.1.max(1)))?;
            }
            self.settle_on(app, on, true)?;
            if app == EDITOR_ID && !file.is_empty() && self.files.exists(file) {
                let files = &mut *self.files;
                self.editor.load(file, |buf| files.read_file(file, buf).ok());
            }
            self.launch(app)?;
            if let Some(zone) = stood.zone {
                let (x, y, ..) = self.desktop.bounds(app + FRAME)?;
                self.snap(app, on, zone, (x, y))?;
            }
            self.raise(app)?;
            let at = slot(app);
            self.helper.spaces.stands(at, on);
            self.helper.spaces.send(at, stood.space);
            self.helper.spaces.minimise(at, stood.minimised);
            Ok(())
        }

        #[inline(never)]
        fn apply_spaces(&mut self) {
            let mut text = [0u8; 2 * SPACES_BYTES];
            if let Ok(n) = self.files.read_file(SPACES_FILE, &mut text) {
                self.helper.spaces.load(&text[..n]);
            }
        }

        /// Another desktop, if there can be one more.
        fn add_space(&mut self) -> Result<(), DeskError> {
            match self.helper.spaces.add() {
                Some(n) => self.spaces_changed(n, b" is new"),
                None => self.hint(b"there can't be more desktops"),
            }
        }

        /// Without desktop `n`: its windows go to the one beside it.
        fn remove_space(&mut self, n: u8) -> Result<(), DeskError> {
            let mut line = Line::<64>::new();
            self.space_name(n, &mut line);
            if !self.helper.spaces.remove(n) {
                return self.hint(b"one desktop stays");
            }
            for app in APPS {
                self.seen_or_not(app)?;
            }
            self.keep_spaces();
            line.say(b" is gone, its windows are beside it", self.setup.words);
            self.hint(line.as_bytes())?;
            self.view_settle()
        }

        fn move_space(&mut self, n: u8, to: u8) -> Result<(), DeskError> {
            if n == to || to >= self.helper.spaces.count() {
                return Ok(());
            }
            self.helper.spaces.move_to(n, to);
            let mut done = Line::<24>::new();
            done.put(b" is number ");
            done.number(u64::from(to) + 1);
            self.spaces_changed(to, done.as_bytes())
        }

        /// Show or hide the windows of `app` as its desktop is.
        fn seen_or_not(&mut self, app: u32) -> Result<(), DeskError> {
            let hidden = !(self.running[slot(app)] && self.helper.spaces.shows(slot(app)));
            self.desktop.set_hidden(app + FRAME, hidden)?;
            Ok(self.desktop.set_hidden(app, hidden)?)
        }

        /// Write another name for the desktop shown.
        fn name_space(&mut self) {
            let name = spaces::Name::of(self.helper.spaces.name(self.space_now()));
            self.set_naming(Some(name));
        }

        fn set_naming(&mut self, naming: Option<spaces::Name>) {
            if let Some(view) = &mut self.helper.view {
                (view.naming, view.shown) = (naming, None);
            }
        }

        /// A key while a desktop's name is written, and the text it gives.
        #[inline(never)]
        fn naming_key(&mut self, mut name: spaces::Name, usage: u16, typed: &[u8]) -> Result<(), DeskError> {
            match usage {
                ESCAPE => self.set_naming(None),
                ENTER => {
                    let now = self.space_now();
                    let mut spelled = [0u8; 2 * spaces::NAME];
                    self.helper.spaces.rename(now, name.spelled(&mut spelled).unwrap_or(""));
                    self.set_naming(None);
                    self.spaces_changed(now, b" is its name")?;
                }
                _ => {
                    if name.key("", typed) == wolfos_model::line_edit::Did::Full {
                        self.hint(b"a desktop's name has no room for more")?;
                    }
                    self.set_naming(Some(name));
                }
            }
            Ok(())
        }

        #[inline(never)]
        fn view_key(&mut self, usage: u16, typed: &[u8]) -> Result<(), DeskError> {
            if let Some(name) = self.helper.view.and_then(|view| view.naming) {
                return self.naming_key(name, usage, typed);
            }
            let (grid, apps, count) = self.view_grid();
            let at = self.view_chosen(&apps[..count]).unwrap_or(0);
            let now = self.space_now();
            let to = match usage {
                ESCAPE => return self.close_view(true),
                INSERT => return self.add_space(),
                F2 => return Ok(self.name_space()),
                DELETE if self.ctrl => return self.remove_space(now),
                LEFT if self.ctrl => return self.move_space(now, now.saturating_sub(1)),
                RIGHT if self.ctrl => return self.move_space(now, now + 1),
                ENTER | SPACE => return self.view_go(),
                DELETE => return apps[..count].get(at).map_or(Ok(()), |&app| self.view_close(app)),
                _ if self.space_digit(usage) => {
                    let to = (usage - DIGIT_1) as u8;
                    return match apps[..count].get(at) {
                        Some(&app) if self.shift => self.view_send(app, to),
                        _ if self.shift => Ok(()),
                        _ => self.view_space(to),
                    };
                }
                TAB => (at + if self.shift { count.max(1) - 1 } else { 1 }) % count.max(1),
                LEFT => grid.step(at, overview::Way::Left),
                RIGHT => grid.step(at, overview::Way::Right),
                UP => grid.step(at, overview::Way::Up),
                DOWN => grid.step(at, overview::Way::Down),
                _ => return Ok(()),
            };
            self.view_choose(apps[..count].get(to).copied());
            Ok(())
        }

        fn view_choose(&mut self, app: Option<u32>) {
            if let (Some(view), Some(_)) = (&mut self.helper.view, app) {
                view.chosen = app;
            }
        }

        /// The primary button went down in the task view.
        #[inline(never)]
        fn view_press(&mut self, at: (i32, i32), width: u32) -> Result<(), DeskError> {
            self.set_naming(None);
            if let Some(to) = overview::space_at(at, self.boxes(), width) {
                if to >= self.helper.spaces.count() {
                    return self.add_space();
                }
                if self.helper.spaces.count() > 1 && overview::closes_space(to, self.boxes(), width).is_some_and(|place| overview::within(place, at)) {
                    return self.remove_space(to);
                }
                return Ok(self.view_hold(Held::Space(to)));
            }
            let (grid, apps, _) = self.view_grid();
            let Some(n) = grid.at(at) else { return self.close_view(true) };
            if grid.closes(n, at) {
                return self.view_close(apps[n]);
            }
            self.view_choose(Some(apps[n]));
            self.view_hold(Held::App(apps[n]));
            Ok(())
        }

        fn view_hold(&mut self, held: Held) {
            if let Some(view) = &mut self.helper.view {
                view.held = Some(held);
            }
        }

        /// The primary button went up again. A window let go where it was is
        /// gone to, on a desktop it is put there. A desktop let go where it
        /// was is shown, on another it takes that one's place.
        #[inline(never)]
        fn view_release(&mut self, held: Held) -> Result<(), DeskError> {
            let (px, py) = self.router.pointer();
            let (x, y, width, _) = self.desktop.bounds(VIEW_ID)?;
            let at = (px - x, py - y);
            if let Some(view) = &mut self.helper.view {
                view.over = None;
            }
            let to = overview::space_at(at, self.boxes(), width);
            let app = match (held, to) {
                (Held::Space(n), Some(to)) if n == to => return self.view_space(n),
                (Held::Space(n), Some(to)) => return self.move_space(n, to.min(self.helper.spaces.count() - 1)),
                (Held::Space(_), None) => return Ok(()),
                (Held::App(app), Some(to)) => return self.view_send(app, to),
                (Held::App(app), None) => app,
            };
            let (grid, apps, _) = self.view_grid();
            if grid.at(at).is_some_and(|n| apps[n] == app) { self.view_go() } else { Ok(()) }
        }

        /// One press or release of a USB HID keyboard usage. `facts` is
        /// read only if a command runs. With sticky keys on, a modifier that
        /// is let go may stay down until a later key.
        // Its own frame, so the session loop that calls it stays small.
        #[inline(never)]
        pub fn key(
            &mut self,
            usage: u16,
            down: bool,
            facts: impl Fn() -> Facts,
            screen: &mut dyn Output,
        ) -> Result<Outcome, DeskError> {
            let Ease { slow, bounce, .. } = self.setup.ease;
            match self.helper.patience.feed((slow, bounce), self.now * TICK_MS, (usage, down)) {
                Some(event) => self.counted(event, facts, screen),
                None => Ok(Outcome { repaint: None, ran: None, action: Action::None }),
            }
        }

        /// A key of the keyboard on the screen. Slow and bounce keys are for
        /// fingers on real ones: here a modifier waits for the next key, and
        /// would be taken for one that was let go too soon.
        #[inline(never)]
        pub fn board_key(&mut self, usage: u16, down: bool, facts: impl Fn() -> Facts, screen: &mut dyn Output) -> Result<Outcome, DeskError> {
            self.counted((usage, down), facts, screen)
        }

        /// The key that has been held for as long as slow keys ask, if one was
        /// by now: what `key` would have said (ADR-0500).
        #[inline(never)]
        pub fn held_key(&mut self, facts: impl Fn() -> Facts, screen: &mut dyn Output) -> Result<Option<Outcome>, DeskError> {
            match self.helper.patience.due(self.setup.ease.slow, self.now * TICK_MS) {
                Some(event) => self.counted(event, facts, screen).map(Some),
                None => Ok(None),
            }
        }

        fn counted(&mut self, (usage, down): (u16, bool), facts: impl Fn() -> Facts, screen: &mut dyn Output) -> Result<Outcome, DeskError> {
            let before = self.sticky.held();
            let events = self.sticky.feed(self.setup.ease.sticky, (usage, down));
            if self.sticky.held() != before {
                self.show_status()?;
            }
            let mut all = Outcome { repaint: None, ran: None, action: Action::None };
            for &(usage, down) in events.as_slice() {
                let one = self.one_key(usage, down, &facts, screen)?;
                all.repaint = one.repaint.or(all.repaint);
                if one.ran.is_some() || !matches!(one.action, Action::None) {
                    (all.ran, all.action) = (one.ran, one.action);
                }
            }
            if (usage, down) == (CAPS_LOCK, true) {
                self.lock_caps(!self.caps);
                self.show_board(false)?;
                all.repaint = self.compose(screen)?.or(all.repaint);
            }
            if events.as_slice().is_empty() {
                self.after()?;
                all.repaint = self.compose(screen)?;
            }
            Ok(all)
        }

        /// Alt-Tab moves the focus to the next shown application; everything
        /// else goes to the focused window.
        #[inline(never)]
        fn one_key(
            &mut self,
            usage: u16,
            down: bool,
            facts: impl FnOnce() -> Facts,
            screen: &mut dyn Output,
        ) -> Result<Outcome, DeskError> {
            let quiet = |desk: &mut Self, screen: &mut dyn Output| -> Result<Outcome, DeskError> {
                desk.after()?;
                Ok(Outcome { repaint: desk.compose(screen)?, ran: None, action: Action::None })
            };
            if usage == ENTER {
                self.enter = down;
            }
            // A size being tried asks for an answer first; releases still
            // reach the window that saw the press.
            if let Some(trying) = self.trying.as_mut() {
                match trying.trial.key(usage, down) {
                    Verdict::Keep => self.keep_screen()?,
                    Verdict::Back => self.put_screen_back()?,
                    Verdict::Wait => {}
                }
                if down {
                    return quiet(self, screen);
                }
            }
            if usage == LEFT_ALT || usage == RIGHT_ALT {
                self.alt = down;
            }
            if usage >= u16::from(FIRST_MODIFIER) && !down {
                self.let_go(usage);
            }
            if usage == LEFT_SHIFT || usage == RIGHT_SHIFT {
                self.shift = down;
            }
            if usage == RIGHT_ALT {
                self.altgr = down;
            }
            if usage == LEFT_CTRL || usage == RIGHT_CTRL {
                self.ctrl = down;
            }
            if self.helper.asking.is_some() {
                if u32::from(usage) == MOVE_KEY {
                    self.gui = down;
                }
                self.gui_tap = false;
                self.asking_key(usage, down)?;
                return quiet(self, screen);
            }
            // A tap of Left GUI alone opens or closes the launcher; with a
            // key or a press in between it was a modifier.
            let tapped = u32::from(usage) == MOVE_KEY && !down && core::mem::take(&mut self.gui_tap);
            if u32::from(usage) == MOVE_KEY && down {
                self.gui_tap = true;
            } else if down {
                self.gui_tap = false;
            }
            if usage == TAB && down && self.alt {
                self.switch(self.shift)?;
                self.swallow_tab = true;
                return quiet(self, screen);
            }
            if usage == TAB && !down && self.swallow_tab {
                self.swallow_tab = false;
                return quiet(self, screen);
            }
            if u32::from(usage) == MOVE_KEY {
                self.gui = down;
            }
            // The Shift of Shift+Tab is about where it goes.
            let tabbed = usage == TAB;
            let usage = if tabbed { self.tab(down) } else { usage };
            // Ctrl hushes the voice, as elsewhere.
            if usage == LEFT_CTRL && down {
                self.speaker.borrow_mut().stop();
            }
            if down && usage < u16::from(FIRST_MODIFIER) {
                // What helps to see changes nothing of where one is.
                self.helper.typed |= !(self.gui && self.setup.habits.meant(usage).is_some_and(|usage| self.helps(usage)));
                self.helper.listen = self.now + LISTEN_TICKS;
            }
            if self.setup.ease.keys && (PAD_1..=PAD_0).contains(&usage) {
                return self.pad_key(usage, down, screen);
            }
            if down && self.helper.bar.is_some() && self.bar_key(usage)? {
                return quiet(self, screen);
            }
            if down && self.gui && self.setup.habits.meant(usage).map_or(Ok(false), |usage| self.help_key(usage))? {
                return quiet(self, screen);
            }
            // Print Screen saves the desktop's picture, with Alt the
            // window's and with Shift one screen's, whatever has the focus;
            // the session does it (ADR-0444, ADR-0456).
            if usage == PRINT_SCREEN {
                let mut outcome = quiet(self, screen)?;
                if down {
                    let what = if self.alt { What::Window } else if self.shift { What::Screen(None) } else { What::All };
                    (outcome.ran, outcome.action) = (Some("screenshot"), Action::Screenshot(Shot::png(what)));
                }
                return Ok(outcome);
            }
            // Window shortcuts: Alt+F4 closes the focused application (as
            // its close button does).
            let focused_app = self.focused().and_then(app_of);
            if down && !self.menu_open() {
                if let Some(app) = focused_app {
                    match usage {
                        F4 if self.alt => {
                            self.close_button(app)?;
                            return quiet(self, screen);
                        }
                        _ => {}
                    }
                }
            }
            if usage == SPACE && self.gui && down {
                self.swap_layouts()?;
                return quiet(self, screen);
            }
            if self.input_key(usage, down)? {
                return quiet(self, screen);
            }
            if down && (usage == MENU_KEY || usage == F10 && self.shift) && self.about_key()? {
                return quiet(self, screen);
            }
            let delivery = self.router.handle(
                &mut self.desktop,
                Event::Key { code: u32::from(usage), down },
            )?;
            let mut ran = None;
            let mut action = Action::None;
            match delivery {
                Some(Delivery::Key { id: MONITOR_ID, code, down }) => {
                    // Its keymap still follows the modifiers.
                    let typed = delivery.and_then(|d| self.monitor.deliver(d));
                    if down && self.monitor_page == PROGRAMS_PAGE && !self.gui && !matches!(code as u16, LEFT | RIGHT) {
                        let ask = self.helper.list.key(code as u16, typed.as_ref().map_or(b"", super::Encoded::as_bytes));
                        self.list_asks(ask)?;
                    } else if down {
                        self.monitor_key(code as u16)?;
                    }
                }
                Some(Delivery::Key { id: LAUNCHER_ID, code, down }) => {
                    let typed = delivery.and_then(|d| self.helper.launcher_window.deliver(d));
                    match self.helper.menu.key(code as u16, down) {
                        Choice::None => {
                            if down && !self.gui && typed.is_some_and(|typed| self.helper.menu.write(typed.as_bytes())) {
                                self.find_more();
                                self.show_launcher()?;
                            }
                        }
                        Choice::Moved => self.show_launcher()?,
                        Choice::Chosen(entry) => (ran, action) = self.choose(entry)?,
                        Choice::Dismissed => self.close_launcher(true)?,
                    }
                }
                Some(Delivery::Key { id: PANEL_ID, code, down }) => {
                    if down {
                        self.panel_key(code as u16)?;
                    }
                }
                Some(Delivery::Key { id: QUESTION_ID, code, down }) => {
                    if down {
                        self.question_key(code as u16)?;
                    }
                }
                Some(Delivery::Key { id: VIEW_ID, code, down }) => {
                    // The modifiers too, so that a name is written as the
                    // layout has it.
                    let first = self.program_keys.key(code as u16, down);
                    let second = self.program_keys.pending();
                    if down {
                        let mut typed = Line::<16>::new();
                        for (key, mods) in second.into_iter().chain(first) {
                            typed.put(encode(key, mods, false).as_bytes());
                        }
                        let mut pasted = [0u8; PASTE_BYTES];
                        let mut text = Line::<PASTE_BYTES>::new();
                        text.put(paste(typed.as_bytes(), self.editor.clipboard(), &mut pasted));
                        self.view_key(code as u16, text.as_bytes())?;
                    }
                }
                Some(Delivery::Key { id: FILES_ID, code, down }) => {
                    // Commands go by key; prompts take the typed text.
                    let typed = delivery.and_then(|d| self.files_window.deliver(d));
                    let typed = typed.as_ref().map_or(&b""[..], super::Encoded::as_bytes);
                    let mut pasted = [0u8; PASTE_BYTES];
                    (self.files.shift, self.files.ctrl, self.files.alt) = (self.shift && (!tabbed || self.ctrl), self.ctrl, self.alt);
                    let event = self.files.key(code as u16, down, paste(typed, self.editor.clipboard(), &mut pasted));
                    if let Some(copied) = self.files.take_copied() {
                        self.editor.set_clipboard(copied.as_str());
                    }
                    self.files_event(event)?;
                }
                Some(Delivery::Key { id: EDITOR_ID | TERMINAL_ID, code, down: true }) if self.type_key(code as u16)? => {}
                Some(Delivery::Key { id: EDITOR_ID, .. }) => {
                    if let Some(bytes) = delivery.and_then(|d| self.editor_window.deliver(d)) {
                        self.edit(bytes.as_bytes())?;
                    }
                }
                Some(Delivery::Key { id: SETTINGS_ID, code, down }) => {
                    let typed = delivery.and_then(|d| self.settings_window.deliver(d));
                    let typed = typed.as_ref().map_or(&b""[..], super::Encoded::as_bytes);
                    let sought = down && !self.gui && self.settings.write(typed, code as u16, self.setup.words);
                    let change = if sought { Change::Selection } else { self.settings.key(code as u16, down, self.speed, self.audio, self.setup.ease) };
                    self.settings_change(change)?;
                    if self.pending.0.is_some() || self.pending.1 != Action::None {
                        (ran, action) = self.take_action();
                    }
                }
                Some(Delivery::Key { id, code, down }) if program(id).is_some() => {
                    self.program_key(id, code, down);
                }
                Some(Delivery::Key { id: TERMINAL_ID, code, down: true }) if self.ctrl && self.tab_count > 1 && code as u16 == TAB => {
                    let step = if self.shift { self.tab_count - 1 } else { 1 };
                    self.show_tab((self.tab + step) % self.tab_count)?;
                }
                Some(Delivery::Key { id: TERMINAL_ID, code, down: true }) if self.shift && !self.ctrl && self.look_back(code as u16)? => {}
                _ => {
                    if let Some(bytes) = delivery.and_then(|d| self.term.deliver(d)) {
                        if self.finding.is_none() {
                            if self.ctrl && self.shift && matches!(bytes.as_bytes(), b"\x04" | b"\x06" | b"\x14" | b"\x17") {
                                match bytes.as_bytes() {
                                    b"\x06" => self.find_in_terminal(Seek::Here)?,
                                    b"\x04" => self.split()?,
                                    b"\x14" => self.new_tab()?,
                                    _ => self.close_tab(self.tab)?,
                                }
                                self.after()?;
                                return Ok(Outcome { repaint: self.compose(screen)?, ran, action });
                            }
                            // What is typed is seen.
                            self.term.look_back(&mut self.desktop, isize::MIN)?;
                        }
                        (ran, action) = self.terminal_input(Some(bytes.as_bytes()), facts)?;
                    }
                }
            }
            if tapped {
                self.toggle_launcher()?;
            }
            self.after()?;
            Ok(Outcome { repaint: self.compose(screen)?, ran, action })
        }

        /// What a row about the passphrase does: as `vault` in WolfTerminal,
        /// with what that says as a notice.
        #[inline(never)]
        fn guard(&mut self, guard: Guard) -> Result<(), DeskError> {
            let there = self.setup.vault;
            let chip = there.is_some_and(|vault| vault.chip);
            let words: &[u8] = match guard {
                Guard::Passphrase if there.is_some_and(|vault| super::desktop_shell::asks_for_this_start(&vault, &mut ShellVolume(&mut *self.files, &mut self.spare))) => b"set start",
                Guard::Passphrase if chip => b"set tpm",
                Guard::Passphrase => b"set",
                _ if there.is_none() => return self.notify(b"First choose a passphrase"),
                Guard::Recovery => b"recovery",
                Guard::Chip if chip => b"set",
                Guard::Chip => b"set tpm",
                Guard::Files => match super::desktop_shell::Volume::sealing(&mut ShellVolume(&mut *self.files, &mut self.spare)) {
                    Seals::Open | Seals::Turning { opening: true, .. } => b"files on",
                    _ => b"files off",
                },
                Guard::Locks if self.setup.patient => b"lock auto",
                Guard::Locks => b"lock manual",
            };
            let facts = self.complete(self.facts);
            let reply = super::desktop_shell::vault_reply(words, facts, &mut ShellVolume(&mut *self.files, &mut self.spare));
            match reply.action {
                Action::Ask(purpose) => return self.ask(purpose, there),
                Action::Setup(setup) => return self.change_setup(setup),
                #[cfg(any(test, wolfos_desktop))]
                Action::Seal(on) => self.helper.seal = Some(on),
                _ => {}
            }
            self.notify(reply.as_bytes())
        }

        /// What can open a kind of files, one of `habits::OPENS`: WolfOS's own,
        /// the one that does it by itself first, and the programs in /apps.
        #[inline(never)]
        fn openers(&mut self, kind: usize) -> ([Opener; OPENERS], usize) {
            let (mut all, mut count) = ([Opener::OWN; OPENERS], 0);
            let mut add = |own: Option<Opener>| {
                if let (Some(place), Some(own)) = (all.get_mut(count), own) {
                    *place = own;
                    count += 1;
                }
            };
            OPENS[kind].1.iter().for_each(|own| add(Opener::new(own, false)));
            // Without a volume, or without that folder, there are no others.
            let _ = self.files.folder("apps", &mut |entry| {
                if let Some(name) = entry.name().strip_suffix(".elf").filter(|_| !entry.is_dir()) {
                    add(Opener::new(name, true));
                }
            });
            (all, count)
        }

        /// Type a task's command in WolfTerminal, for all to see what it does
        /// and what came of it.
        #[inline(never)]
        fn run_task(&mut self, task: Task) -> Result<(Option<&'static str>, Action), DeskError> {
            if self.shell.foreground().is_some() || self.finding.is_some() {
                self.hint(b"WolfTerminal is in use: end what runs there first")?;
                return Ok((None, Action::None));
            }
            self.launch(TERMINAL_ID)?;
            self.term.choose_none(&mut self.desktop)?;
            let facts = self.facts;
            // Whatever was half typed is left out.
            for part in [&b"\x1b[F"[..], b"\x15", task.command().as_bytes(), b"\r"] {
                let (ran, action) = self.terminal_input(Some(part), || facts)?;
                if ran.is_some() || action != Action::None {
                    return Ok((ran, action));
                }
            }
            Ok((None, Action::None))
        }

        /// Do what WolfSettings asked for.
        #[inline(never)]
        fn settings_change(&mut self, change: Change) -> Result<(), DeskError> {
            match change {
                Change::None => {}
                Change::Selection => self.show_settings()?,
                Change::Layout(step) => {
                    self.set_layout(step_layout(self.layout, step))?;
                    self.store_settings()?;
                }
                Change::Other(step) => {
                    self.other = step_layout(self.other, step);
                    self.store_settings()?;
                }
                Change::Speed(speed) => {
                    self.speed = speed;
                    self.store_settings()?;
                }
                Change::Volume(volume) => {
                    self.audio.set_volume(volume);
                    self.store_settings()?;
                }
                Change::Mute(muted) => {
                    self.audio.set_muted(muted);
                    self.store_settings()?;
                }
                Change::Scale(screen, step) => {
                    if let Some(size) = self.sizes()[screen] {
                        let (w, h) = self.setup.turns[screen].facing(size);
                        let mut setup = self.setup;
                        setup.scales[screen] = Viewport::next_scale(w, h, setup.scales[screen], step);
                        self.change_setup(setup)?;
                    }
                }
                Change::Turn(screen, step) => {
                    let mut setup = self.setup;
                    setup.turns[screen] = setup.turns[screen].step(step);
                    self.change_setup(setup)?;
                }
                Change::Place(step) => self.change_setup(Setup { place: self.setup.place.step(step), ..self.setup })?,
                Change::Primary => self.change_setup(Setup { primary: 1 - self.setup.primary, ..self.setup })?,
                Change::Apart => self.change_setup(Setup { apart: !self.setup.apart, ..self.setup })?,
                Change::Words(step) => {
                    let next = (self.setup.words as isize + isize::from(step)).rem_euclid(Language::ALL.len() as isize) as usize;
                    self.change_setup(Setup { words: Language::ALL[next], ..self.setup })?
                }
                Change::Quiet => self.change_setup(Setup { quiet: !self.setup.quiet, ..self.setup })?,
                Change::Keep => {
                    self.change_setup(Setup { keep: !self.setup.keep, ..self.setup })?;
                    // Off, the file forgets them.
                    self.keep_spaces();
                }
                Change::Network => self.decide_network(&mut |policy| {
                    (policy.off, policy.damaged) = (!policy.off, false);
                    true
                })?,
                Change::App(app, step) => self.decide_network(&mut |policy| {
                    let name = wolf_settings::NET_APPS[app];
                    let access = policy.access(name).step(step);
                    // Nothing is written over a file still to be mended.
                    !policy.damaged && Name::new(name).is_some_and(|name| policy.set_access(name, access).is_ok())
                })?,
                Change::Type(step) => self.step_type(step)?,
                Change::Letters(step) => {
                    let at = LETTERS.iter().position(|&size| size == self.setup.letters).unwrap_or(0) as isize;
                    let next = (at + isize::from(step)).rem_euclid(LETTERS.len() as isize) as usize;
                    self.change_setup(Setup { letters: LETTERS[next], ..self.setup })?;
                }
                Change::Power(step) => self.change_setup(Setup { power: self.setup.power.step(step), ..self.setup })?,
                Change::Bright(step) => self.brighten(step)?,
                Change::Vault(guard) => self.guard(guard)?,
                Change::Habits(habits) => {
                    self.change_setup(Setup { habits, ..self.setup })?;
                    self.show_status()?;
                }
                Change::Opens(kind, step) => {
                    let mut habits = self.setup.habits;
                    let (all, count) = self.openers(kind);
                    let now = all[..count].iter().position(|&own| own == habits.opens[kind]).unwrap_or(0) as isize;
                    habits.opens[kind] = match (now + isize::from(step)).rem_euclid(count.max(1) as isize) as usize {
                        0 => Opener::OWN,
                        n => all[n],
                    };
                    self.change_setup(Setup { habits, ..self.setup })?;
                }
                Change::Zone(zone) => {
                    self.zone = zone;
                    self.show_status()?;
                    self.store_settings()?;
                }
                Change::Do(task) => self.pending = self.run_task(task)?,
                change @ (Change::Radio | Change::Plugged) => {
                    self.monitor_page = if change == Change::Radio { RADIO_PAGE } else { DEVICE_PAGE };
                    self.launch(MONITOR_ID)?;
                    self.show_monitor()?;
                }
                Change::Lid(step) => self.change_setup(Setup { lid: self.setup.lid.step(step), ..self.setup })?,
                Change::Device(step) => self.change_setup(Setup { device: Profile::step(self.setup.device, step), ..self.setup })?,
                Change::Ease(ease) => self.change_setup(Setup { ease, ..self.setup })?,
                Change::Screen(screen, step) => {
                    if let Some(size) = self.infos()[screen].next(step, screen > 0) {
                        self.try_screen(screen, size)?;
                    }
                }
            }
            Ok(())
        }

        /// The primary (0) or secondary (1) button went down in one of the
        /// desktop's own windows, or up, at (`x`, `y`) of it (ADR-0491).
        #[inline(never)]
        fn own_button(&mut self, id: u32, (x, y): (i32, i32), button: u8, down: bool) -> Result<(), DeskError> {
            let at = self.cell_at(id, x, y);
            let twice = down && button == 0 && self.twice(id, at);
            let back = button == 1;
            match id {
                _ if button > 1 || back && !down => {}
                FILES_ID if button == 0 => {
                    self.files.col = at.1;
                    let pick = if self.ctrl { Pick::Also } else if self.shift { Pick::To } else { Pick::One };
                    let event = if down { self.files.press_row(at.0, twice, pick) } else { self.files.let_go(at.0) };
                    self.files_event(event)?;
                }
                EDITOR_ID if button == 0 && down => {
                    self.editor.point(at, if twice { Reach::Word } else if self.shift { Reach::To } else { Reach::At });
                    self.show_editor()?;
                }
                TERMINAL_ID if button == 0 && down => {
                    let pane = self.pane_at(x);
                    if pane != self.tab {
                        self.show_tab(pane)?;
                    }
                    let at = self.cell_at(TERMINAL_ID, x, y);
                    let reach = if twice { super::Choose::Word } else if self.shift { super::Choose::To } else { super::Choose::At };
                    self.term.choose(&mut self.desktop, at, reach)?;
                }
                SETTINGS_ID if down => {
                    let change = match self.settings.click((at.0, at.1), back) {
                        Some(usage) => self.settings.key(usage, true, self.speed, self.audio, self.setup.ease),
                        None => Change::Selection,
                    };
                    self.settings_change(change)?;
                }
                MONITOR_ID if down => self.monitor_click(at, back)?,
                TASKBAR_ID if back => self.toggle_view()?,
                PANEL_ID if back => self.panel_press(y, true)?,
                VIEW_ID if back => {
                    let (_, _, width, _) = self.desktop.bounds(VIEW_ID)?;
                    if let Some(to) = overview::space_at((x, y), self.boxes(), width).filter(|&to| to < self.helper.spaces.count()) {
                        self.view_space(to)?;
                        self.name_space();
                    }
                }
                _ => {}
            }
            Ok(())
        }

        /// The pointer moves with the primary button held since it went down
        /// in this window.
        #[inline(never)]
        fn own_drag(&mut self, id: u32, x: i32, y: i32) -> Result<(), DeskError> {
            let at = self.cell_at(id, x, y);
            if self.helper.clicked.is_some_and(|clicked| clicked.at == at) {
                return Ok(());
            }
            // Where it was last, so that each cell is told of once.
            if let Some(clicked) = &mut self.helper.clicked {
                clicked.at = at;
                clicked.when = None;
            }
            match id {
                FILES_ID => {
                    self.files.col = at.1;
                    let event = self.files.drag_row(at.0);
                    self.files_event(event)
                }
                EDITOR_ID => {
                    self.editor.point(at, Reach::To);
                    self.show_editor()
                }
                TERMINAL_ID => {
                    // Beyond the first or the last line there may be more.
                    let rows = self.term.grid().1 as i32;
                    let more = if at.0 < 0 { 1 } else if at.0 >= rows { -1 } else { 0 };
                    self.term.look_back(&mut self.desktop, more)?;
                    self.term.choose(&mut self.desktop, at, super::Choose::To)?;
                    Ok(())
                }
                _ => Ok(()),
            }
        }

        /// Whether a press in a row of `id` is the second of two. Every
        /// press is remembered.
        fn twice(&mut self, id: u32, at: (i32, i32)) -> bool {
            let before = self.helper.clicked;
            let twice = before.is_some_and(|before| {
                (before.id, before.at.0) == (id, at.0) && before.when.is_some_and(|when| self.now.wrapping_sub(when) <= u64::from(self.setup.habits.pair / 10))
            });
            // A third one is a first again.
            self.helper.clicked = Some(Clicked { id, at, when: (!twice).then_some(self.now) });
            twice
        }

        /// The row and column of a window's text at a place of its content;
        /// before the first they are less than 0.
        fn cell_at(&self, id: u32, x: i32, y: i32) -> (i32, i32) {
            match id {
                FILES_ID => self.files_window.at(x, y),
                EDITOR_ID => self.editor_window.at(x, y),
                SETTINGS_ID => self.settings_window.at(x, y),
                TERMINAL_ID => self.term.at(x, y),
                _ => self.monitor.at(x, y),
            }
        }

        /// WolfMonitor's heading turns its pages; a process is chosen, as the
        /// arrow keys do it.
        fn monitor_click(&mut self, (row, col): (i32, i32), back: bool) -> Result<(), DeskError> {
            if row == 0 {
                return self.monitor_key(if back { LEFT } else { RIGHT });
            }
            match (self.monitor_page, self.device_view) {
                (RADIO_PAGE, _) if !back => {
                    let ask = self.radio().and_then(|now| self.radio_page.press(row.max(0) as usize, &now));
                    return self.ask_radio(ask);
                }
                // A press on the one that is chosen opens it; the other
                // button goes back to the list.
                (DEVICE_PAGE, DeviceView::List) if !back && (2..2 + DEVICE_ROWS as i32).contains(&row) => {
                    let pressed = (self.device_row + 1).saturating_sub(DEVICE_ROWS) + row as usize - 2;
                    if pressed == self.device_row {
                        return self.device_key(ENTER);
                    }
                    if self.device_at(pressed).0.is_some() {
                        self.device_row = pressed;
                    }
                    return self.show_devices();
                }
                (DEVICE_PAGE, _) if back => return self.device_key(ESCAPE),
                (PROGRAMS_PAGE, _) if !back => return self.list_press(row as usize, col as usize),
                (0, _) if !back => {}
                _ => return Ok(()),
            }
            let (_, rows) = self.monitor.term.size();
            // The one that is chosen tells where they begin.
            let marked = |row: usize| self.monitor.term.cell(row, 1).ch() == '>' && self.monitor.term.cell(row, 0).ch() == ' ';
            let Some(chosen) = (0..rows).find(|&row| marked(row)) else { return Ok(()) };
            let Some(process) = (row as usize + self.selected).checked_sub(chosen) else { return Ok(()) };
            if process < MONITOR_PROCS && self.monitor.term.cell(row as usize, 2).ch().is_ascii_digit() {
                self.selected = process;
                self.show_monitor()?;
            }
            Ok(())
        }

        /// Do what WolfFiles asked for.
        fn files_event(&mut self, event: wolf_files::Event) -> Result<(), DeskError> {
            match event {
                wolf_files::Event::None => Ok(()),
                wolf_files::Event::Opened(bytes) => {
                    self.opened = (self.opened.0 + 1, bytes);
                    self.show_files()
                }
                wolf_files::Event::Changed | wolf_files::Event::Failed(_) | wolf_files::Event::Committed => self.show_files(),
                wolf_files::Event::Show(program) => self.show_file(program, false),
                wolf_files::Event::With(opener) => {
                    self.show_files()?;
                    self.show_file_with(opener)
                }
                wolf_files::Event::Edit => {
                    self.show_files()?;
                    self.edit_file(false)
                }
            }
        }

        /// Say in the windows how far the disk is with what was saved
        /// (ADR-0482). False if they said so already.
        fn follow_disk(&mut self) -> Result<bool, DeskError> {
            let progress = self.files.progress();
            let before = core::mem::replace(&mut self.progress, progress);
            if progress == before {
                return Ok(false);
            }
            if let Some(kept) = self.saving.and_then(|mark| progress.stays(mark)) {
                self.saving = None;
                if kept { self.editor.kept() } else { self.editor.lost() }
                self.show_editor()?;
            }
            if (progress.waits(), progress.failed) != (before.waits(), before.failed) {
                self.show_files()?;
                self.show_settings()?;
            }
            Ok(true)
        }

        /// `action`, unless it ends the session while the disk still writes:
        /// then nothing yet, and `left` gives it once the disk is done.
        fn leave(&mut self, action: Action, typed: bool) -> Result<Action, DeskError> {
            // While a machine waits on the disk its files stay as it left them.
            if !matches!(action, Action::Halt | Action::Poweroff | Action::Reboot | Action::SignOut) || self.comes_back() {
                return Ok(action);
            }
            if self.setup.keep {
                self.keep_spaces();
            }
            // The files go on with the next person, and what was copied does not.
            self.editor.clip().forget();
            if action != Action::SignOut {
                self.files.close();
            }
            let progress = self.files.progress();
            if !progress.waits() || progress.failed && self.told {
                return Ok(action);
            }
            self.leaving = Some((action, typed, progress.given));
            self.hint(b"writing your files to the disk first")?;
            Ok(Action::None)
        }

        /// The machine's power button: as `poweroff`, after the disk.
        pub fn power_off(&mut self) -> Result<Outcome, DeskError> {
            Ok(Outcome { repaint: None, ran: None, action: self.leave(Action::Poweroff, false)? })
        }

        /// What the person asked for when they left, if the disk has kept
        /// everything by now. If it failed they are told, and stay.
        fn left(&mut self) -> Result<Option<Action>, DeskError> {
            let Some((action, typed, mark)) = self.leaving else { return Ok(None) };
            let Some(kept) = self.files.progress().stays(mark) else { return Ok(None) };
            self.leaving = None;
            if kept {
                return Ok(Some(action));
            }
            self.told = true;
            self.warn(b"the disk failed: the last changes are lost if you leave. Ask again to leave")?;
            if typed {
                self.term.write(&mut self.desktop, super::desktop_shell::PROMPT)?;
            }
            Ok(Some(Action::None))
        }

        /// Whether `go_on` has more to do at once: a check of the disk, or
        /// the trash or a folder that takes many changes.
        pub fn checking(&self) -> bool {
            self.checking || self.files.goes_on()
        }

        /// How the files are on a disk that was not closed, once they have
        /// been read (ADR-0483). The person is told too.
        #[inline(never)]
        pub fn check_report(&mut self) -> Option<Result<wolf_files::Verified, wolf_files::Error>> {
            let report = self.files.take_report()?;
            let mut line = Line::<128>::new();
            let own = self.setup.words;
            line.say(b"WolfOS was cut off: ", own);
            match report {
                Ok(read) if read.bad == 0 => {
                    line.number(read.files.into());
                    line.say(b" files checked, all whole", own);
                }
                Ok(read) => {
                    line.number(read.bad.into());
                    line.say(b" of ", own);
                    line.number(read.files.into());
                    line.say(b" files are damaged. disk check names them", own);
                }
                Err(_) => line.say(b"the files could not be checked", own),
            }
            // What the status bar says is all that could fail.
            let _ = self.notify(line.as_bytes());
            Some(report)
        }

        /// Say on the disk that the session ended as it should.
        pub fn close_files(&mut self) {
            if self.comes_back() {
                return;
            }
            self.files.close();
        }

        /// Whether the person asked to leave and the disk is not done yet.
        pub const fn leaving(&self) -> bool {
            self.leaving.is_some()
        }

        /// Go on with what waited for the disk and need not any more
        /// (ADR-0481): what `key` would have said, if there was anything.
        #[inline(never)]
        pub fn go_on(&mut self, facts: impl FnOnce() -> Facts, screen: &mut dyn Output) -> Result<Option<Outcome>, DeskError> {
            let progress = self.follow_disk()?;
            self.checking = self.files.step_check() == wolf_files::Step::Went;
            #[cfg(any(test, wolfos_desktop))]
            self.files.forget_copy();
            let event = self.files.go_on();
            if let Some(event) = event {
                self.files_event(event)?;
            }
            let entered = self.shell.may_go_on(&mut ShellVolume(&mut *self.files, &mut self.spare));
            // Also what was entered in a tab that does not show now.
            let other = (0..self.tab_count).find(|&n| self.tabs[n].as_ref().is_some_and(|tab| tab.shell.may_go_on(&mut ShellVolume(&mut *self.files, &mut self.spare))));
            if let Some(n) = other.filter(|_| !entered && !progress && event.is_none()) {
                let (ran, action) = self.in_tab(n, |desk| desk.terminal_input(None, facts))?;
                self.after()?;
                return Ok(Some(Outcome { repaint: self.compose(screen)?, ran, action }));
            }
            #[cfg(any(test, wolfos_desktop))]
            {
                self.checking |= self.files.copy_went();
                self.checking |= self.files.step_seal() == wolf_files::Step::Went;
                if core::mem::discriminant(&self.files.seal_kind()) != core::mem::discriminant(&self.settings.files) {
                    self.show_settings()?;
                }
            }
            let leaves = self.left()?;
            if !progress && event.is_none() && !entered && leaves.is_none() {
                return Ok(None);
            }
            let (ran, action) = match leaves {
                Some(action) => (None, action),
                None if entered => self.terminal_input(None, facts)?,
                None => (None, Action::None),
            };
            self.after()?;
            Ok(Some(Outcome { repaint: self.compose(screen)?, ran, action }))
        }

        /// Give WolfTerminal's shell what was typed, or have it go on with the
        /// line that waited: the command it ran, and what the kernel must do.
        #[inline(never)]
        fn terminal_input(&mut self, bytes: Option<&[u8]>, facts: impl FnOnce() -> Facts) -> Result<(Option<&'static str>, Action), DeskError> {
                        if let Some(typed) = bytes && self.finding.is_some() {
                            self.find_typed(typed)?;
                            return Ok((None, Action::None));
                        }
                        // Ctrl+C is for what is chosen, if anything is, and
                        // Escape lets go of it; so does all else that is typed.
                        if let Some(typed) = bytes && self.term.terminal().has_chosen() {
                            if typed == b"\x03" {
                                self.copy_chosen()?;
                            }
                            self.term.choose_none(&mut self.desktop)?;
                            if matches!(typed, b"\x03" | b"\x1b") {
                                return Ok((None, Action::None));
                            }
                        }
                        let mut bytes = bytes;
                        if let (Some(typed), Some(_)) = (bytes, self.shell.foreground()) {
                            let mut pasted = [0u8; PASTE_BYTES];
                            if !self.console_typed(paste(typed, self.editor.clipboard(), &mut pasted)) {
                                return Ok((None, Action::None));
                            }
                            // The shell ends it.
                            bytes = Some(b"\x03");
                        }
                        let mut seen = None;
                        let own = self.complete(Facts::default());
                        let (before, on_disk) = (self.files.summary(), self.files.on_disk());
                        let mut none = NoProcesses;
                        let procs: &mut dyn Processes = match self.procs.as_deref_mut() {
                            Some(procs) => procs,
                            None => &mut none,
                        };
                        let mut pasted = [0u8; PASTE_BYTES];
                        let read = || {
                            let (mut read, known) = (facts(), self.display.is_some());
                            if known {
                                (read.width, read.height) = (own.width, own.height);
                            }
                            (read.setup, read.zone, read.screens, read.panel) = (own.setup, own.zone, own.screens, own.panel);
                            seen = Some(read);
                            read
                        };
                        let volume = &mut ShellVolume(&mut *self.files, &mut self.spare);
                        let reply: Reply = match bytes {
                            Some(bytes) => {
                                self.shell.input_with(paste(bytes, self.editor.clipboard(), &mut pasted), read, volume, procs)
                            }
                            None => self.shell.go_on(read, volume, procs),
                        };
                        if let Some(copied) = self.shell.take_copied() {
                            self.editor.set_clipboard(copied.as_str());
                        }
                        let (ran, action) = (reply.ran, reply.action);
                        if matches!(action, Action::Tree) {
                            let before = reply.as_bytes().strip_suffix(super::desktop_shell::PROMPT).unwrap_or(b"");
                            self.term.write(&mut self.desktop, before)?;
                            self.write_tree()?;
                            self.term.write(&mut self.desktop, super::desktop_shell::PROMPT)?;
                        } else {
                            self.term.write(&mut self.desktop, reply.as_bytes())?;
                        }
                        if ran.is_some() {
                            let said = reply.as_bytes();
                            self.hear(said.strip_suffix(super::desktop_shell::PROMPT).unwrap_or(said));
                        }
                        if ran.is_some() {
                            self.commands += 1;
                        }
                        if let Some(read) = seen {
                            self.facts = read;
                            self.show_status()?;
                            self.show_monitor()?;
                        }
                        if let Action::Layout(layout) = action {
                            if layout != self.layout {
                                self.other = self.layout;
                            }
                            self.set_layout(layout)?;
                            self.store_settings()?;
                        }
                        if let Action::Scale(percent) = action
                            && self.set_scale(percent)?
                        {
                            self.store_settings()?;
                        }
                        if let Action::Resolution(screen, size) = action {
                            self.try_screen(screen, size)?;
                        }
                        if let Action::Setup(setup) = action {
                            self.change_setup(setup)?;
                        }
                        if let Action::Zone(zone) = action {
                            self.zone = zone;
                            self.show_status()?;
                            self.store_settings()?;
                        }
                        // A disk that became the volume takes what was decided
                        // before it along.
                        let moved = self.files.on_disk() != on_disk && self.network_decided();
                        if matches!(action, Action::Network) || moved {
                            self.store_network()?;
                        }
                        // A file command changed the volume: WolfFiles shows it.
                        if self.files.summary() != before {
                            self.files.refresh();
                            self.show_files()?;
                        }
                        let action = self.leave(action, true)?;
                        match action {
                            Action::Edit => self.edit_file(true)?,
                            Action::Show(program) => self.show_file(program, true)?,
                            Action::Open(app) => self.open_app(app)?,
                            Action::Lock => self.lock()?,
                            Action::Ask(purpose) => self.ask(purpose, self.setup.vault)?,
                            #[cfg(any(test, wolfos_desktop))]
                            Action::Seal(on) => self.helper.seal = Some(on),
                            _ => {}
                        }
                        Ok((ran, action))
        }

        /// Ask for a passphrase, in place of everything the desktop shows.
        /// The one there is stands in `record`.
        pub fn ask(&mut self, purpose: Purpose, record: Option<Record>) -> Result<(), DeskError> {
            let Some(asking) = Asking::new(purpose, record) else { return Ok(()) };
            #[cfg(any(test, wolfos_desktop))]
            let asking = {
                let mut asking = asking;
                if purpose == Purpose::Unlock {
                    asking.go_on_from(self.files.people.tries(self.files.people.now()));
                }
                asking
            };
            if self.trying.is_some() {
                self.put_screen_back()?;
            }
            self.close_view(false)?;
            self.close_launcher(true)?;
            self.close_panel(true)?;
            self.end_input()?;
            self.outline(None)?;
            (self.drag, self.helper.bar) = (None, None);
            self.router.let_go();
            self.speaker.borrow_mut().stop();
            self.helper.letters = Keymap::new(self.layout.into());
            self.helper.letters.set_caps_lock(self.caps);
            (self.helper.asking, self.helper.asked) = (Some(asking), 0);
            self.desktop.damage_all();
            self.after()
        }

        /// Before `start`: a machine that hibernated is on the disk, and only
        /// the passphrase of `record` brings it back.
        #[cfg(any(test, protected_desktop))]
        pub fn expect(&mut self, record: Record) {
            self.helper.asking = Asking::new(Purpose::Resume, Some(record));
            self.helper.letters = Keymap::new(self.layout.into());
        }

        /// The passphrase there is.
        #[cfg(wolfos_desktop)]
        pub fn passphrase(&self) -> Option<Record> {
            self.setup.vault
        }

        /// Lock the desktop, if there is a passphrase and it is not locked.
        pub fn lock(&mut self) -> Result<(), DeskError> {
            match &self.helper.asking {
                Some(asking) if asking.locks() => Ok(()),
                _ if self.setup.vault.is_none() => Ok(()),
                _ => self.ask(Purpose::Unlock, self.setup.vault),
            }
        }

        fn lock_or_say(&mut self) -> Result<(), DeskError> {
            if self.setup.vault.is_none() {
                return self.hint(b"No passphrase to lock with: `vault set` in WolfTerminal chooses one");
            }
            self.lock()
        }

        /// Whoever is here next may be somebody else: the machine started, goes
        /// to sleep, or its screen went dark.
        pub fn left_alone(&mut self) -> Result<(), DeskError> {
            if self.setup.patient { Ok(()) } else { self.lock() }
        }

        /// Somebody is to come in: on a machine that is not one person's
        /// alone always with a passphrase.
        #[cfg(any(test, wolfos_desktop))]
        fn meet(&mut self) -> Result<(), DeskError> {
            if self.comes_back() {
                return Ok(());
            }
            if core::mem::take(&mut self.files.let_in) {
                self.files.people.tried(self.files.people.now(), (0, 0));
                if self.files.files_locked() {
                    self.notify(b"Your files stay sealed: the file with their key is gone or damaged")?;
                }
                return Ok(());
            }
            if self.files.files_locked() {
                // The record beside the key, if the settings are not what they
                // were: nothing else opens the files.
                if self.setup.vault.is_none() {
                    self.setup.vault = self.files.read_key(None).map(|(_, record)| record);
                }
                self.lock()?;
            } else if !self.files.people.several() {
                self.left_alone()?;
            } else if self.setup.vault.is_none() {
                self.ask(Purpose::Set(vault::Part::Nowhere), None)?;
            } else {
                self.lock()?;
            }
            self.helper.door = self.helper.asking.is_some();
            Ok(())
        }
        #[cfg(not(any(test, wolfos_desktop)))]
        fn meet(&mut self) -> Result<(), DeskError> {
            self.left_alone()
        }

        /// Whether who is asked may be somebody else.
        pub fn at_door(&self) -> bool {
            self.helper.door && self.helper.asking.is_some() && !self.comes_back()
        }

        /// Have `person` in place of who is here, once what runs has ended.
        #[cfg(any(test, wolfos_desktop))]
        fn have(&mut self, person: usize) {
            let people = &mut self.files.people;
            if let Some(asking) = &self.helper.asking {
                people.tried(people.now(), asking.tries());
            }
            self.helper.next = Some(person);
        }

        /// Who is here now signs out.
        #[cfg(any(test, wolfos_desktop))]
        pub fn sign_out(&mut self) {
            self.have(self.files.people.now());
        }

        /// Who comes in place of this desktop, if it is to end.
        #[cfg(any(test, wolfos_desktop))]
        pub fn next(&self) -> Option<usize> {
            self.helper.next
        }

        /// Whoever typed the passphrase has their files now: the desktop
        /// begins again with them (ADR-0534).
        #[cfg(any(test, wolfos_desktop))]
        pub fn let_in(&mut self) {
            self.files.let_in = true;
            self.have(self.files.people.now());
        }

        /// Whether the files are to be sealed, or opened, if that was asked.
        #[cfg(any(test, wolfos_desktop))]
        pub fn to_seal(&mut self) -> Option<bool> {
            self.helper.seal.take()
        }

        /// The blank disk, for the next desktop.
        #[cfg(wolfos_desktop)]
        pub fn take_spare_disk(&mut self) -> Option<&'static mut dyn wolf_files::Disk> {
            self.spare.take()
        }

        /// Show the desktop again.
        pub fn unlock(&mut self) -> Result<(), DeskError> {
            if self.helper.asking.take().is_none() {
                return Ok(());
            }
            self.helper.door = false;
            #[cfg(any(test, wolfos_desktop))]
            self.files.people.tried(self.files.people.now(), (0, 0));
            self.shown = None;
            self.desktop.damage_all();
            self.show_status()?;
            self.show_signs()?;
            self.after()
        }

        /// Whether a passphrase is asked for because the screen is locked.
        #[cfg(any(test, protected_desktop))]
        pub fn locked(&self) -> bool {
            self.helper.asking.as_ref().is_some_and(Asking::locks)
        }

        /// Whether a machine that hibernated is on the disk and nobody has
        /// said yet what is to become of it: until then nothing may be
        /// written there.
        pub fn comes_back(&self) -> bool {
            self.helper.back.is_some() || self.helper.asking.as_ref().is_some_and(|asking| asking.purpose() == Purpose::Resume)
        }

        /// What was decided about it: true if it is to come back.
        #[cfg(any(test, protected_desktop))]
        pub fn decided(&self) -> Option<bool> {
            self.helper.back
        }

        /// It is gone, or could not come back: this desktop is the one.
        #[cfg(any(test, protected_desktop))]
        pub fn go_on_alone(&mut self) -> Result<(), DeskError> {
            let left = self.helper.back.take() == Some(false);
            self.unlock()?;
            self.put_windows()?;
            // Who started without that session has said no passphrase.
            // Nor is what they said for that kept for their files.
            #[cfg(any(test, wolfos_desktop))]
            let left = left || self.files.files_locked();
            if left {
                self.meet()?;
            }
            self.after()
        }

        /// Why a passphrase is asked for, if one is.
        #[cfg(any(test, wolfos_desktop))]
        pub fn asks_for(&self) -> Option<Purpose> {
            self.helper.asking.as_ref().map(Asking::purpose)
        }

        /// The passphrase to be tried, if one is.
        pub fn to_try(&self) -> Option<Work<'_>> {
            self.helper.asking.as_ref().and_then(Asking::work)
        }

        /// It could not be tried.
        #[cfg(wolfos_desktop)]
        pub fn not_tried(&mut self, why: &'static str) -> Result<(), DeskError> {
            if let Some(asking) = &mut self.helper.asking {
                asking.failed(why);
                self.desktop.damage_all();
            }
            self.after()
        }

        /// What came of trying it.
        #[inline(never)]
        pub fn tried(&mut self, made: Record) -> Result<Tried, DeskError> {
            let now = self.now * TICK_MS / 1000;
            let Some(asking) = &mut self.helper.asking else { return Ok(Tried::Wrong) };
            let (purpose, tried) = (asking.purpose(), asking.answer(made, now));
            self.desktop.damage_all();
            match tried {
                Tried::Wrong | Tried::Next | Tried::Spare => {}
                // What is on the screen stays until that machine is back.
                Tried::Open if purpose == Purpose::Resume => self.helper.back = Some(true),
                Tried::Open => self.unlock()?,
                Tried::Keep(_) | Tried::Remove => {
                    let spare = self.setup.vault.is_some_and(|record| record.spare);
                    self.setup.vault = if let Tried::Keep(record) = tried { Some(record) } else { None };
                    self.unlock()?;
                    self.store_settings()?;
                    self.hint(if self.setup.vault.is_none() { b"There is no passphrase any more" } else if spare { b"The passphrase is set, and the old recovery key is void: `vault recovery` makes one" } else { b"The passphrase is set: Wolf+L locks" })?;
                }
            }
            self.after()?;
            Ok(tried)
        }

        /// The recovery key that was asked for is on the disk: it is shown
        /// now and never again.
        #[cfg(any(test, wolfos_desktop))]
        #[inline(never)]
        pub fn show_spare(&mut self, spare: &wolfos_model::recovery_key::Spare) -> Result<(), DeskError> {
            if let Some(asking) = &mut self.helper.asking {
                asking.show(spare);
            }
            if let Some(record) = &mut self.setup.vault {
                record.spare = true;
            }
            self.store_settings()?;
            self.desktop.damage_all();
            self.after()
        }

        fn asking_key(&mut self, usage: u16, down: bool) -> Result<(), DeskError> {
            let first = self.helper.letters.key(usage, down);
            let second = self.helper.letters.pending();
            if usage == SPACE && self.gui && down {
                self.swap_layouts()?;
                return Ok(self.desktop.damage_all());
            }
            #[cfg(any(test, wolfos_desktop))]
            if down && matches!(usage, UP | DOWN | ESCAPE) && self.at_door() && self.files.people.several() {
                let people = &self.files.people;
                let next = match usage {
                    // Who should choose a passphrase does not come in without.
                    ESCAPE => (self.setup.vault.is_none() && self.helper.asking.as_ref().is_some_and(|asking| asking.stage() == vault::Stage::New && asking.count() == 0)).then_some(0),
                    _ => Some(people.beside(people.now(), usage == UP)),
                };
                if let Some(next) = next {
                    if next != people.now() && !self.helper.asking.as_ref().is_some_and(Asking::busy) {
                        self.have(next);
                    }
                    return Ok(());
                }
            }
            let now = self.now * TICK_MS / 1000;
            let door = self.setup.vault.is_none() && self.at_door();
            let Some(asking) = &mut self.helper.asking else { return Ok(()) };
            let event = match usage {
                _ if !down => vault::Event::None,
                ENTER | launcher::KEYPAD_ENTER => asking.enter(now),
                ESCAPE => asking.escape(),
                BACKSPACE => asking.back(),
                // A shortcut of the desktop, and it does nothing here.
                _ if self.gui => vault::Event::None,
                _ => {
                    let mut event = vault::Event::None;
                    for (key, mods) in first.into_iter().chain(second) {
                        let typed = encode(key, mods, false);
                        if let Ok(text) = core::str::from_utf8(typed.as_bytes())
                            && asking.write(text) != vault::Event::None
                        {
                            event = vault::Event::Changed;
                        }
                    }
                    event
                }
            };
            match event {
                vault::Event::Left if self.comes_back() => self.helper.back = Some(false),
                // From the beginning: nobody comes in without one.
                vault::Event::Left if door => return self.ask(Purpose::Set(vault::Part::Nowhere), None),
                vault::Event::Left => self.unlock()?,
                vault::Event::Changed => self.desktop.damage_all(),
                vault::Event::None => {}
            }
            Ok(())
        }

        fn on_board(&self, (x, y): (i32, i32)) -> bool {
            self.helper.boarded && self.desktop.bounds(BOARD_ID).is_ok_and(|(left, top, width, height)| {
                x >= left && y >= top && x < left + width as i32 && y < top + height as i32
            })
        }

        /// Only the keyboard on the screen takes a press.
        fn asking_press(&mut self, buttons: u8, held: &mut u8, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            let changed = *held ^ buttons;
            *held = buttons;
            if changed & 1 != 0 {
                let at = self.router.pointer();
                if buttons & 1 == 0 {
                    if self.helper.board.release() { self.show_board(true)? }
                } else if self.on_board(at) {
                    let (left, top, width, height) = self.desktop.bounds(BOARD_ID)?;
                    if let Some(key) = screen_keys::at((at.0 - left, at.1 - top), width, height) {
                        self.helper.board.press(key);
                    }
                    self.board_changed()?;
                    self.show_board(true)?;
                }
            }
            self.after()?;
            self.compose(screen)
        }

        /// Have the pause count down on the screen.
        fn count_down(&mut self) -> bool {
            let now = self.now * TICK_MS / 1000;
            let left = self.helper.asking.as_ref().map_or(0, |asking| asking.pause(now));
            let changed = left != self.helper.asked;
            if changed {
                self.helper.asked = left;
                self.desktop.damage_all();
            }
            changed
        }

        #[inline(never)]
        fn paint_asking(&self, asking: &Asking, painter: &mut Painter<'_, '_>) {
            self.paint_ground(painter);
            let board = if self.helper.boarded { self.desktop.bounds(BOARD_ID).ok() } else { None };
            if let Some(area) = self.outputs.area(self.main) {
                let time = self.minute.and_then(|minute| Civil::at(minute * 60));
                let shown = lock_screen::Shown { asking, pause: self.helper.asked, time, half: self.setup.habits.half, layout: self.layout.name(), caps: self.caps, language: self.setup.words, style: self.style(), person: self.person(), others: self.at_door() };
                let high = area.h - board.map_or(0, |board| board.3.min(area.h));
                lock_screen::paint(painter, (area.x, area.y), (area.w, high), &shown);
            }
            if let Some((x, y, width, height)) = board
                && painter.covers(x, y, width, height) != Covers::Nothing
            {
                painter.enter(x, y, width, height);
                self.paint_board((x, y), (width, height), painter);
            }
        }

        /// Whose passphrase is asked for, on a machine that is not one person's
        /// alone.
        fn person(&self) -> Option<&str> {
            #[cfg(any(test, wolfos_desktop))]
            if self.files.people.several() && !self.comes_back() {
                return Some(self.files.people.name(self.files.people.now()));
            }
            None
        }

        /// The screen reader says what is asked and what came of it, never
        /// what is typed.
        #[inline(never)]
        fn voice_asking(&mut self) {
            let Some(asking) = self.helper.asking.as_ref().filter(|_| self.setup.ease.reader) else { return };
            // The recovery key is for who sits there, and heard or not at all.
            let (title, line) = (lock_screen::title(asking), asking.key().unwrap_or_else(|| lock_screen::hint(asking)));
            let language = self.setup.ease.language;
            let mut heading = Line::<192>::new();
            if let Some(person) = self.person() {
                heading.put(person.as_bytes());
                heading.put(b", ");
            }
            heading.put(words::own(title, language).as_bytes());
            if self.person().is_some() && self.at_door() {
                heading.put(b". ");
                heading.put(words::own(lock_screen::OTHERS, language).as_bytes());
            }
            self.helper.narrator.look(Place {
                window: ASKING, title: core::str::from_utf8(heading.as_bytes()).unwrap_or(""), role: "password", kind: Kind::List,
                row: line.len() << 8 | usize::from(asking.busy()), col: 0, line: words::own(line, self.setup.ease.language), under: "",
            });
            self.voice();
        }

        /// Whether WolfFiles, an editor or a program takes text now: the
        /// window an input method writes in.
        fn writes_to(&self) -> Option<u32> {
            self.focused().filter(|&id| match id {
                TERMINAL_ID | EDITOR_ID => true,
                FILES_ID => self.files.asking(),
                VIEW_ID => self.helper.view.is_some_and(|view| view.naming.is_some()),
                _ => program(id).is_some(),
            })
        }

        /// Left GUI+Space: the other layout, and back again.
        fn swap_layouts(&mut self) -> Result<(), DeskError> {
            let layout = core::mem::replace(&mut self.other, self.layout);
            self.set_layout(layout)?;
            self.store_settings()
        }

        /// A key for the input method of the layout, if it has one. Whether
        /// it was used there, and the window is not to hear it.
        fn input_key(&mut self, usage: u16, down: bool) -> Result<bool, DeskError> {
            let Some((key, mods)) = self.input.keys.key(usage, down) else { return Ok(false) };
            if self.layout.method().is_none() || self.writes_to().is_none() {
                return Ok(false);
            }
            let stroke = match key {
                _ if mods.ctrl || mods.alt => Stroke::Other,
                Key::Char(' ') => Stroke::Space,
                Key::Char(ch) => Stroke::Char(ch),
                Key::Enter => Stroke::Enter,
                Key::Escape => Stroke::Escape,
                Key::Backspace => Stroke::Backspace,
                Key::Up => Stroke::Up,
                Key::Down => Stroke::Down,
                Key::PageUp => Stroke::PageUp,
                Key::PageDown => Stroke::PageDown,
                _ => Stroke::Other,
            };
            Ok(self.input_stroke(stroke)? == Taken::Yes)
        }

        #[inline(never)]
        fn input_stroke(&mut self, stroke: Stroke) -> Result<Taken, DeskError> {
            let target = self.writes_to();
            let mut text = input_method::Text::EMPTY;
            let mut lists = Lists { words: self.input.words, reader: self.reader };
            let taken = self.input.method.key(&mut lists, stroke, &mut text);
            self.input.target = target.filter(|_| self.input.method.writing());
            if let Some(target) = target {
                self.type_text(target, &text)?;
            }
            self.show_input()?;
            Ok(taken)
        }

        /// Finish what is being written, for the window it was written in.
        #[inline(never)]
        fn end_input(&mut self) -> Result<(), DeskError> {
            let Some(target) = self.input.target.take() else { return Ok(()) };
            let mut text = input_method::Text::EMPTY;
            let mut lists = Lists { words: self.input.words, reader: self.reader };
            self.input.method.finish(&mut lists, &mut text);
            self.type_text(target, &text)?;
            self.show_input()
        }

        /// Text for a window, as if its characters were typed.
        fn type_text(&mut self, target: u32, text: &input_method::Text) -> Result<(), DeskError> {
            // A few characters at a time, as a shell's answer has room for.
            for part in text.chars().chunks(12) {
                let mut bytes = [0u8; 48];
                let mut n = 0;
                for ch in part {
                    n += ch.encode_utf8(&mut bytes[n..]).len();
                }
                let bytes = &bytes[..n];
                match target {
                    TERMINAL_ID => {
                        self.terminal_input(Some(bytes), Facts::default)?;
                    }
                    EDITOR_ID => {
                        self.editor.input(bytes);
                        self.show_editor()?;
                    }
                    FILES_ID if self.files.asking() => {
                        self.files.key(0, true, bytes);
                        self.show_files()?;
                    }
                    VIEW_ID => self.view_key(0, bytes)?,
                    _ => {
                        if let Some(slot) = program(target) {
                            for ch in part {
                                self.windows.push(slot, app_windows::Event::key(0, true, 0, ch.encode_utf8(&mut [0; 4]).as_bytes()));
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        /// The input method's window: the text being written and the page of
        /// choices the selected one is on, below the cursor of the window it
        /// is for.
        fn show_input(&mut self) -> Result<(), DeskError> {
            let Some(target) = self.input.target else {
                return Ok(self.desktop.set_hidden(INPUT_ID, true)?);
            };
            let Input { method, words, window, .. } = &mut *self.input;
            let (count, selected) = method.choices();
            let first = selected - selected % input_method::PAGE;
            let rows = count.saturating_sub(first).min(input_method::PAGE);
            let mut line = Line::<{ 5 * INPUT_COLS }>::new();
            let put = |line: &mut Line<{ 5 * INPUT_COLS }>, text: input_method::Text| {
                let mut room = INPUT_COLS - 14;
                for &ch in text.chars() {
                    let cells = wolfos_model::unicode_text::width(ch);
                    if cells > room {
                        line.put("…".as_bytes());
                        break;
                    }
                    room -= cells;
                    line.put(ch.encode_utf8(&mut [0; 4]).as_bytes());
                }
            };
            window.resize(&mut self.desktop, INPUT_COLS, 1 + rows)?;
            line.put(b"\x1b[?25l\x1b[H\x1b[2J \x1b[4m");
            put(&mut line, method.shown());
            line.put(b"\x1b[m");
            if count > 0 {
                line.put(b"  \x1b[90m");
                line.number(selected as u64 + 1);
                line.put(b"/");
                line.number(count as u64);
                line.put(b"\x1b[m");
            }
            window.write(&mut self.desktop, line.as_bytes())?;
            for row in 0..rows {
                let mut line = Line::<{ 5 * INPUT_COLS }>::new();
                line.put(if first + row == selected { b"\r\n\x1b[7m " } else { b"\r\n " });
                line.number(row as u64 + 1);
                line.put(b" ");
                put(&mut line, method.choice(words, first + row));
                line.put(b" \x1b[m");
                window.write(&mut self.desktop, line.as_bytes())?;
            }
            // As large as the text it is for, if there is room for that.
            let on = self.home(app_of(target).unwrap_or(TERMINAL_ID))?;
            let (wx, wy, ww, wh) = self.work(on);
            let size = |percent: u16| {
                let (cw, ch) = super::cell(percent);
                (INPUT_COLS as i32 * cw as i32 + 2 * INPUT_MARGIN, (1 + rows) as i32 * ch as i32 + 2 * INPUT_MARGIN)
            };
            let zoom = LETTERS.into_iter().filter(|&percent| percent != 0 && percent <= self.text_size().max(INPUT_ZOOM))
                .rfind(|&percent| size(percent).0 <= ww as i32 && size(percent).1 * 2 <= wh as i32).unwrap_or(100);
            self.input.window.set_zoom(&mut self.desktop, zoom)?;
            let (w0, h0) = size(zoom);
            let (x, y, _, height) = self.desktop.bounds(target)?;
            let cursor = match target {
                TERMINAL_ID => self.term.cursor_at(),
                EDITOR_ID => self.editor_window.cursor_at(),
                FILES_ID => self.files_window.cursor_at(),
                // A program's cursor is its own: its window's last row.
                _ => Rect { x: 0, y: (height / CELL_H as u32).saturating_sub(1) * CELL_H as u32, width: CELL_W as u32, height: CELL_H as u32 },
            };
            let (left, top, ch) = (x + cursor.x as i32, y + cursor.y as i32, cursor.height);
            self.desktop.resize_painted(INPUT_ID, w0 as u32, h0 as u32)?;
            self.desktop.changed(INPUT_ID, Rect { x: 0, y: 0, width: w0 as u32, height: h0 as u32 })?;
            // Below the line, or above it where there is no room below.
            let below = top + ch as i32 + 2;
            let last = (wy + wh as i32 - h0).max(wy);
            let at = if below > last { top - h0 - 2 } else { below };
            self.desktop.move_to(INPUT_ID, left.clamp(wx, (wx + ww as i32 - w0).max(wx)), at.clamp(wy, last))?;
            self.desktop.set_hidden(INPUT_ID, false)?;
            self.desktop.raise_all(&[INPUT_ID])?;
            Ok(())
        }

        /// Use `layout` in every window, the status bar and WolfSettings.
        fn set_layout(&mut self, layout: KeyLayout) -> Result<(), DeskError> {
            self.end_input()?;
            self.layout = layout;
            self.input.method.set_method(layout.method());
            let keys = Layout::from(layout);
            self.input.keys.set_layout(keys);
            self.term.keymap().set_layout(keys);
            self.monitor.keymap().set_layout(keys);
            self.settings_window.keymap().set_layout(keys);
            self.files_window.keymap().set_layout(keys);
            self.editor_window.keymap().set_layout(keys);
            self.program_keys.set_layout(keys);
            self.helper.letters.set_layout(keys);
            self.show_status()?;
            self.show_settings()
        }

        /// Caps Lock is the same in every window.
        fn lock_caps(&mut self, on: bool) {
            self.caps = on;
            self.input.keys.set_caps_lock(on);
            self.term.keymap().set_caps_lock(on);
            self.monitor.keymap().set_caps_lock(on);
            self.settings_window.keymap().set_caps_lock(on);
            self.files_window.keymap().set_caps_lock(on);
            self.editor_window.keymap().set_caps_lock(on);
            self.program_keys.set_caps_lock(on);
            self.helper.letters.set_caps_lock(on);
            if self.helper.asking.is_some() {
                self.desktop.damage_all();
            }
        }

        /// Alt-Tab: focus and raise the shown application after the
        /// focused one, with Shift the one before it.
        fn switch(&mut self, back: bool) -> Result<(), DeskError> {
            let current = self.focused().and_then(app_of);
            let start = current.map_or(APPS.len() - 1, slot);
            let next = (1..=APPS.len())
                .map(|step| APPS[(start + if back { APPS.len() - step } else { step }) % APPS.len()])
                .find(|&app| matches!(self.state(app), State::Open | State::Focused));
            let Some(next) = next else {
                return Ok(());
            };
            self.focus_app(next)
        }

        /// A modifier went up. The window that saw it go down may have lost
        /// the focus since, to a key or to the mouse, so every one hears it:
        /// in none does it stay held.
        fn let_go(&mut self, modifier: u16) {
            let up = |id| Delivery::Key { id, code: u32::from(modifier), down: false };
            let _ = self.term.deliver(up(TERMINAL_ID));
            let _ = self.monitor.deliver(up(MONITOR_ID));
            let _ = self.settings_window.deliver(up(SETTINGS_ID));
            let _ = self.files_window.deliver(up(FILES_ID));
            let _ = self.editor_window.deliver(up(EDITOR_ID));
            let _ = self.helper.launcher_window.deliver(up(LAUNCHER_ID));
            let _ = self.program_keys.key(modifier, false);
        }

        fn focus_app(&mut self, app: u32) -> Result<(), DeskError> {
            self.desktop.give_keys(app)?;
            self.raise(app)
        }

        /// The same by its button or its name: windows that share the screen with
        /// it come along, and nothing is left over half of what was arranged.
        #[inline(never)]
        fn focus_group(&mut self, app: u32) -> Result<(), DeskError> {
            if let Some((zone, _)) = self.snapped(app) {
                let on = self.home(app)?;
                // The uppermost in each part, and below it what is under that.
                let (mut group, mut count) = ([(0, zone); 3], 0);
                let mut order = [0; WINDOWS];
                let mut stood = 0;
                for id in self.desktop.order() {
                    order[stood] = id;
                    stood += 1;
                }
                for other in order[..stood].iter().rev().copied().filter(|id| APPS.contains(id) && *id != app) {
                    let Some((part, _)) = self.snapped(other) else { continue };
                    let free = part.beside(zone) && group[..count].iter().all(|(_, taken)| part.beside(*taken));
                    if count < group.len() && free && self.state(other) == State::Open && self.home(other)? == on {
                        group[count] = (other, part);
                        count += 1;
                    }
                }
                for (other, _) in group[..count].iter().rev() {
                    self.raise(*other)?;
                }
            }
            self.focus_app(app)
        }

        /// Bring an application to the top with its frame right below it;
        /// the taskbar stays above every window.
        fn raise(&mut self, app: u32) -> Result<(), DeskError> {
            self.desktop.raise_all(&[app + FRAME, app])?;
            self.raise_bars()
        }

        /// What stays above every window.
        fn raise_bars(&mut self) -> Result<(), DeskError> {
            if self.setup.ease.reader {
                self.desktop.raise_all(&[CAPTION_ID])?;
            }
            if self.helper.boarded {
                self.desktop.raise_all(&[BOARD_ID])?;
            }
            self.desktop.raise_all(&[TASKBAR_ID])?;
            // Nothing of a program's may lie over a question about one.
            if self.helper.shown_question.is_some() {
                self.desktop.raise_all(&[QUESTION_ID])?;
            }
            Ok(())
        }

        /// A real keyboard was used: the one on the screen that came by
        /// itself is not needed.
        #[cfg(any(test, wolfos_desktop))]
        pub fn real_key(&mut self) -> Result<(), DeskError> {
            self.helper.board.typed(self.now);
            self.board_changed()
        }

        /// A finger went down on the screen, and the pointer with it. Where
        /// text is written the keyboard on the screen comes.
        #[cfg(any(test, protected_desktop))]
        pub fn finger(&mut self, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            let (x, y) = self.router.pointer();
            let writes = match self.focused() {
                Some(FILES_ID) => self.files.asking(),
                Some(id) => id == TERMINAL_ID || id == EDITOR_ID || program(id).is_some(),
                None => false,
            };
            let writes = writes && self.drag.is_none() && self.desktop.hit(x, y) == self.focused();
            if writes || self.helper.asking.is_some() && !self.on_board((x, y)) {
                self.helper.board.touched(self.now);
                self.board_changed()?;
            }
            self.compose(screen)
        }

        /// Lay the desktop out anew if the keyboard on the screen came or
        /// went. The pointer stays where the finger is.
        fn board_changed(&mut self) -> Result<(), DeskError> {
            self.lay_out()
        }

        /// The next key the keyboard on the screen typed.
        pub fn take_typed(&mut self) -> Option<(u16, bool)> {
            self.helper.board.take()
        }

        /// The keyboard on the screen shows other letters or a key that is
        /// down now.
        fn show_board(&mut self, pressed: bool) -> Result<(), DeskError> {
            let keyed = Keyed { held: (self.shift, self.altgr, self.caps), layout: self.layout };
            if self.helper.boarded && (pressed || keyed != self.helper.keyed) {
                let (_, _, width, height) = self.desktop.bounds(BOARD_ID)?;
                self.desktop.changed(BOARD_ID, Rect { x: 0, y: 0, width, height })?;
            }
            self.helper.keyed = keyed;
            Ok(())
        }

        /// Draw the keyboard on the screen in its window at (`left`, `top`).
        #[inline(never)]
        fn paint_board(&self, (left, top): (i32, i32), (width, height): (u32, u32), painter: &mut Painter<'_, '_>) {
            let style = self.style();
            let (ground, line) = taskbar::ground(style);
            painter.fill(0, 0, width, height, ground);
            painter.fill(0, 0, width, 1, line);
            let layout = Layout::from(self.layout);
            for key in screen_keys::keys(width, height) {
                if painter.covers(left + key.x, top + key.y, key.width, key.height) == Covers::Nothing {
                    continue;
                }
                let (down, stays) = self.helper.board.down(key.usage);
                let state = if down || key.usage == CAPS_LOCK && self.caps { State::Focused } else { State::Open };
                let (fill, ink) = taskbar::look(state, style);
                painter.start_at(left + key.x, top + key.y);
                painter.zoom(100);
                painter.round(0, 0, key.width, key.height, style.inner(), fill);
                if style.strong() || stays {
                    painter.round_edge(0, 0, key.width, key.height, style.inner(), if stays { ink } else { line });
                }
                let word: &[u8] = match key.usage {
                    screen_keys::HIDE => b"Hide",
                    0x28 => b"Enter",
                    0x29 => b"Esc",
                    0x2a => b"Back",
                    0x2b => b"Tab",
                    CAPS_LOCK => b"Caps",
                    0x4c => b"Del",
                    LEFT_CTRL => b"Ctrl",
                    LEFT_SHIFT => b"Shift",
                    LEFT_ALT => b"Alt",
                    0xe3 => b"Wolf",
                    RIGHT_ALT => b"AltGr",
                    _ => b"",
                };
                let mut chars = [None; 2];
                let mut large = 100;
                if word.is_empty() {
                    chars = match key.usage {
                        LEFT => [Some('\u{2190}'), None],
                        RIGHT => [Some('\u{2192}'), None],
                        UP => [Some('\u{2191}'), None],
                        DOWN => [Some('\u{2193}'), None],
                        SPACE => [None; 2],
                        usage => Keymap::label(layout, usage, self.helper.keyed.held),
                    };
                    large = 200;
                }
                let count = word.len() + chars.iter().flatten().count();
                let (w, h) = (CELL_W as u32 * count as u32 * large / 100, CELL_H as u32 * large / 100);
                let (x, y) = ((key.width.saturating_sub(w) / 2) as i32, (key.height.saturating_sub(h) / 2) as i32);
                painter.start_at(left + key.x + x, top + key.y + y);
                painter.zoom(large as u16);
                for (n, ch) in word.iter().map(|&b| char::from(b)).chain(chars.into_iter().flatten()).enumerate() {
                    paint_char(painter, (n * CELL_W) as i32, ch, (ink, fill));
                }
            }
        }

        /// Hide an application's windows and pass the focus to the
        /// topmost application still shown.
        fn hide(&mut self, app: u32) -> Result<(), DeskError> {
            let had_focus = self.focused() == Some(app);
            self.helper.spaces.minimise(slot(app), true);
            self.desktop.set_hidden(app, true)?;
            self.desktop.set_hidden(app + FRAME, true)?;
            if had_focus && let Some(top) = self.topmost() {
                self.focus_app(top)?;
            }
            Ok(())
        }

        /// The application above all others that are shown.
        fn topmost(&self) -> Option<u32> {
            self.desktop.order().filter(|&id| APPS.contains(&id)).filter(|&id| self.desktop.hidden(id) == Ok(false)).last()
        }

        /// The same on this screen, if screens have desktops of their own.
        fn topmost_on(&self, screen: u8) -> Option<u32> {
            let shown = self.desktop.order().filter(|&id| APPS.contains(&id) && self.desktop.hidden(id) == Ok(false));
            shown.filter(|&app| !self.setup.apart || self.home(app).is_ok_and(|on| on == screen)).last()
        }

        /// Show desktop `to`, on `screen` if each has its own: its windows as
        /// they were left, and the keyboard where it was.
        #[inline(never)]
        fn go_to_space(&mut self, screen: u8, to: u8) -> Result<(), DeskError> {
            self.drag = None;
            self.close_view(true)?;
            self.close_launcher(true)?;
            let focused = self.focused().and_then(app_of).map(slot);
            let before = self.helper.spaces.now(screen);
            let last = self.helper.spaces.go(screen, to, focused);
            self.helper.screen = Some(screen);
            for app in APPS {
                self.seen_or_not(app)?;
            }
            match last.map(|at| APPS[at]).or_else(|| self.topmost_on(screen)) {
                Some(app) => self.focus_app(app)?,
                None => self.desktop.unfocus(),
            }
            let now = self.helper.spaces.now(screen);
            if now != before {
                self.end_glide()?;
                self.slide_in(screen, now > before);
            }
            let mut line = Line::<80>::new();
            line.put(b"desktop ");
            line.number(u64::from(now) + 1);
            line.put(b" of ");
            line.number(self.helper.spaces.count().into());
            if !self.helper.spaces.name(now).is_empty() {
                line.put(b": ");
                line.put(self.helper.spaces.name(now).as_bytes());
            }
            if self.setup.apart {
                line.put(b", screen ");
                line.number(u64::from(screen) + 1);
            }
            self.hint(line.as_bytes())
        }

        /// Left GUI and Ctrl with an arrow or a number: go to a desktop, with
        /// Shift the window that has the keyboard along.
        fn space_key(&mut self, usage: u16) -> Result<(), DeskError> {
            let on = self.in_use();
            let to = match usage {
                LEFT | RIGHT => self.helper.spaces.beside(on, usage == RIGHT),
                _ => Some((usage - DIGIT_1) as u8),
            };
            let Some(to) = to else { return Ok(()) };
            let app = self.focused().and_then(app_of).filter(|_| self.shift);
            if let Some(app) = app {
                self.helper.spaces.send(slot(app), to);
            }
            self.go_to_space(on, to)?;
            app.map_or(Ok(()), |app| self.focus_app(app))
        }

        /// Whether this is the digit of a desktop there is.
        fn space_digit(&self, usage: u16) -> bool {
            (DIGIT_1..DIGIT_1 + u16::from(self.helper.spaces.count())).contains(&usage)
        }

        /// Have every window counted on the screen it stands on.
        #[inline(never)]
        fn settle_spaces(&mut self) -> Result<(), DeskError> {
            let apart = self.setup.apart && (0..SCREENS as u8).all(|n| self.outputs.area(n).is_some());
            if self.helper.spaces.set_apart(apart, self.main) {
                for app in APPS {
                    self.seen_or_not(app)?;
                }
            }
            for app in APPS {
                let at = slot(app);
                if self.running[at] && !self.helper.spaces.away(at) {
                    self.helper.spaces.stands(at, self.home(app)?);
                }
            }
            if self.focused().and_then(app_of).is_some() {
                self.helper.screen = None;
            }
            Ok(())
        }

        fn show(&mut self, app: u32) -> Result<(), DeskError> {
            self.helper.spaces.minimise(slot(app), false);
            if self.helper.spaces.away(slot(app)) {
                self.go_to_space(self.home(app)?, self.helper.spaces.of(slot(app)))?;
            }
            self.desktop.set_hidden(app + FRAME, false)?;
            self.desktop.set_hidden(app, false)?;
            if app == MONITOR_ID {
                self.show_monitor()?;
            }
            self.focus_app(app)
        }

        /// Close an application: its windows are hidden and its state is
        /// dropped, so it starts afresh when launched again.
        fn close(&mut self, app: u32) -> Result<(), DeskError> {
            self.hide(app)?;
            self.running[slot(app)] = false;
            match app {
                TERMINAL_ID => {
                    // The programs there are stay the same.
                    let programs = self.shell.programs();
                    // One tab is there when it is opened again.
                    if self.tab != 0 {
                        self.exchange(0);
                    }
                    (self.tab_count, self.pair) = (1, None);
                    self.set_sides();
                    self.shell = Shell::new();
                    self.shell.set_programs(programs);
                    // Launched again, it comes back at its first size.
                    if let Some(restore) = self.restore[0].take() {
                        self.place(TERMINAL_ID, restore.x, restore.y)?;
                    }
                    self.first_size(TERMINAL_ID)?;
                    self.term.write(&mut self.desktop, b"\x1b[2J\x1b[H")?;
                }
                SETTINGS_ID => {
                    self.settings = Settings::new();
                    self.show_settings()?;
                }
                FILES_ID => {
                    if let Some(restore) = self.restore[2].take() {
                        self.place(FILES_ID, restore.x, restore.y)?;
                    }
                    let on = self.home(FILES_ID)?;
                    if self.even {
                        self.first_size(FILES_ID)?;
                    } else {
                        self.resize_app(FILES_ID, on, FILES_COLS, FILES_ROWS)?;
                    }
                    self.files.home();
                    self.show_files()?;
                }
                EDITOR_ID => {
                    if let Some(restore) = self.restore[1].take() {
                        self.place(EDITOR_ID, restore.x, restore.y)?;
                    }
                    self.first_size(EDITOR_ID)?;
                    self.editor.clear();
                    self.saving = None;
                    self.show_editor()?;
                }
                _ => {}
            }
            Ok(())
        }

        /// The title bar's close button. WolfEditor with unsaved changes
        /// asks first, as Escape does: a second press closes.
        fn close_button(&mut self, app: u32) -> Result<(), DeskError> {
            // A program decides for itself: it hears the request and may
            // destroy its window, ask first or ignore it.
            if let Some(slot) = program(app) {
                self.windows.push(slot, app_windows::Event::close());
                return Ok(());
            }
            if app != EDITOR_ID {
                return self.close(app);
            }
            match self.editor.input(b"\x1b") {
                wolf_editor::Request::Close => self.close(app),
                _ => {
                    self.focus_app(app)?;
                    self.show_editor()
                }
            }
        }

        /// Open the file WolfFiles chose (or the shell's `edit` named) in
        /// WolfEditor, read through WolfFS; a name with no file yet opens
        /// empty, and saving creates it. With unsaved changes in WolfEditor,
        /// it stays as it is and says so.
        fn edit_file(&mut self, from_shell: bool) -> Result<(), DeskError> {
            let running = self.running[slot(EDITOR_ID)];
            let path = if from_shell { Some(self.shell.edit_path()) } else { self.files.edit_path() };
            if running && self.editor.dirty() {
                self.editor.busy();
            } else if let Some(path) = path {
                let mut held = [0u8; wolf_files::PATH_BYTES];
                let n = path.len().min(held.len());
                held[..n].copy_from_slice(&path.as_bytes()[..n]);
                let path = core::str::from_utf8(&held[..n]).unwrap_or("");
                self.saving = None;
                if self.files.exists(path) {
                    let files = &mut *self.files;
                    self.editor.load(path, |buf| files.read_file(path, buf).ok());
                } else {
                    self.editor.clear();
                    self.editor.set_path(path);
                }
            }
            if !running {
                self.running[slot(EDITOR_ID)] = true;
                self.helper.spaces.open(slot(EDITOR_ID), self.home(EDITOR_ID)?);
            }
            self.show_editor()?;
            self.show(EDITOR_ID)
        }

        /// Ctrl+S in WolfEditor: write the whole text to its file in one
        /// WolfFS transaction. A text with no file yet goes to the first
        /// free `untitled` name at the volume's root.
        fn save_editor(&mut self) -> Result<(), DeskError> {
            if self.editor.path().is_empty() {
                let mut name = [0u8; 24];
                let free = (1..100u32).find_map(|n| {
                    let len = untitled(n, &mut name);
                    let path = core::str::from_utf8(&name[..len]).ok()?;
                    (!self.files.exists(path)).then_some(len)
                });
                match free {
                    Some(len) => {
                        let path = core::str::from_utf8(&name[..len]).unwrap_or("");
                        self.editor.set_path(path);
                    }
                    None => {
                        self.editor.unnamed();
                        return self.show_editor();
                    }
                }
            }
            let (editor, files) = (&mut *self.editor, &mut *self.files);
            match files.write_file(editor.path(), editor.text()) {
                Ok(()) => {
                    let progress = files.progress();
                    self.saving = progress.waits().then_some(progress.given);
                    if self.saving.is_some() {
                        editor.saving();
                    } else {
                        editor.saved();
                    }
                    self.saves = (self.saves.0 + 1, self.editor.text().len());
                    self.show_files()?;
                    // The settings file, edited by hand: use what it says.
                    if self.editor.path() == wolf_settings::FILE {
                        self.apply_stored()?;
                    }
                    if self.editor.path() == net_policy::FILE {
                        self.apply_network();
                    }
                }
                Err(_) => editor.save_failed(),
            }
            self.show_editor()
        }

        /// Launch a closed application, or bring back a hidden one.
        fn launch(&mut self, app: u32) -> Result<(), DeskError> {
            if !self.running[slot(app)] {
                self.running[slot(app)] = true;
                self.helper.spaces.open(slot(app), self.home(app)?);
                match app {
                    TERMINAL_ID => {
                        let reply = self.shell.start();
                        self.term.write(&mut self.desktop, reply.as_bytes())?;
                    }
                    MONITOR_ID => self.show_monitor()?,
                    FILES_ID => self.show_files()?,
                    EDITOR_ID => self.show_editor()?,
                    // A program window opens only when a program asks.
                    _ if program(app).is_some() => return Ok(()),
                    _ => self.show_settings()?,
                }
            }
            self.show(app)
        }

        /// A taskbar button: launch or bring back, focus, or minimise the
        /// application that has the focus.
        fn activate(&mut self, app: u32) -> Result<(), DeskError> {
            match self.state(app) {
                State::Closed | State::Minimized | State::Away => self.launch(app),
                State::Open => self.focus_group(app),
                State::Focused => self.hide(app),
            }
        }

        /// Move an application's frame to (`x`, `y`) and its content with it.
        fn place(&mut self, app: u32, x: i32, y: i32) -> Result<(), DeskError> {
            let clamp = |v: i32| v.clamp(-MAX_OFFSET, MAX_OFFSET - OFFSET.1);
            let (x, y) = (clamp(x), clamp(y));
            let (fx, fy, ..) = self.desktop.bounds(app + FRAME)?;
            let (cx, cy, ..) = self.desktop.bounds(app)?;
            if (cx, cy) == (fx + OFFSET.0, fy + OFFSET.1) {
                self.desktop.slide(app + FRAME, &[app], (x - fx, y - fy))?;
            } else {
                self.desktop.move_to(app + FRAME, x, y)?;
                self.desktop.move_to(app, x + OFFSET.0, y + OFFSET.1)?;
            }
            Ok(())
        }

        /// Whether the launcher's menu is open.
        pub fn launcher_open(&self) -> bool {
            self.menu_open() && !self.helper.menu.is_about()
        }

        /// Whether that is, or a menu about something.
        fn menu_open(&self) -> bool {
            self.launched_from.is_some()
        }

        /// What a launcher entry chosen with the pointer asked for: the
        /// command's name and the kernel's action. Taken once.
        pub fn take_action(&mut self) -> (Option<&'static str>, Action) {
            core::mem::replace(&mut self.pending, (None, Action::None))
        }

        /// Open the launcher on its first entry, above everything, with
        /// the keyboard, remembering where the keyboard was.
        /// Open the panel, or close it (ADR-0499).
        #[inline(never)]
        fn toggle_panel(&mut self) -> Result<(), DeskError> {
            if self.helper.panel_from.is_some() {
                return self.close_panel(true);
            }
            self.close_view(true)?;
            self.close_launcher(true)?;
            self.helper.bar = None;
            self.helper.panel_from = Some(self.focused());
            self.helper.notices.open();
            self.show_panel()?;
            self.desktop.set_hidden(PANEL_ID, false)?;
            Ok(self.desktop.front(PANEL_ID)?)
        }

        fn close_panel(&mut self, refocus: bool) -> Result<(), DeskError> {
            let Some(from) = self.helper.panel_from.take() else { return Ok(()) };
            self.helper.notices.seen();
            self.desktop.set_hidden(PANEL_ID, true)?;
            if refocus {
                let back = from.filter(|&id| self.desktop.hidden(id) == Ok(false));
                if let Some(id) = back.or_else(|| self.topmost()) {
                    self.desktop.front(id)?;
                }
            }
            self.show_signs()
        }

        #[inline(never)]
        fn panel_key(&mut self, usage: u16) -> Result<(), DeskError> {
            match self.helper.notices.key(usage) {
                notices::Did::Nothing => Ok(()),
                notices::Did::Close => self.close_panel(true),
                notices::Did::Setting(n) => {
                    let change = self.settings.quick_key(n, usage, self.speed, self.audio, self.setup.ease);
                    self.settings_change(change)?;
                    self.show_panel()
                }
                notices::Did::Moved | notices::Did::Changed => self.show_panel(),
            }
        }

        /// A press at `y` units below the panel's top: a quick setting
        /// changes, with the secondary button the other way, which also
        /// takes a notice off the list.
        #[inline(never)]
        fn panel_press(&mut self, y: i32, back: bool) -> Result<(), DeskError> {
            let row = (y - INPUT_MARGIN).max(0) as usize / self.helper.panel.cell().1 as usize;
            let count = wolf_settings::QUICK.len();
            let wanted = match row {
                _ if (1..=count).contains(&row) => row - 1,
                _ if row + 1 == PANEL_FIRST => count,
                _ if (PANEL_FIRST..PANEL_FIRST + PANEL_NOTICES).contains(&row) => {
                    count + 1 + self.helper.notices.first(PANEL_NOTICES) + row - PANEL_FIRST
                }
                _ => return Ok(()),
            };
            if !self.helper.notices.choose(wanted) {
                return Ok(());
            }
            match (wanted, back) {
                (_, false) if wanted <= count => self.panel_key(if wanted == count { ENTER } else { RIGHT }),
                (_, true) if wanted < count => self.panel_key(LEFT),
                (_, true) if wanted > count => self.panel_key(DELETE),
                _ => self.show_panel(),
            }
        }

        /// Write the panel anew, if it is open, and the signs.
        #[inline(never)]
        fn show_panel(&mut self) -> Result<(), DeskError> {
            self.show_signs()?;
            if self.helper.panel_from.is_none() {
                return Ok(());
            }
            let (names, screens) = ((self.layout.name().as_bytes(), self.other.name().as_bytes()), self.infos());
            let Helper { notices, panel, .. } = &mut *self.helper;
            let own = self.setup.words;
            let mut out = |bytes: &[u8]| words::say(bytes, own, &mut |part| panel.term.feed(part));
            out(b"\x1b[?25l\x1b[H\x1b[2J \x1b[1m");
            out(b"Quick settings");
            out(b"\x1b[m\r\n");
            for n in 0..wolf_settings::QUICK.len() {
                self.settings.quick(n, notices.setting() == Some(n), names, self.speed, self.audio, self.setup, screens, &mut out);
            }
            out(b" \x1b[1mNotices");
            out(b"\x1b[m");
            if notices.list().is_empty() {
                out(b"\r\n   There are none");
            } else {
                let mut line = Line::<24>::new();
                line.put(b"  ");
                line.number(notices.list().len() as u64);
                if notices.unseen() > 0 {
                    line.say(b", new: ", own);
                    line.number(notices.unseen() as u64);
                }
                out(line.as_bytes());
                out(if notices.clearing() { b"\r\n \x1b[7m> " } else { b"\r\n   " });
                out(b"Clear all");
                out(b" \x1b[m");
            }
            let first = notices.first(PANEL_NOTICES);
            for (n, notice) in notices.list().iter().enumerate().skip(first).take(PANEL_NOTICES) {
                let chosen = notices.notice() == Some(n);
                out(if chosen { b"\r\n \x1b[7m> " } else { b"\r\n   " });
                let mut line = Line::<12>::new();
                if let Some(at) = notice.minute.and_then(|minute| Civil::at(minute * 60)) {
                    let (text, len) = at.clock(self.setup.habits.half);
                    line.put(&text[..len]);
                    line.put(b" ");
                }
                if notice.times > 1 {
                    line.number(notice.times.min(999).into());
                    line.put(b"x ");
                }
                out(line.as_bytes());
                out(cells(notice.text(), PANEL_COLS - 5 - line.as_bytes().len()).as_bytes());
                if chosen {
                    out(b" \x1b[m");
                }
            }
            if let Some(notice) = notices.notice().map(|n| &notices.list()[n]) {
                let mut line = Line::<12>::new();
                line.put(b"\x1b[");
                line.number((PANEL_FIRST + PANEL_NOTICES + 1) as u64);
                line.put(b";1H");
                out(line.as_bytes());
                // One row less a letter: a wide one may not end a row.
                out(cells(notice.text(), PANEL_WHOLE * (PANEL_COLS - 1)).as_bytes());
            }
            panel.redraw(&mut self.desktop)?;
            // Its rows are not at the window's corner.
            let (_, _, width, height) = self.desktop.bounds(PANEL_ID)?;
            Ok(self.desktop.changed(PANEL_ID, Rect { x: 0, y: 0, width, height })?)
        }

        /// The status bar's signs, drawn again if one changed.
        fn show_signs(&mut self) -> Result<(), DeskError> {
            let net = self.settings.net;
            let signs = taskbar::Signs {
                notices: self.helper.notices.unseen(),
                quiet: self.setup.quiet,
                network: (net.state != NetNow::NoDevice).then_some(net.state == NetNow::Connected && !net.off),
                sound: self.speaker.borrow().heard.then_some(!self.audio.muted() && self.audio.volume() > 0),
                battery: self.charge.map(|(percent, flow)| (percent, flow == Flow::Charging)),
            };
            if signs != self.helper.signs {
                self.helper.signs = signs;
                let (_, _, width, height) = self.desktop.bounds(STATUS_ID)?;
                self.desktop.changed(STATUS_ID, Rect { x: 0, y: 0, width, height })?;
            }
            Ok(())
        }

        /// The keys, each with what it does: chosen, it is done.
        #[inline(never)]
        fn show_keys(&mut self) -> Result<(), DeskError> {
            let app = self.topmost().unwrap_or(TERMINAL_ID);
            let keys = [
                ("GUI+1..5  applications", Do::Go(TERMINAL_ID)),
                ("Alt+Tab  another window", Do::Next),
                ("GUI+Tab  all windows", Do::View),
                ("GUI+Left  half the screen", Do::Side(app, Way::Left)),
                ("GUI+Up  the whole screen", Do::Side(app, Way::Up)),
                ("GUI+Ctrl+Right  desktop", Do::Beside),
                ("GUI+N  notices and more", Do::Panel),
                ("GUI+T  the taskbar", Do::Bar),
                ("GUI and +  larger", Do::Larger),
                ("GUI+V  what was copied", Do::Clips),
                ("GUI+L  lock the screen", Do::Lock),
            ];
            self.close_view(true)?;
            self.close_launcher(true)?;
            let (_, _, wide, high) = self.work(self.main);
            self.helper.acts = [Do::View; launcher::ACTS];
            self.helper.acts[..keys.len()].copy_from_slice(&keys.map(|key| key.1));
            // Those that have another letter now are called by that.
            let mut labels = keys.map(|key| key.0);
            let mut named = [const { None }; launcher::ACTS];
            for (label, named) in labels.iter_mut().zip(&mut named) {
                if let Some((own, _)) = label.strip_prefix("GUI+").and_then(|rest| rest.split_once("  "))
                    && let Some(n) = KEYS.iter().position(|&key| own.as_bytes() == [key.to_ascii_uppercase()])
                    && self.setup.habits.keys[n] != KEYS[n]
                {
                    let key = self.setup.habits.keys[n];
                    let mut line = Line::<{ launcher::NAME }>::new();
                    let written = words::own(label, self.setup.words);
                    line.put(b"GUI+");
                    line.put(&[if key == 0 { b'-' } else { key.to_ascii_uppercase() }]);
                    line.put(written.get(5..).unwrap_or("").as_bytes());
                    (*label, *named) = ("", Some(line));
                }
            }
            self.helper.menu.about(words::own("The keys: Enter does it", self.setup.words), &labels);
            for named in &named {
                self.helper.menu.add(named.as_ref().map_or("", Line::as_str), launcher::From::Own);
            }
            self.helper.about = (0, (wide / 3) as i32, (high / 4) as i32);
            self.show_menu()?;
            if !self.setup.known {
                self.change_setup(Setup { known: true, ..self.setup })?;
                self.show_status()?;
            }
            Ok(())
        }

        fn open_launcher(&mut self) -> Result<(), DeskError> {
            self.close_panel(true)?;
            self.find_programs();
            self.show_menu()
        }

        /// Look for what is typed among the settings and the files too
        /// (ADR-0628): settings first, and at least half the places for files.
        #[inline(never)]
        fn find_more(&mut self) {
            use launcher::{FOUND, What};
            let menu = &mut self.helper.menu;
            menu.forget();
            let mut sought = Line::<64>::new();
            sought.put(menu.query().trim().as_bytes());
            // One letter is in nearly everything.
            if menu.is_about() || sought.as_str().chars().nth(1).is_none() {
                return;
            }
            let mut left = FOUND / 2;
            Settings::find(sought.as_str(), self.setup.words, &mut |n, name| {
                left -= 1;
                menu.find(name, What::Setting(n)) && left > 0
            });
            // Programs in /apps are in the menu already.
            self.files.find_all(sought.as_str(), &mut |slot, entry| {
                if (0..menu.count()).any(|n| menu.program(n).is_some_and(|(name, from)| from == launcher::From::File && entry.name().strip_suffix(".elf") == Some(name))) {
                    return true;
                }
                menu.find(entry.name(), if entry.is_dir() { What::Folder(slot as u16) } else { What::File(slot as u16) })
            });
        }

        /// Bring up what the menu found.
        #[inline(never)]
        fn show_found(&mut self, n: usize) -> Result<(), DeskError> {
            use launcher::What;
            match self.helper.menu.what(n) {
                Some(What::Setting(n)) => {
                    self.settings.show(n);
                    self.launch(SETTINGS_ID)?;
                    self.show_settings()
                }
                Some(What::File(slot) | What::Folder(slot)) => {
                    self.files.show_slot(slot.into());
                    self.launch(FILES_ID)?;
                    self.show_files()
                }
                None => Ok(()),
            }
        }

        fn show_menu(&mut self) -> Result<(), DeskError> {
            self.show_launcher()?;
            let from = self.focused();
            self.desktop.set_hidden(LAUNCHER_ID, false)?;
            self.desktop.raise_all(&[LAUNCHER_ID])?;
            self.desktop.front(LAUNCHER_ID)?;
            self.launched_from = Some(from);
            Ok(())
        }

        /// Close the launcher. With `refocus`, the keyboard goes back
        /// where it was, or to the topmost shown application.
        fn close_launcher(&mut self, refocus: bool) -> Result<(), DeskError> {
            self.close_preview()?;
            self.close_panel(refocus)?;
            let Some(from) = self.launched_from.take() else {
                return Ok(());
            };
            self.desktop.set_hidden(LAUNCHER_ID, true)?;
            if refocus {
                let back = from.filter(|&id| id != LAUNCHER_ID && self.desktop.hidden(id) == Ok(false));
                if let Some(id) = back.or_else(|| self.topmost()) {
                    self.desktop.front(id)?;
                }
            }
            Ok(())
        }

        fn toggle_launcher(&mut self) -> Result<(), DeskError> {
            let open = self.launcher_open();
            self.close_launcher(true)?;
            if open {
                Ok(())
            } else {
                self.open_launcher()
            }
        }

        /// Do what a launcher entry says: launch or bring up an
        /// application, or ask the kernel to restart or power off.
        fn choose(&mut self, entry: Entry) -> Result<(Option<&'static str>, Action), DeskError> {
            self.close_launcher(matches!(entry, Entry::Act(_)))?;
            Ok(match entry {
                Entry::Act(n) => match self.helper.acts.get(n) {
                    Some(&act) => self.do_act(act)?,
                    None => (None, Action::None),
                },
                Entry::App(index) => {
                    self.launch(APPS[index])?;
                    (None, Action::None)
                }
                Entry::Program(n) => {
                    self.launch_program(n)?;
                    (None, Action::None)
                }
                Entry::Found(n) => {
                    self.show_found(n)?;
                    (None, Action::None)
                }
                Entry::Keys => {
                    self.show_keys()?;
                    (None, Action::None)
                }
                Entry::SignOut => (Some("signout"), self.leave(Action::SignOut, false)?),
                Entry::Restart => (Some("reboot"), self.leave(Action::Reboot, false)?),
                Entry::PowerOff => (Some("poweroff"), self.leave(Action::Poweroff, false)?),
            })
        }

        /// Have the launcher know the programs there are.
        #[inline(never)]
        fn find_programs(&mut self) {
            let menu = &mut self.helper.menu;
            menu.open();
            for (name, _) in self.shell.programs() {
                menu.add(name, launcher::From::Own);
            }
            // Without a volume, or without that folder, there are no others.
            let _ = self.files.folder("apps", &mut |entry| {
                if let Some(name) = entry.name().strip_suffix(".elf").filter(|_| !entry.is_dir()) {
                    menu.add(name, launcher::From::File);
                }
            });
            let _ = self.files.folder(launcher::LINUX, &mut |entry| {
                if !entry.is_dir() {
                    menu.add(entry.name(), launcher::From::Linux);
                }
            });
        }

        /// Start a program from the launcher. What it writes is in
        /// WolfTerminal, which is shown for it; its window comes above.
        #[inline(never)]
        fn launch_program(&mut self, n: usize) -> Result<(), DeskError> {
            self.launch(TERMINAL_ID)?;
            let Some((name, from)) = self.helper.menu.program(n) else { return Ok(()) };
            let mut none = NoProcesses;
            let procs: &mut dyn Processes = match self.procs.as_deref_mut() {
                Some(procs) => procs,
                None => &mut none,
            };
            let reply = self.shell.launch(name, from, &mut ShellVolume(&mut *self.files, &mut self.spare), procs);
            self.term.write(&mut self.desktop, reply.as_bytes())?;
            let text = reply.as_bytes();
            self.hint(text.strip_prefix(b"\r\n").unwrap_or(text))
        }

        /// The other button was pressed on something of the desktop's own
        /// that has a menu, or the menu key in its window. Whether it was.
        #[inline(never)]
        fn about_at(&mut self, (px, py): (i32, i32)) -> Result<bool, DeskError> {
            let id = self.desktop.hit(px, py);
            if self.helper.view.is_some() || self.trying.is_some() || matches!(id, Some(PANEL_ID | QUESTION_ID | INPUT_ID | BOARD_ID | LAUNCHER_ID)) {
                return Ok(false);
            }
            self.close_launcher(true)?;
            let (wx, wy) = id.and_then(|id| self.desktop.bounds(id).ok()).map_or((0, 0), |(x, y, ..)| (x, y));
            let mut acts = [("", Do::Lock); launcher::ACTS];
            let mut count = 0;
            let mut add = |does: bool, label: &'static str, act: Do| {
                if does && let Some(place) = acts.get_mut(count) {
                    *place = (label, act);
                    count += 1;
                }
            };
            let mut title = Line::<64>::new();
            match id {
                Some(FILES_ID) => {
                    self.focus_app(FILES_ID)?;
                    let at = self.cell_at(FILES_ID, px - wx, py - wy);
                    self.files.col = at.1;
                    let (does, many) = self.files.acts(at.0);
                    if many == 0 {
                        return Ok(true);
                    }
                    if !self.files.name_at(at.0, &mut |name| title.put(name)) {
                        title.put(self.own("This folder"));
                    }
                    for (n, &(label, act)) in does[..many].iter().enumerate() {
                        add(true, label, Do::Files(act));
                        add(n == 0 && self.files.chosen_file(&mut |_| ()).is_some(), "Open with another", Do::With);
                    }
                    self.show_files()?;
                }
                Some(EDITOR_ID) => {
                    self.focus_app(EDITOR_ID)?;
                    title.put(b"WolfEditor");
                    let chosen = self.editor.has_chosen();
                    let clip = !self.editor.clipboard().is_empty();
                    add(chosen, "Cut out", Do::Edit(b"\x18"));
                    add(chosen, "Copy", Do::Edit(b"\x03"));
                    add(clip, "Paste", Do::Edit(b"\x16"));
                    add(true, "Choose all", Do::Edit(b"\x01"));
                    add(true, "Undo", Do::Edit(b"\x1a"));
                    add(true, "Redo", Do::Edit(b"\x19"));
                    add(true, "Save", Do::Edit(b"\x13"));
                    add(self.even, "Larger letters", Do::Letters(PLUS[0]));
                    add(self.even, "Smaller letters", Do::Letters(MINUS[0]));
                }
                Some(TERMINAL_ID) => {
                    self.focus_app(TERMINAL_ID)?;
                    let pane = self.pane_at(px - wx);
                    if pane != self.tab {
                        self.show_tab(pane)?;
                    }
                    title.put(b"WolfTerminal");
                    add(self.term.terminal().has_chosen(), "Copy", Do::Type(b"\x03"));
                    add(!self.editor.clipboard().is_empty(), "Paste", Do::Type(b"\x16"));
                    add(true, "Find", Do::Find);
                    add(self.tab_count < TABS, "New tab", Do::Tab(TabDo::New));
                    add(true, if self.beside().is_some() { "One beside no other" } else { "Two beside each other" }, Do::Tab(TabDo::Split));
                    add(self.tab_count > 1, "The next tab", Do::Tab(TabDo::Next));
                    add(self.tab_count > 1, "Close this tab", Do::Tab(TabDo::Close));
                    add(self.even, "Larger letters", Do::Letters(PLUS[0]));
                    add(self.even, "Smaller letters", Do::Letters(MINUS[0]));
                }
                Some(MONITOR_ID) if self.monitor_page == PROGRAMS_PAGE => {
                    self.focus_app(MONITOR_ID)?;
                    let row = self.cell_at(MONITOR_ID, px - wx, py - wy).0;
                    if row >= 2 {
                        self.list_press(row as usize, 0)?;
                    }
                    let Some(own) = self.helper.list.at().map(|at| self.helper.list.rows()[at]).filter(|own| !own.ended) else { return Ok(true) };
                    title.put(own.name().as_bytes());
                    add(true, "End this program", Do::End(own.pid));
                    add(own.share != 1, "A larger share of the CPU", Do::Share(own.pid, Priority::High));
                    add(own.share != 0, "The usual share of the CPU", Do::Share(own.pid, Priority::Normal));
                    add(own.share != -1, "A smaller share of the CPU", Do::Share(own.pid, Priority::Low));
                }
                Some(TASKBAR_ID) => {
                    let (apps, count) = self.bar_apps();
                    let Some(app) = taskbar::button_at(px - wx, py - wy, count, self.width).map(|n| apps[n]) else { return Ok(false) };
                    title.put(label(self.windows, app));
                    self.window_acts(app, &mut add);
                    let kept = self.setup.off_bar & 1 << slot(app) == 0;
                    add(program(app).is_none(), if kept { "Take off the taskbar" } else { "Keep on the taskbar" }, Do::Pin(app));
                    add(true, "All windows", Do::View);
                }
                Some(id) if id.checked_sub(FRAME).is_some_and(|app| APPS.contains(&app)) => {
                    let app = id - FRAME;
                    self.focus_app(app)?;
                    title.put(label(self.windows, app));
                    self.window_acts(app, &mut add);
                }
                None => {
                    title.put(b"WolfOS");
                    add(true, "Files", Do::Go(FILES_ID));
                    add(true, "Terminal", Do::Go(TERMINAL_ID));
                    add(true, "All windows", Do::View);
                    add(true, "Screen settings", Do::Settings("Display"));
                    add(true, "Look of the desktop", Do::Settings("Personalisation"));
                    add(true, "Lock the screen", Do::Lock);
                }
                Some(_) => return Ok(false),
            }
            self.close_panel(true)?;
            self.helper.acts = acts.map(|act| act.1);
            let labels = acts.map(|act| act.0);
            self.helper.menu.about(core::str::from_utf8(title.as_bytes()).unwrap_or(""), &labels[..count]);
            self.helper.about = (id.unwrap_or(0), px, py);
            self.show_menu()?;
            Ok(true)
        }

        /// What can be done with an application's window.
        fn window_acts(&self, app: u32, add: &mut dyn FnMut(bool, &'static str, Do)) {
            let state = self.state(app);
            let shown = matches!(state, State::Open | State::Focused);
            let on = self.home(app).unwrap_or(self.main);
            add(state != State::Focused, if state == State::Closed { "Start" } else { "Bring up" }, Do::Go(app));
            add(shown, "Minimise", Do::Hide(app));
            add(shown && resizable(app), if self.is_maximized(app) { "Size as before" } else { "Fill the screen" }, Do::Whole(app));
            add(shown, "To the left half", Do::Side(app, Way::Left));
            add(shown, "To the right half", Do::Side(app, Way::Right));
            add(shown && self.helper.spaces.beside(on, true).is_some(), "To the next desktop", Do::Send(app, true));
            add(shown && self.helper.spaces.beside(on, false).is_some(), "To the desktop before", Do::Send(app, false));
            add(state != State::Closed, "Close", Do::Close(app));
        }

        /// The menu key: about what is chosen in the window with the
        /// keyboard, below it. Whether there was a menu.
        fn about_key(&mut self) -> Result<bool, DeskError> {
            if !matches!(self.focused(), Some(FILES_ID | EDITOR_ID | TERMINAL_ID)) && !(self.focused() == Some(MONITOR_ID) && self.monitor_page == PROGRAMS_PAGE) {
                return Ok(false);
            }
            let Some(spot) = self.spot() else { return Ok(false) };
            self.about_at((spot.x as i32 + 1, (spot.y + spot.height / 2) as i32))
        }

        /// What was copied, the last first, to choose from (ADR-0627).
        #[inline(never)]
        fn show_clips(&mut self) -> Result<(), DeskError> {
            use wolfos_model::clipboard::BEFORE;
            self.close_view(true)?;
            self.close_launcher(true)?;
            let count = (0..=BEFORE).take_while(|&n| self.editor.clip().clip(n).is_some()).count();
            // The newest may be empty, and those before it still there.
            let first = usize::from(count == 0);
            let count = if count == 0 { (1..=BEFORE).take_while(|&n| self.editor.clip().clip(n).is_some()).count() } else { count };
            if count == 0 {
                return self.hint(b"Nothing was copied yet");
            }
            let mut labels = [""; BEFORE + 2];
            labels[count] = "Forget all of these";
            self.helper.acts = [Do::Forget; launcher::ACTS];
            self.helper.menu.about(words::own("What was copied", self.setup.words), &labels[..=count]);
            for n in 0..count {
                self.helper.acts[n] = Do::Clip(first + n);
                let mut name = Line::<{ launcher::NAME }>::new();
                if let Some(text) = self.editor.clip().clip(first + n) {
                    clip_name(text, &mut name);
                }
                self.helper.menu.add(core::str::from_utf8(name.as_bytes()).unwrap_or("?"), launcher::From::Own);
            }
            let (_, _, wide, high) = self.work(self.main);
            // At the text it would go to, if that is known.
            let (x, y) = self.spot().map_or(((wide / 3) as i32, (high / 4) as i32), |spot| (spot.x as i32, (spot.y + spot.height) as i32));
            self.helper.about = (0, x, y);
            self.show_menu()
        }

        /// The programs there are for the file that is chosen in WolfFiles.
        #[inline(never)]
        fn show_openers(&mut self) -> Result<(), DeskError> {
            let mut title = Line::<64>::new();
            let Some(kind) = self.files.chosen_file(&mut |name| title.put(name.as_bytes())) else { return Ok(()) };
            let (all, count) = self.openers(kind);
            let (_, x, y) = self.helper.about;
            self.helper.acts = [Do::With; launcher::ACTS];
            self.helper.menu.about(core::str::from_utf8(title.as_bytes()).unwrap_or(""), &[""; launcher::ACTS][..count]);
            for (n, opener) in all[..count].iter().enumerate() {
                self.helper.acts[n] = Do::Open(*opener);
                self.helper.menu.add(opener.name(), if opener.file { launcher::From::File } else { launcher::From::Own });
            }
            self.helper.about = (FILES_ID, x, y);
            self.show_menu()
        }

        /// Have one of those be the text that is copied, and in the window in use.
        fn use_clip(&mut self, n: usize) -> Result<(Option<&'static str>, Action), DeskError> {
            if !self.editor.clip().choose(n) {
                return Ok((None, Action::None));
            }
            match self.focused() {
                Some(TERMINAL_ID) => return self.do_act(Do::Type(b"\x16")),
                Some(EDITOR_ID) => self.edit(b"\x16")?,
                // A program is given it when the person asks there (ADR-0553).
                _ => self.hint(b"Copied: Ctrl+V has it in a window")?,
            }
            Ok((None, Action::None))
        }

        #[inline(never)]
        fn do_act(&mut self, act: Do) -> Result<(Option<&'static str>, Action), DeskError> {
            match act {
                Do::Files(act) => {
                    let event = self.files.act(act);
                    if let Some(copied) = self.files.take_copied() {
                        self.editor.set_clipboard(copied.as_str());
                    }
                    self.files_event(event)?;
                }
                Do::Edit(bytes) => self.edit(bytes)?,
                Do::Type(bytes) => {
                    let facts = self.facts;
                    return self.terminal_input(Some(bytes), || facts);
                }
                Do::Find => self.find_in_terminal(Seek::Here)?,
                Do::Letters(usage) => {
                    let ctrl = core::mem::replace(&mut self.ctrl, true);
                    let done = self.type_key(usage);
                    self.ctrl = ctrl;
                    done?;
                }
                Do::Go(app) => match self.state(app) {
                    State::Focused => {}
                    State::Open => self.focus_app(app)?,
                    _ => self.launch(app)?,
                },
                Do::Settings(kind) => {
                    self.settings.show_kind(kind);
                    self.launch(SETTINGS_ID)?;
                    self.show_settings()?;
                }
                Do::Hide(app) => self.hide(app)?,
                Do::Whole(app) => self.toggle_maximize(app)?,
                Do::Side(app, way) => {
                    self.unsnap_to_before(app)?;
                    self.snap_key(app, way)?;
                }
                Do::Send(app, after) => {
                    let on = self.home(app)?;
                    if let Some(to) = self.helper.spaces.beside(on, after) {
                        self.helper.spaces.send(slot(app), to);
                        self.seen_or_not(app)?;
                        if let Some(top) = self.topmost() {
                            self.focus_app(top)?;
                        }
                    }
                }
                Do::Close(app) => self.close_button(app)?,
                Do::View => self.toggle_view()?,
                Do::Lock => self.lock()?,
                Do::Next => self.switch(false)?,
                Do::Beside => self.gui_key(RIGHT, true)?,
                Do::Panel => self.gui_key(N, false)?,
                Do::Bar => self.gui_key(T, false)?,
                Do::Larger => self.gui_key(PLUS[0], false)?,
                Do::Clip(n) => return self.use_clip(n),
                Do::Forget => self.editor.clip().forget(),
                Do::Clips => self.show_clips()?,
                Do::With => self.show_openers()?,
                Do::Tab(TabDo::New) => self.new_tab()?,
                Do::Tab(TabDo::Split) => self.split()?,
                Do::Tab(TabDo::Next) => self.show_tab((self.tab + 1) % self.tab_count)?,
                Do::Tab(TabDo::Close) => self.close_tab(self.tab)?,
                Do::Open(opener) => {
                    let event = self.files.open_with(opener);
                    self.files_event(event)?;
                }
                Do::End(pid) => self.list_asks(usage::Ask::End(pid))?,
                Do::Share(pid, share) => self.set_share(pid, share)?,
                Do::Pin(app) => self.change_setup(Setup { off_bar: self.setup.off_bar ^ 1 << slot(app), ..self.setup })?,
            }
            Ok((None, Action::None))
        }

        /// What Left GUI with this key does, and Ctrl.
        fn gui_key(&mut self, usage: u16, with: bool) -> Result<(), DeskError> {
            let ctrl = core::mem::replace(&mut self.ctrl, with);
            let done = self.help_key(usage);
            self.ctrl = ctrl;
            done.map(|_| ())
        }

        /// WolfEditor hears what was typed.
        fn edit(&mut self, bytes: &[u8]) -> Result<(), DeskError> {
            match self.editor.input(bytes) {
                wolf_editor::Request::None => Ok(()),
                wolf_editor::Request::Changed => self.show_editor(),
                wolf_editor::Request::Save => self.save_editor(),
                wolf_editor::Request::Close => self.close(EDITOR_ID),
            }
        }

        /// Give the menu the room its rows take, and its place: above its
        /// button, or where the pointer pressed.
        fn fit_menu(&mut self) -> Result<(), DeskError> {
            let menu = &mut self.helper.launcher_window;
            menu.resize(&mut self.desktop, launcher::COLS, self.helper.menu.rows())?;
            let (w, h) = menu.pixel_size();
            let (w, h) = (w + 2 * INPUT_MARGIN as u32, h + 2 * INPUT_MARGIN as u32);
            self.desktop.resize_painted(LAUNCHER_ID, w, h)?;
            let (x, y) = if self.helper.menu.is_about() {
                let (_, px, py) = self.helper.about;
                let on = self.outputs.locate(px, py).map_or(self.main, |on| on.connector);
                let (left, top, wide, high) = self.work(on);
                let (right, bottom) = (left + wide as i32 - w as i32, top + high as i32 - h as i32);
                // Above the pointer where there is no room below it.
                let y = if py > bottom { py - h as i32 } else { py };
                (px.min(right).max(left), y.min(bottom).max(top))
            } else {
                let (left, bar, width, _) = self.desktop.bounds(TASKBAR_ID)?;
                let end = left + (taskbar::start_x(width) + taskbar::START_W) as i32;
                (end - w as i32, bar - h as i32)
            };
            Ok(self.desktop.move_to(LAUNCHER_ID, x, y)?)
        }

        #[inline(never)]
        fn show_launcher(&mut self) -> Result<(), DeskError> {
            self.fit_menu()?;
            let mut text = [0u8; launcher::TEXT];
            let n = self.helper.menu.text(&mut text).ok_or(Error::InvalidImage)?;
            self.helper.launcher_window.write(&mut self.desktop, &text[..n])?;
            // Its rows are not at the window's corner.
            let (_, _, width, height) = self.desktop.bounds(LAUNCHER_ID)?;
            Ok(self.desktop.changed(LAUNCHER_ID, Rect { x: 0, y: 0, width, height })?)
        }

        /// The screen that shows the middle of an application's title bar.
        fn home(&self, app: u32) -> Result<u8, DeskError> {
            let (x, y, w, _) = self.desktop.bounds(app + FRAME)?;
            Ok(self.outputs.locate(x + (w / 2) as i32, y.max(0)).map_or(self.main, |on| on.connector))
        }

        /// The part of the canvas windows can fill on a screen: between the
        /// status bar and the taskbar where they are, all of the other.
        fn work(&self, on: u8) -> (i32, i32, u32, u32) {
            match self.outputs.area(on) {
                Some(area) if on != self.main => (area.x, area.y, area.w, area.h),
                _ => {
                    let (left, top) = self.corner();
                    let caption = if self.setup.ease.reader { CAPTION_H } else { 0 };
                    let board = if self.helper.boarded { screen_keys::height(self.height) } else { 0 };
                    (left, top + BELOW_STATUS as i32, self.width, self.height - BELOW_STATUS - taskbar::HEIGHT - caption - board)
                }
            }
        }

        /// The corner of the screen with the bars.
        fn corner(&self) -> (i32, i32) {
            self.outputs.area(self.main).map_or((0, 0), |area| (area.x, area.y))
        }

        /// The largest grid WolfTerminal or WolfEditor can take on a screen.
        fn fit(&self, app: u32, on: u8) -> (usize, usize) {
            let (_, _, w, h) = self.work(on);
            let (w, h) = self.for_text(app, window_frame::inner_resizable(w, h));
            let (cw, ch) = self.cell_of(app);
            let (cols, rows) = if app == FILES_ID { FILES_MOST } else { (MAX_COLS, MAX_ROWS) };
            (((w / cw) as usize).min(cols), ((h / ch) as usize).min(rows))
        }

        /// How far an application's text is from its window's edges.
        fn inset(&self, app: u32) -> (u32, u32) {
            match app {
                TERMINAL_ID | EDITOR_ID if self.even => PAPER,
                FILES_ID | SETTINGS_ID | MONITOR_ID if self.even => (0, PAPER.1),
                _ => (0, 0),
            }
        }

        /// What a window's inside leaves for its text.
        fn for_text(&self, app: u32, (w, h): (u32, u32)) -> (u32, u32) {
            let inset = self.inset(app);
            (w.saturating_sub(2 * inset.0), h.saturating_sub(2 * inset.1))
        }

        /// The grid and the cell of one of the desktop's own windows that
        /// can be resized.
        fn grid_of(&self, app: u32) -> (usize, usize) {
            match app {
                EDITOR_ID => self.editor_window.grid(),
                FILES_ID => self.files_window.grid(),
                _ => self.term.whole(),
            }
        }

        fn cell_of(&self, app: u32) -> (u32, u32) {
            match app {
                EDITOR_ID => self.editor_window.cell(),
                FILES_ID => self.files_window.cell(),
                _ => self.term.cell(),
            }
        }

        /// The cells and the text size for a window of the desktop's own: the
        /// size asked for, or the largest below it at which the window, or the
        /// smallest grid of one that can be resized, fits every screen.
        fn letters(&self, app: u32) -> ((u32, u32), u16) {
            let (outer, (cols, rows)): (fn(u32, u32) -> (u32, u32), _) = match app {
                MONITOR_ID => (window_frame::outer, self.monitor.grid()),
                SETTINGS_ID => (window_frame::outer, self.settings_window.grid()),
                FILES_ID => (window_frame::outer_resizable, (FILES_COLS, FILES_ROWS)),
                _ => (window_frame::outer_resizable, (MIN_COLS, MIN_ROWS)),
            };
            let inset = self.inset(app);
            let fits = |(cw, ch): (u32, u32)| {
                let (w, h) = outer(cols as u32 * cw + 2 * inset.0, rows as u32 * ch + 2 * inset.1);
                (0..SCREENS as u8).filter(|&on| self.outputs.area(on).is_some()).all(|on| {
                    let (_, _, most_w, most_h) = self.work(on);
                    w <= most_w && h <= most_h
                })
            };
            let typed = matches!(app, TERMINAL_ID | EDITOR_ID);
            if typed && self.even {
                let wanted = self.type_size();
                let percent = TYPE.into_iter().rev().find(|&percent| percent != 0 && percent <= wanted && fits(super::larger(super::EVEN, percent)));
                return (super::EVEN, percent.unwrap_or(TYPE[1]));
            }
            self.fitted(!typed, &fits)
        }

        /// The size of the terminal's letters asked for, or by itself that of
        /// all text, and less where that leaves few columns.
        fn type_size(&self) -> u16 {
            match self.setup.typed {
                0 if self.width < 800 => TYPE[1],
                0 => self.text_size(),
                chosen => chosen,
            }
        }

        /// The next larger or smaller size there is.
        fn step_type(&mut self, step: i8) -> Result<(), DeskError> {
            let at = TYPE.iter().position(|&size| size == self.setup.typed).unwrap_or(0) as isize;
            let next = (at + isize::from(step)).rem_euclid(TYPE.len() as isize) as usize;
            self.change_setup(Setup { typed: TYPE[next], ..self.setup })
        }

        /// Ctrl with plus, minus and 0 in WolfTerminal and WolfEditor: their
        /// letters larger, smaller, and as they are by themselves. Whether it
        /// was one of these.
        #[inline(never)]
        fn type_key(&mut self, usage: u16) -> Result<bool, DeskError> {
            if !self.even || !self.ctrl || self.shift || self.alt || self.gui {
                return Ok(false);
            }
            let now = self.type_size();
            let typed = match usage {
                _ if PLUS.contains(&usage) => TYPE[1..].iter().copied().find(|&size| size > now),
                _ if MINUS.contains(&usage) => TYPE[1..].iter().rev().copied().find(|&size| size < now),
                ZERO => Some(0),
                _ => return Ok(false),
            };
            if let Some(typed) = typed {
                self.change_setup(Setup { typed, ..self.setup })?;
            }
            Ok(true)
        }

        /// The largest text up to what is asked for at which cells fit, and
        /// for a `sheet` on a canvas that is not small the ones with the most
        /// room for a finger at that size.
        fn fitted(&self, sheet: bool, fits: &dyn Fn((u32, u32)) -> bool) -> ((u32, u32), u16) {
            const ROOM: (u32, u32) = (1000, 700);
            let few = !sheet || self.width < ROOM.0 || self.height < ROOM.1;
            let pitches = if few { &[super::TIGHT][..] } else { &[super::AIRY, super::CLOSE, super::TIGHT] };
            let wanted = LETTERS.into_iter().filter(|&percent| percent != 0 && percent <= self.text_size());
            wanted.rev()
                .find_map(|percent| pitches.iter().find(|&&pitch| fits(super::larger(pitch, percent))).map(|&pitch| (pitch, percent)))
                .unwrap_or((super::TIGHT, 100))
        }

        /// The text size asked for, or the one this canvas has by itself.
        fn text_size(&self) -> u16 {
            screen_setup::letters(self.setup.letters, (self.width, self.height))
        }

        /// Give WolfTerminal or WolfEditor the grid it opens with: larger on
        /// a screen with room for it, in the middle of that room.
        fn first_size(&mut self, app: u32) -> Result<(), DeskError> {
            let on = self.home(app)?;
            let (left, top, w, h) = self.work(on);
            let (window, least, most) = match app {
                FILES_ID => (self.files_window.cell(), (FILES_COLS, FILES_ROWS), (116, 32)),
                EDITOR_ID => (self.editor_window.cell(), (EDITOR_COLS, EDITOR_ROWS), (100, 40)),
                _ => (self.term.cell(), (COLS, ROWS), (132, 50)),
            };
            let cols = ((w * 9 / 20 / window.0) as usize).clamp(least.0, most.0);
            let mut rows = ((h * 2 / 5 / window.1) as usize).clamp(least.1, most.1);
            // The list with its places beside it, where there is room.
            let cols = if app != FILES_ID { cols } else if self.even { ((w * 3 / 5 / window.0) as usize).clamp(least.0, most.0) } else { least.0 };
            if app == FILES_ID && !self.even {
                rows = least.1;
            }
            if self.even {
                // Larger letters: a little less than the room there is.
                rows = ((h * 3 / 5 / window.1) as usize).clamp(MIN_ROWS, most.1);
            }
            if self.resize_app(app, on, cols, rows)? && (cols, rows) != least {
                let (_, _, width, height) = self.desktop.bounds(app + FRAME)?;
                let middle = |all: u32, own: u32| (all.saturating_sub(own) / 2) as i32;
                self.place(app, left + middle(w, width), top + if app == EDITOR_ID { MARGIN as i32 } else { middle(h, height) })?;
            }
            Ok(())
        }

        /// Give each of the desktop's own windows its text size, and its
        /// frame the size around it.
        fn set_letters(&mut self) -> Result<(), DeskError> {
            for app in [MONITOR_ID, SETTINGS_ID, FILES_ID, EDITOR_ID, TERMINAL_ID] {
                let ((pitch, percent), inset, desktop) = (self.letters(app), self.inset(app), &mut self.desktop);
                let (outer, (w, h)): (fn(u32, u32) -> (u32, u32), _) = match app {
                    MONITOR_ID => (window_frame::outer, { self.monitor.set_paper(desktop, pitch, percent, inset)?; self.monitor.pixel_size() }),
                    SETTINGS_ID => (window_frame::outer, { self.settings_window.set_paper(desktop, pitch, percent, inset)?; self.settings_window.pixel_size() }),
                    FILES_ID => (window_frame::outer_resizable, { self.files_window.set_paper(desktop, pitch, percent, inset)?; self.files_window.pixel_size() }),
                    EDITOR_ID => (window_frame::outer_resizable, { self.editor_window.set_paper(desktop, pitch, percent, inset)?; self.editor_window.pixel_size() }),
                    _ => (window_frame::outer_resizable, { self.term.set_paper(desktop, pitch, percent, inset)?; self.term.pixel_size() }),
                };
                let (w, h) = outer(w, h);
                self.desktop.resize_painted(app + FRAME, w, h)?;
            }
            self.set_margins()?;
            // The menu, where it fits below the status bar.
            let (_, _, _, room) = self.work(self.main);
            let margin = 2 * INPUT_MARGIN as u32;
            let whole = |cols: usize, rows: usize| self.fitted(true, &|(w, h)| cols as u32 * w + margin <= self.width && rows as u32 * h + margin <= room);
            let sizes = [whole(launcher::COLS, launcher::ROWS), whole(PANEL_COLS, PANEL_ROWS), whole(question_text::COLS, question_text::ROWS)];
            self.helper.launcher_window.set_cell(&mut self.desktop, sizes[0].0, sizes[0].1)?;
            let (w, h) = self.helper.launcher_window.pixel_size();
            self.desktop.resize_painted(LAUNCHER_ID, w + margin, h + margin)?;
            self.helper.panel.set_cell(&mut self.desktop, sizes[1].0, sizes[1].1)?;
            let (w, h) = self.helper.panel.pixel_size();
            self.desktop.resize_painted(PANEL_ID, w + margin, h + margin)?;
            self.helper.question.set_cell(&mut self.desktop, sizes[2].0, sizes[2].1)?;
            let (w, h) = self.helper.question.pixel_size();
            Ok(self.desktop.resize_painted(QUESTION_ID, w + margin, h + margin)?)
        }

        /// WolfTerminal's grid now.
        pub fn grid(&self) -> (usize, usize) {
            self.term.whole()
        }

        /// Whether WolfTerminal is maximised.
        pub fn maximized(&self) -> bool {
            self.restore[0].is_some()
        }

        /// Give WolfTerminal a `cols` x `rows` grid, kept between the
        /// smallest grid and the largest that fits screen `on`; its frame
        /// grows or shrinks around it. Returns whether the size changed.
        fn resize_app(&mut self, app: u32, on: u8, cols: usize, rows: usize) -> Result<bool, DeskError> {
            let (max_cols, max_rows) = self.fit(app, on);
            let (cols, rows) = (cols.clamp(MIN_COLS, max_cols), rows.clamp(MIN_ROWS, max_rows));
            if self.grid_of(app) == (cols, rows) {
                return Ok(false);
            }
            let ((cw, ch), inset) = (self.cell_of(app), self.inset(app));
            let (w, h) = window_frame::outer_resizable(cols as u32 * cw + 2 * inset.0, rows as u32 * ch + 2 * inset.1);
            self.desktop.resize_painted(app + FRAME, w, h)?;
            let desktop = &mut self.desktop;
            let done = match app {
                EDITOR_ID => self.editor_window.resize(desktop, cols, rows)?,
                FILES_ID => self.files_window.resize(desktop, cols, rows)?,
                _ => self.term.resize(desktop, cols, rows)?,
            };
            if !done {
                return Err(Error::InvalidImage.into());
            }
            // The text is laid out again for the new grid.
            match app {
                EDITOR_ID => self.show_editor()?,
                FILES_ID => self.show_files()?,
                _ => {}
            }
            Ok(true)
        }

        /// Maximise a window over the work area, or put it back where and as
        /// large as it was.
        fn toggle_maximize(&mut self, app: u32) -> Result<(), DeskError> {
            if self.is_maximized(app) {
                self.unsnap_to_before(app)?;
                return self.focus_app(app);
            }
            let (on, (x, y, _, _)) = (self.home(app)?, self.desktop.bounds(app + FRAME)?);
            self.snap(app, on, Zone::Whole, (x, y))
        }

        /// Where a window that fills a part of the screen was before.
        fn unsnap_to_before(&mut self, app: u32) -> Result<(), DeskError> {
            let Some((_, (x, y, w, h))) = self.snapped(app) else { return Ok(()) };
            let on = self.home(app)?;
            self.unsnap(app);
            self.set_size(app, on, (w, h))?;
            self.put_back(app, x, y)
        }

        /// Move a frame to where it was, or to the first screen if no screen
        /// shows that place any more.
        fn put_back(&mut self, app: u32, x: i32, y: i32) -> Result<(), DeskError> {
            let (_, _, w, h) = self.desktop.bounds(app + FRAME)?;
            let kept = self.outputs.reachable(display_layout::Rect { x, y, w, h });
            let (x, y) = kept.map_or((x, y), |kept| (kept.x, kept.y));
            let free = self.corner().1 + BELOW_STATUS as i32;
            let covered = y < free && self.outputs.locate(x.max(0), y.max(0)).is_none_or(|on| on.connector == self.main);
            self.place(app, x, if covered { free } else { y })
        }

        /// Follow a grip drag: the frame's bottom-right corner stays under
        /// the pointer, the grid snapping to whole cells.
        fn drag_resize(&mut self, drag: Drag) -> Result<(), DeskError> {
            let (px, py) = self.router.pointer();
            let (fx, fy, _, _) = self.desktop.bounds(drag.app + FRAME)?;
            let w = (px - drag.grab.0 - fx).max(0) as u32;
            let h = (py - drag.grab.1 - fy).max(0) as u32;
            let (cw, ch) = window_frame::inner_resizable(w, h);
            let on = self.home(drag.app)?;
            if let Some(slot) = program(drag.app) {
                self.program_resize(slot, on, cw, ch)?;
                return Ok(());
            }
            let ((cw, ch), (w, h)) = (self.for_text(drag.app, (cw, ch)), self.cell_of(drag.app));
            self.resize_app(drag.app, on, (cw / w) as usize, (ch / h) as usize)?;
            Ok(())
        }

        /// Keep every frame around its content after the router moved
        /// the content alone (a Left GUI drag).
        fn follow(&mut self) -> Result<(), DeskError> {
            for app in APPS {
                let (cx, cy, _, _) = self.desktop.bounds(app)?;
                let (fx, fy, _, _) = self.desktop.bounds(app + FRAME)?;
                if (fx + OFFSET.0, fy + OFFSET.1) != (cx, cy) {
                    self.desktop.move_to(app + FRAME, cx - OFFSET.0, cy - OFFSET.1)?;
                }
            }
            Ok(())
        }

        /// After any input: frames follow their windows and show the
        /// focus, and the taskbar shows every application's state.
        fn after(&mut self) -> Result<(), DeskError> {
            if self.helper.asking.is_some() {
                self.show_board(false)?;
                self.voice_asking();
                return self.aim();
            }
            // Text belongs to the window it was written in.
            if self.input.target.is_some() && self.input.target != self.writes_to() {
                self.end_input()?;
            }
            if self.menu_open() && self.focused() != Some(LAUNCHER_ID) {
                self.close_launcher(false)?;
            }
            if self.helper.panel_from.is_some() && self.focused() != Some(PANEL_ID) {
                self.close_panel(false)?;
            }
            // The window was taken from the pointer: closed, or left behind.
            if self.drag.is_none() && self.helper.flash.is_none() {
                self.outline(None)?;
            }
            self.settle_questions()?;
            self.settle_spaces()?;
            if self.helper.view.is_some() {
                if self.focused() == Some(VIEW_ID) { self.view_settle()? } else { self.close_view(false)? }
            }
            self.follow()?;
            self.see_moves()?;
            self.show_board(false)?;
            self.frames()?;
            self.taskbar()?;
            self.light()?;
            self.tell_looks();
            self.narrate()?;
            self.aim()
        }

        /// A word of the screen reader's own, in its language.
        fn own(&self, word: &'static str) -> &'static [u8] {
            words::own(word, self.setup.ease.language).as_bytes()
        }

        /// The screen reader is to say this too.
        fn hear(&mut self, text: &[u8]) {
            if self.setup.ease.reader && !text.is_empty() && !self.helper.unseen {
                self.helper.narrator.hear(text);
            }
        }

        /// Have the screen reader say what is new where the keyboard is.
        #[inline(never)]
        fn narrate(&mut self) -> Result<(), DeskError> {
            if !self.setup.ease.reader {
                return Ok(());
            }
            let (mut line, mut under) = (Line::<512>::new(), Line::<64>::new());
            let id = self.focused().unwrap_or(0);
            let mut name = Line::<320>::new();
            let mut window = id;
            let (role, kind, at) = if let Some(chosen) = self.helper.bar {
                window = TASKBAR_ID;
                name.put(self.own("Taskbar"));
                self.bar_part(chosen, &mut line);
                ("buttons", Kind::List, (chosen, 0))
            } else {
                name.put(match id {
                    LAUNCHER_ID => b"Wolf",
                    VIEW_ID => self.own("Task view"),
                    PANEL_ID => self.own("Notices"),
                    QUESTION_ID => self.own("Question"),
                    _ if app_of(id).is_some() => label(self.windows, id),
                    _ => self.own("Desktop"),
                });
                match program(id).and_then(|slot| self.helper.trees[slot].tree()).and_then(|tree| Some((tree.focus()?, tree.part(tree.focus()?)?))) {
                    Some((n, part)) => {
                        // Each part is a place of its own; the window is
                        // named where the keyboard comes to it.
                        if self.helper.narrator.window().is_some_and(|last| last & 0xff == id) {
                            name = Line::new();
                        } else {
                            name.put(b", ");
                        }
                        name.put(part.name.as_bytes());
                        window = id | (n as u32 + 1) << 8;
                        self.part_line(&part, &mut line);
                        if part.role == Role::Edit {
                            if let Some(ch) = part.value[part.cursor..].chars().next() {
                                under.put(ch.encode_utf8(&mut [0; 4]).as_bytes());
                            }
                            (part.role.name(), Kind::Text, (n, part.cursor))
                        } else {
                            (part.role.name(), Kind::List, (n, 0))
                        }
                    }
                    None => self.where_in(id, &mut line, &mut under),
                }
            };
            // The mark of a chosen entry is for the eye.
            let said = if kind == Kind::List && window <= 0xff {
                let line = line.as_str();
                line.strip_prefix(" >*").unwrap_or_else(|| line.trim_start_matches([' ', '>']))
            } else {
                line.as_str()
            };
            self.helper.narrator.look(Place {
                window,
                title: name.as_str(), role, kind, row: at.0, col: at.1, line: said, under: under.as_str(),
            });
            self.voice();
            self.show_caption()
        }

        /// The taskbar's button `chosen`, in words.
        fn bar_part(&self, chosen: usize, line: &mut Line<512>) {
            let (apps, count) = self.bar_apps();
            match apps[..count].get(chosen) {
                Some(&app) => {
                    line.put(label(self.windows, app));
                    line.put(b", ");
                    line.put(self.own(match self.state(app) {
                        State::Closed => "closed",
                        State::Minimized => "minimised",
                        State::Away => "on another desktop",
                        State::Open | State::Focused => "open",
                    }));
                }
                None => line.put(self.own("Wolf menu")),
            }
        }

        /// What a part of a program's window holds, in words.
        fn part_line(&self, part: &access_tree::Part<'_>, line: &mut Line<512>) {
            line.put(part.value.as_bytes());
            let mut also = |word: &'static str| {
                if !line.as_bytes().is_empty() {
                    line.put(b", ");
                }
                line.put(self.own(word));
            };
            if part.role == Role::Check {
                also(if part.state & access_tree::CHECKED != 0 { "on" } else { "off" });
            }
            if part.state & access_tree::DISABLED != 0 {
                also("not available");
            }
        }

        /// The window chosen in the task view, in words; its place there.
        fn view_words(&self, line: &mut Line<512>) -> usize {
            let (_, apps, count) = self.view_grid();
            let at = self.view_chosen(&apps[..count]);
            if let Some(name) = self.helper.view.and_then(|view| view.naming) {
                line.put(name.as_str().as_bytes());
                return at.unwrap_or(0);
            }
            match at {
                Some(at) => {
                    line.put(label(self.windows, apps[at]));
                    if self.desktop.hidden(apps[at]) == Ok(true) {
                        line.put(b", ");
                        line.put(self.own("minimised"));
                    }
                }
                None => line.put(self.own("no windows")),
            }
            at.unwrap_or(0)
        }

        /// Where the keyboard is in window `id`, or would be: what that is
        /// and what stands there.
        fn where_in(&self, id: u32, line: &mut Line<512>, under: &mut Line<64>) -> (&'static str, Kind, (usize, usize)) {
            /// What stands in the chosen row, or in all of them.
            fn chosen<const C: usize, const R: usize, const N: usize>(window: &TerminalWindow<C, R, N>, line: &mut Line<512>) -> (usize, usize) {
                let row = chosen_row(window);
                for row in row.map_or(0..window.grid().1, |row| row..row + 1) {
                    read_row(window, row, 0, line);
                    line.put(b" ");
                }
                (row.unwrap_or(0), 0)
            }
            fn written<const C: usize, const R: usize, const N: usize>(window: &TerminalWindow<C, R, N>, line: &mut Line<512>, under: &mut Line<64>) -> (usize, usize) {
                let (row, col) = window.term.cursor();
                read_row(window, row, col, line);
                read_cell(window, row, col.min(window.grid().0 - 1), under);
                (row, col)
            }
            match id {
                LAUNCHER_ID => ("menu", Kind::List, chosen(&self.helper.launcher_window, line)),
                PANEL_ID => match self.helper.notices.notice().map(|n| (n, &self.helper.notices.list()[n])) {
                    // All of it, not what its row has room for.
                    Some((n, notice)) => {
                        line.put(notice.text().as_bytes());
                        ("list", Kind::List, (PANEL_FIRST + n, 0))
                    }
                    None => ("list", Kind::List, chosen(&self.helper.panel, line)),
                },
                QUESTION_ID => {
                    let yes = self.helper.shown_question.is_some_and(|shown| shown.yes);
                    if let Some(question) = self.helper.questions.first() {
                        question_text::read(question, self.setup.words, yes, &mut |part| line.put(part));
                    }
                    ("buttons", Kind::List, (usize::from(yes), 0))
                }
                VIEW_ID => ("windows", Kind::List, (self.view_words(line), 0)),
                SETTINGS_ID => {
                    // Without what stands in the pane beside it, but with what
                    // the setting is for.
                    let row = self.settings.at();
                    for row in [row, wolf_settings::HELP, wolf_settings::HELP + 1] {
                        let end = SETTINGS_COLS;
                        (wolf_settings::SIDE..end).for_each(|col| read_cell(self.settings_window, row, col, line));
                    }
                    ("list", Kind::List, (row, 0))
                }
                MONITOR_ID => {
                    let row = chosen_row(&self.monitor).unwrap_or(0);
                    read_row(&self.monitor, row, 0, line);
                    ("list", Kind::List, (row + MONITOR_ROWS * usize::from(self.monitor_page), 0))
                }
                FILES_ID if self.files.tiled() && !self.files.asking() => {
                    self.files.chosen_name(&mut |bytes| line.put(bytes));
                    ("list", Kind::List, self.files.chosen_at().map_or((0, 0), |at| (at.0, at.1)))
                }
                FILES_ID if let Some((row, from, _, wide)) = self.files.chosen_at().filter(|_| !self.files.asking()) => {
                    (from..from + wide).for_each(|col| read_cell(self.files_window, row, col, line));
                    if line.as_str().starts_with(" >*") {
                        line.put(b"marked ");
                    }
                    ("list", Kind::List, (row, from))
                }
                FILES_ID if !self.files.asking() => ("list", Kind::List, chosen(self.files_window, line)),
                FILES_ID => ("text", Kind::Text, written(self.files_window, line, under)),
                TERMINAL_ID => ("text", Kind::Text, written(&*self.term, line, under)),
                EDITOR_ID => ("text", Kind::Text, written(&*self.editor_window, line, under)),
                _ => match program(id) {
                    Some(slot) => {
                        line.put(self.helper.words[slot].as_bytes());
                        ("program", Kind::Picture, (0, 0))
                    }
                    None => ("nothing chosen", Kind::List, (0, 0)),
                },
            }
        }

        /// `access tree`: every window, from the front, with what the keyboard
        /// is on, the parts of a program's own and the taskbar's buttons, in
        /// WolfTerminal.
        #[inline(never)]
        fn write_tree(&mut self) -> Result<(), DeskError> {
            let order = {
                let mut order = [0; APPS.len()];
                let open = self.desktop.order().filter(|&id| APPS.contains(&id) && matches!(self.state(id), State::Open | State::Focused));
                order.iter_mut().zip(open).for_each(|(at, app)| *at = app);
                order
            };
            let focused = self.focused();
            for &app in order.iter().rev().filter(|&&app| app != 0) {
                let (_, _, w, h) = self.desktop.bounds(app)?;
                let mut out = Line::<1024>::new();
                out.put(if focused == Some(app) { b"* " } else { b"  " });
                out.put(label(self.windows, app));
                out.put(b", window ");
                out.number(w.into());
                out.put(b"x");
                out.number(h.into());
                let slot = program(app).filter(|&slot| self.helper.trees[slot].tree().is_some());
                if slot.is_none() {
                    let (mut line, mut under) = (Line::new(), Line::new());
                    let (role, ..) = self.where_in(app, &mut line, &mut under);
                    out.put(b"\r\n    ");
                    out.put(role.as_bytes());
                    out.put(b" ");
                    out.put(line.as_str().trim().as_bytes());
                }
                out.put(b"\r\n");
                self.term.write(&mut self.desktop, out.as_bytes())?;
                let Some(tree) = slot.and_then(|slot| self.helper.trees[slot].tree()) else { continue };
                for (n, part) in tree.parts().enumerate() {
                    let mut out = Line::<1024>::new();
                    (0..2 + tree.depth(n).min(8)).for_each(|_| out.put(b"  "));
                    if tree.focus() == Some(n) {
                        out.put(b"* ");
                    }
                    out.put(part.role.name().as_bytes());
                    out.put(b" ");
                    out.put(part.name.as_bytes());
                    let mut line = Line::new();
                    self.part_line(&part, &mut line);
                    if !line.as_bytes().is_empty() {
                        out.put(b": ");
                        out.put(line.as_bytes());
                    }
                    out.put(b"\r\n");
                    self.term.write(&mut self.desktop, out.as_bytes())?;
                }
            }
            let mut out = Line::<1024>::new();
            out.put(b"  Taskbar\r\n");
            for n in 0..=self.bar_apps().1 {
                let mut line = Line::new();
                self.bar_part(n, &mut line);
                out.put(if self.helper.bar == Some(n) { b"    * button " } else { b"    button " });
                out.put(line.as_bytes());
                out.put(b"\r\n");
            }
            self.term.write(&mut self.desktop, out.as_bytes())?;
            Ok(())
        }

        /// Have the voice say what the caption shows: what is new in place of
        /// what was, what came to it after it.
        fn voice(&mut self) {
            let Helper { narrator, spoken, .. } = &mut *self.helper;
            let mut speaker = self.speaker.borrow_mut();
            let text = narrator.text();
            if narrator.count() != spoken.0 {
                speaker.say(text);
            } else if let Some(more) = text.get(spoken.1..).filter(|more| !more.is_empty()) {
                speaker.more(more);
            }
            *spoken = (narrator.count(), text.len());
        }

        /// The voice is as WolfSettings says, or silent.
        fn set_voice(&mut self) {
            let ease = self.setup.ease;
            self.helper.narrator.language = ease.language;
            let mut speaker = self.speaker.borrow_mut();
            (speaker.language, speaker.rate, speaker.loud) = (ease.language, ease.rate, ease.loud);
            if !ease.reader {
                speaker.stop();
            }
        }

        /// The caption goes along with the voice, a screenful at a time.
        fn caption_follows(&mut self) -> Result<(), DeskError> {
            let at = {
                let speaker = self.speaker.borrow();
                if !speaker.speaking() || self.helper.spoken.0 != self.helper.shown.0 {
                    return Ok(());
                }
                speaker.around()
            };
            let (cols, rows) = self.helper.caption.grid();
            let page = lines(self.helper.narrator.text(), cols, rows).take_while(|&(from, _)| from <= at).count().saturating_sub(1) / rows;
            if page != self.helper.followed {
                (self.helper.followed, self.helper.shown.1) = (page, page);
                self.show_caption()?;
            }
            Ok(())
        }

        /// Show what the screen reader said last, a screenful at a time.
        fn show_caption(&mut self) -> Result<(), DeskError> {
            let Helper { narrator, caption, shown, followed, .. } = &mut *self.helper;
            if narrator.count() != shown.0 {
                (*shown, *followed) = ((narrator.count(), 0), 0);
            }
            let (cols, rows) = caption.grid();
            let text = narrator.text();
            shown.1 = shown.1.min(lines(text, cols, rows).count().saturating_sub(1) / rows);
            let mut line = Line::<{ 8 * CAPTION_COLS * CAPTION_ROWS }>::new();
            line.put(b"\x1b[?25l\x1b[H\x1b[2J");
            for (n, (from, to)) in lines(text, cols, rows).enumerate().skip(shown.1 * rows) {
                if n == (shown.1 + 1) * rows {
                    line.put(" …".as_bytes());
                    break;
                }
                if n > shown.1 * rows {
                    line.put(b"\x1b[");
                    line.number((n % rows + 1) as u64);
                    line.put(b";1H");
                }
                line.put(&text.as_bytes()[from..to]);
            }
            caption.write(&mut self.desktop, line.as_bytes())?;
            let (_, _, width, height) = self.desktop.bounds(CAPTION_ID)?;
            Ok(self.desktop.changed(CAPTION_ID, Rect { x: 0, y: 0, width, height })?)
        }

        /// Everything the window in use shows, for the screen reader.
        #[inline(never)]
        fn read_all(&mut self) -> Result<(), DeskError> {
            if !self.setup.ease.reader {
                return self.hint(b"The screen reader is off: access reader on");
            }
            let Some(id) = self.focused() else { return Ok(()) };
            self.helper.narrator.restart();
            let mut row_of = |read: &dyn Fn(usize, &mut Line<512>), rows: usize| {
                for row in 0..rows {
                    let mut line = Line::<512>::new();
                    read(row, &mut line);
                    self.helper.narrator.hear(line.as_bytes());
                    self.helper.narrator.hear(b" ");
                }
            };
            match id {
                TERMINAL_ID => row_of(&|row, out| read_row(self.term, row, 0, out), self.term.grid().1),
                EDITOR_ID => row_of(&|row, out| read_row(self.editor_window, row, 0, out), self.editor_window.grid().1),
                SETTINGS_ID => {
                    let (names, screens) = ((self.layout.name().as_bytes(), self.other.name().as_bytes()), self.infos());
                    self.settings.all(names, self.speed, self.audio, self.setup, screens, &mut |bytes| self.helper.narrator.hear(bytes));
                }
                FILES_ID => row_of(&|row, out| read_row(self.files_window, row, 0, out), self.files_window.grid().1),
                MONITOR_ID => row_of(&|row, out| read_row(&self.monitor, row, 0, out), MONITOR_ROWS),
                _ if let Some(slot) = program(id) => {
                    let parts = self.helper.trees[slot].tree().map_or(0, |tree| tree.len());
                    if parts == 0 {
                        self.helper.narrator.hear(self.helper.words[slot].as_bytes());
                    }
                    for n in 0..parts {
                        let Some(part) = self.helper.trees[slot].tree().and_then(|tree| tree.part(n)) else { break };
                        let mut line = Line::<512>::new();
                        self.part_line(&part, &mut line);
                        let mut name = Line::<320>::new();
                        name.put(part.name.as_bytes());
                        name.put(b", ");
                        name.put(self.own(part.role.name()));
                        name.put(b". ");
                        self.helper.narrator.hear(name.as_bytes());
                        self.helper.narrator.hear(line.as_bytes());
                    }
                }
                _ => {}
            }
            self.narrate()
        }

        /// Where the keyboard writes or chooses, on the canvas.
        fn spot(&self) -> Option<Rect> {
            let id = self.focused()?;
            let (x, y, width, _) = self.desktop.bounds(id).ok()?;
            let rect = |x: i32, y: i32, width: u32, height: u32| Rect { x: x.max(0) as u32, y: y.max(0) as u32, width, height };
            let row = |at: usize, (_, ch): (u32, u32), (left, top): (i32, i32)| rect(x + left, y + top + (at as u32 * ch) as i32, width - 2 * left as u32, ch);
            let cursor = |at: Rect| rect(x + at.x as i32, y + at.y as i32, at.width, at.height);
            if let Some(chosen) = self.helper.bar {
                let (x, y, width, height) = self.desktop.bounds(TASKBAR_ID).ok()?;
                let (from, wide) = taskbar::span(chosen, self.bar_apps().1, width);
                return Some(rect(x + from as i32, y, wide, height));
            }
            let spot = match id {
                TERMINAL_ID => cursor(self.term.cursor_at()),
                EDITOR_ID => cursor(self.editor_window.cursor_at()),
                FILES_ID if self.files.asking() => cursor(self.files_window.cursor_at()),
                FILES_ID => {
                    let ((row, col, rows, cols), (cw, ch)) = (self.files.chosen_at()?, self.files_window.cell());
                    rect(x + (col as u32 * cw) as i32, y + (self.files_window.inset.1 + row as u32 * ch) as i32, cols as u32 * cw, rows as u32 * ch)
                }
                SETTINGS_ID => row(self.settings.at(), self.settings_window.cell(), (0, self.settings_window.inset.1 as i32)),
                MONITOR_ID => row(chosen_row(&self.monitor)?, self.monitor.cell(), (0, self.monitor.inset.1 as i32)),
                VIEW_ID => {
                    let (grid, apps, count) = self.view_grid();
                    let (left, top, width, height) = grid.cell(self.view_chosen(&apps[..count])?);
                    rect(x + left, y + top, width, height)
                }
                LAUNCHER_ID => row(chosen_row(&self.helper.launcher_window)?, self.helper.launcher_window.cell(), (INPUT_MARGIN, INPUT_MARGIN)),
                PANEL_ID => row(chosen_row(&self.helper.panel)?, self.helper.panel.cell(), (INPUT_MARGIN, INPUT_MARGIN)),
                QUESTION_ID => row(0, self.helper.question.cell(), (INPUT_MARGIN, INPUT_MARGIN)),
                _ => {
                    let part = self.helper.trees[program(id)?].tree().and_then(|tree| tree.part(tree.focus()?))?;
                    let (left, top, w, h) = part.place;
                    let (_, _, _, height) = self.desktop.bounds(id).ok()?;
                    // Only as much as the window shows of it.
                    let within = |from: i16, long: u16, all: u32| {
                        let end = (i32::from(from) + i32::from(long)).clamp(0, all as i32);
                        let from = i32::from(from).clamp(0, all as i32 - 1);
                        (from, (end - from).max(1) as u32)
                    };
                    let ((left, w), (top, h)) = (within(left, w, width), within(top, h, height));
                    rect(x + left, y + top, w, h)
                }
            };
            // With what an input method offers for it.
            match self.input.target.and_then(|_| self.desktop.bounds(INPUT_ID).ok()) {
                Some((x, y, width, height)) => {
                    let all = rect(x, y, width, height);
                    let (left, top) = (spot.x.min(all.x), spot.y.min(all.y));
                    let (right, bottom) = ((spot.x + spot.width).max(all.x + all.width), (spot.y + spot.height).max(all.y + all.height));
                    Some(Rect { x: left, y: top, width: right - left, height: bottom - top })
                }
                None => Some(spot),
            }
        }

        /// Have the magnifier show what is used: the pointer, or where the
        /// keyboard writes, whichever moved last. A screen without it shows
        /// everything as ever.
        #[inline(never)]
        fn aim(&mut self) -> Result<(), DeskError> {
            let Ease { zoom, look, .. } = self.setup.ease;
            let (mut lenses, mut glasses) = ([None; SCREENS], [None; SCREENS]);
            if zoom != ZOOMS[0] {
                let (px, py) = self.pointer_at();
                let pointer = Rect { x: px as u32, y: py as u32, width: 1, height: 1 };
                let spot = if self.helper.typed { self.spot() } else { None }.unwrap_or(pointer);
                let (across, down) = ((spot.x as i32, (spot.x + spot.width) as i32), (spot.y as i32, (spot.y + spot.height) as i32));
                for (n, (lens, glass)) in lenses.iter_mut().zip(&mut glasses).enumerate() {
                    let Some(on) = self.screen_view(n) else { continue };
                    // A mirror shows what the screen with the bars does.
                    let Some(area) = self.outputs.area(n as u8).or_else(|| self.outputs.area(self.main)) else { continue };
                    let inside = |at: (i32, i32), from: i32, length: u32| (from..from + length as i32).contains(&at.0);
                    let seen = on.view.magnified(zoom);
                    if seen == on.view || !inside(across, area.x, area.w) || !inside(down, area.y, area.h) {
                        continue;
                    }
                    if look != Look::Screen {
                        *glass = lens::glass(look, on.view, (area.x, area.y), zoom, (across.0, down.0, across.1, down.1), self.helper.glass[n]);
                        continue;
                    }
                    let (w, h) = seen.logical_size();
                    let from = self.helper.lens[n].unwrap_or((across.0 - w as i32 / 2, down.0 - h as i32 / 2));
                    *lens = Some((lens::follow(from.0, w, (area.x, area.w), across), lens::follow(from.1, h, (area.y, area.h), down)));
                }
            }
            if glasses != self.helper.glass {
                (self.helper.glass, self.helper.turned) = (glasses, true);
            }
            if lenses != self.helper.lens {
                // Where another part of the canvas is seen, at the same scale,
                // the screen is told by `seen_view`; no other has changed.
                let moved = |(a, b): (&Option<_>, &Option<_>)| a.is_some() == b.is_some();
                if lenses.iter().zip(&self.helper.lens).all(moved) {
                    self.helper.turned = true;
                } else {
                    self.desktop.damage_all();
                }
                self.helper.lens = lenses;
            }
            Ok(())
        }

        /// Left GUI with a key that helps to see, to hear or to get
        /// somewhere without a mouse. Whether it is one.
        #[inline(never)]
        fn help_key(&mut self, usage: u16) -> Result<bool, DeskError> {
            let ease = self.setup.ease;
            let app = self.focused().and_then(app_of).filter(|_| !self.menu_open());
            match usage {
                _ if PLUS.contains(&usage) || MINUS.contains(&usage) => {
                    let zoom = lens::next(ease.zoom, if PLUS.contains(&usage) { 1 } else { -1 });
                    self.change_setup(Setup { ease: Ease { zoom, ..ease }, ..self.setup })?;
                }
                R => self.read_all()?,
                PAGE_DOWN | PAGE_UP if ease.reader => {
                    let page = &mut self.helper.shown.1;
                    *page = if usage == PAGE_UP { page.saturating_sub(1) } else { *page + 1 };
                    self.show_caption()?;
                }
                P if ease.reader => {
                    let mut speaker = self.speaker.borrow_mut();
                    speaker.paused = !speaker.paused && speaker.speaking();
                }
                TAB => self.toggle_view()?,
                L => self.lock_or_say()?,
                N => self.toggle_panel()?,
                V => self.show_clips()?,
                F1 => self.show_keys()?,
                Y => self.to_question()?,
                T => {
                    self.close_view(true)?;
                    self.close_launcher(true)?;
                    self.helper.bar = Some(0);
                }
                LEFT | RIGHT if self.ctrl => self.space_key(usage)?,
                _ if self.ctrl && self.space_digit(usage) => self.space_key(usage)?,
                _ if (DIGIT_1..DIGIT_1 + 5).contains(&usage) => {
                    self.close_launcher(false)?;
                    self.launch(APPS[usize::from(usage - DIGIT_1)])?;
                }
                LEFT | RIGHT | UP | DOWN if self.alt && let Some(app) = app => {
                    let step = |less: u16, more: u16| NUDGE * (i32::from(usage == more) - i32::from(usage == less));
                    if self.shift {
                        return self.stretch(app, step(LEFT, RIGHT) as i64, step(UP, DOWN) as i64).map(|()| true);
                    }
                    self.nudge(app, step(LEFT, RIGHT), step(UP, DOWN))?;
                }
                LEFT | RIGHT if self.shift && let Some(app) = app => self.to_other_screen(app)?,
                LEFT | RIGHT | UP | DOWN if let Some(app) = app => {
                    self.snap_key(app, match usage {
                        LEFT => Way::Left,
                        RIGHT => Way::Right,
                        UP => Way::Up,
                        _ => Way::Down,
                    })?;
                }
                _ => return Ok(false),
            }
            Ok(true)
        }

        /// Tab in a list goes to the next entry and with Shift to the one
        /// before; its release is that key's. Elsewhere it is itself.
        fn tab(&mut self, down: bool) -> u16 {
            if down {
                let list = match self.focused() {
                    Some(SETTINGS_ID | MONITOR_ID | LAUNCHER_ID | PANEL_ID) => true,
                    Some(FILES_ID) => !self.files.asking(),
                    _ => false,
                };
                // WolfFiles has tabs of its own to go through with Ctrl.
                let list = list && !(self.ctrl && self.focused() == Some(FILES_ID));
                self.helper.tab = match (list && self.helper.bar.is_none() && !self.gui, self.shift) {
                    (true, false) => DOWN,
                    (true, true) => UP,
                    (false, _) => TAB,
                };
            }
            self.helper.tab
        }

        /// Whether this key with Left GUI is one of the magnifier's or the
        /// screen reader's, which go nowhere.
        fn helps(&self, usage: u16) -> bool {
            PLUS.contains(&usage) || MINUS.contains(&usage) || self.setup.ease.reader && [P, R, PAGE_UP, PAGE_DOWN].contains(&usage)
        }

        /// A key while the keyboard is on the taskbar. Whether it was for it.
        fn bar_key(&mut self, usage: u16) -> Result<bool, DeskError> {
            let (apps, count) = self.bar_apps();
            let at = self.helper.bar.unwrap_or(0).min(count);
            self.helper.bar = match usage {
                // What helps to see and to hear goes on from here.
                _ if self.gui && self.helps(usage) => return Ok(false),
                TAB if self.shift => Some((at + count) % (count + 1)),
                LEFT | UP => Some((at + count) % (count + 1)),
                RIGHT | DOWN | TAB => Some((at + 1) % (count + 1)),
                ENTER | SPACE => {
                    match apps[..count].get(at) {
                        Some(&app) => self.activate(app)?,
                        None => self.toggle_launcher()?,
                    }
                    None
                }
                ESCAPE => None,
                // Modifiers alone change nothing; other keys are the window's.
                _ if usage >= u16::from(FIRST_MODIFIER) => return Ok(false),
                _ => {
                    self.helper.bar = None;
                    return Ok(false);
                }
            };
            Ok(true)
        }

        /// A key of the number pad while it stands for a mouse: 1 to 9 but 5
        /// move the pointer, faster while held, 5 is the button and 0 holds
        /// it or lets it go.
        #[inline(never)]
        fn pad_key(&mut self, usage: u16, down: bool, screen: &mut dyn Output) -> Result<Outcome, DeskError> {
            let digit = (usage - PAD_1 + 1) as i32;
            let helper = &mut *self.helper;
            helper.typed = false;
            helper.last = match helper.last {
                (last, times) if last == usage && down => (usage, times.saturating_add(1)),
                _ => (if down { usage } else { 0 }, 0),
            };
            let far = [2, 4, 8, 16][usize::from(helper.last.1 / 3).min(3)];
            let before = helper.buttons;
            let (mut dx, mut dy) = (0, 0);
            match (digit, down) {
                (5, _) => helper.buttons = u8::from(down),
                (10, true) => helper.buttons ^= 1,
                (1..=9, true) => (dx, dy) = (((digit - 1) % 3 - 1) * far, (1 - (digit - 1) / 3) * far),
                _ => {}
            }
            let (buttons, mut held) = (helper.buttons, before);
            let repaint = self.pointer(dx, dy, buttons, &mut held, screen)?;
            let (ran, action) = self.take_action();
            Ok(Outcome { repaint, ran, action })
        }

        /// Open an application the shell named, WolfFiles in the folder it
        /// named.
        fn open_app(&mut self, app: App) -> Result<(), DeskError> {
            let id = match app {
                App::Terminal => TERMINAL_ID,
                App::Monitor => MONITOR_ID,
                App::Settings => SETTINGS_ID,
                App::Editor => EDITOR_ID,
                App::Files => {
                    self.files.go_to(self.shell.edit_path());
                    self.show_files()?;
                    FILES_ID
                }
            };
            self.launch(id)
        }

        /// Move a window by some units, as far as it stays in reach.
        fn nudge(&mut self, app: u32, dx: i32, dy: i32) -> Result<(), DeskError> {
            let (x, y, _, _) = self.desktop.bounds(app + FRAME)?;
            self.place(app, x + dx, y + dy)?;
            self.settle(app, false)
        }

        /// Make a window that can change its size larger or smaller by some
        /// units, whole cells of a grid.
        fn stretch(&mut self, app: u32, dx: i64, dy: i64) -> Result<(), DeskError> {
            let on = self.home(app)?;
            if let Some(slot) = program(app) {
                let Some((w, h)) = self.windows.size(slot) else { return Ok(()) };
                self.program_restore[slot] = None;
                let to = |from: u32, by: i64| (i64::from(from) + by).max(1) as u32;
                self.program_resize(slot, on, to(w, dx), to(h, dy))?;
            } else if resizable(app) {
                self.restore[sized(app)] = None;
                let ((cols, rows), (cw, ch)) = (self.grid_of(app), self.cell_of(app));
                let to = |from: usize, by: i64, cell: u32| (from as i64 + by.signum() * by.unsigned_abs().div_ceil(cell.into()) as i64).max(1) as usize;
                self.resize_app(app, on, to(cols, dx, cw), to(rows, dy, ch))?;
            }
            self.settle(app, true)
        }

        /// The size of a window's content: units of a program's, cells of a
        /// grid, or none where it is fixed.
        fn size_of(&self, app: u32) -> (u32, u32) {
            match program(app) {
                Some(slot) => self.windows.size(slot).unwrap_or((0, 0)),
                None if resizable(app) => {
                    let (cols, rows) = self.grid_of(app);
                    (cols as u32, rows as u32)
                }
                None => (0, 0),
            }
        }

        fn set_size(&mut self, app: u32, on: u8, (w, h): (u32, u32)) -> Result<(), DeskError> {
            match program(app) {
                Some(slot) => self.program_resize(slot, on, w, h),
                None if resizable(app) => self.resize_app(app, on, w as usize, h as usize).map(|_| ()),
                None => Ok(()),
            }
        }

        /// The part of a screen a window fills, and where and how large it was
        /// before. One that was moved or resized since fills none.
        fn snapped(&self, app: u32) -> Option<(Zone, Before)> {
            let whole = match program(app) {
                Some(slot) => self.program_restore[slot],
                None if resizable(app) => self.restore[sized(app)].map(|r| (r.x, r.y, r.cols as u32, r.rows as u32)),
                None => None,
            };
            whole.map(|before| (Zone::Whole, before)).or_else(|| {
                let snap = self.helper.snaps[slot(app)]?;
                (self.desktop.bounds(app + FRAME).ok()? == snap.at).then_some((snap.zone, snap.before))
            })
        }

        /// It fills no part of the screen any more.
        fn unsnap(&mut self, app: u32) {
            self.helper.snaps[slot(app)] = None;
            match program(app) {
                Some(slot) => self.program_restore[slot] = None,
                None if resizable(app) => self.restore[sized(app)] = None,
                None => {}
            }
        }

        /// Have a window fill a part of a screen (ADR-0493), or stand at its
        /// outer corner if it is smaller: a grid has whole cells, and some
        /// windows one size. It came from the corner `from`.
        #[inline(never)]
        fn snap(&mut self, app: u32, on: u8, zone: Zone, (x, y): (i32, i32)) -> Result<(), DeskError> {
            if zone == Zone::Whole && !resizable(app) {
                return Ok(());
            }
            let before = self.snapped(app).map_or_else(|| { let (w, h) = self.size_of(app); (x, y, w, h) }, |(_, before)| before);
            self.unsnap(app);
            let (left, top, w, h) = zone.of(self.work(on));
            self.place(app, left, top)?;
            let (cw, ch) = window_frame::inner_resizable(w, h);
            let size = match program(app) {
                None if zone == Zone::Whole => { let (cols, rows) = self.fit(app, on); (cols as u32, rows as u32) }
                None => { let ((cw, ch), cell) = (self.for_text(app, (cw, ch)), self.cell_of(app)); (cw / cell.0, ch / cell.1) }
                Some(_) => (cw, ch),
            };
            self.set_size(app, on, size)?;
            let (_, _, fw, fh) = self.desktop.bounds(app + FRAME)?;
            let (right, bottom) = zone.ends();
            let to = (if right { left + w as i32 - fw as i32 } else { left }, if bottom { top + h as i32 - fh as i32 } else { top });
            self.place(app, to.0, to.1.max(self.work(on).1))?;
            if zone == Zone::Whole {
                let (x, y, w, h) = before;
                match program(app) {
                    Some(slot) => self.program_restore[slot] = Some(before),
                    None => self.restore[sized(app)] = Some(Restore { x, y, cols: w as usize, rows: h as usize }),
                }
            } else {
                self.helper.snaps[slot(app)] = Some(Snap { zone, at: self.desktop.bounds(app + FRAME)?, before });
            }
            self.focus_app(app)
        }

        /// Left GUI with an arrow.
        #[inline(never)]
        fn snap_key(&mut self, app: u32, way: Way) -> Result<(), DeskError> {
            match snap::next(self.snapped(app).map(|(zone, _)| zone), way) {
                Next::To(zone) => {
                    let (on, (x, y, _, _)) = (self.home(app)?, self.desktop.bounds(app + FRAME)?);
                    self.snap(app, on, zone, (x, y))
                }
                Next::Back => self.unsnap_to_before(app),
                Next::Aside => self.hide(app),
            }
        }

        /// A window goes along with the pointer. One that fills a part of the
        /// screen first takes its own size again, once it is really moved.
        #[inline(never)]
        fn drag_move(&mut self, mut drag: Drag) -> Result<(), DeskError> {
            let (px, py) = self.router.pointer();
            if let Some((_, (from_x, from_y, w, h))) = self.snapped(drag.app) {
                let (x, y, wide, _) = self.desktop.bounds(drag.app + FRAME)?;
                if (px - x - drag.grab.0).abs().max((py - y - drag.grab.1).abs()) < AWAY {
                    return Ok(());
                }
                let on = self.home(drag.app)?;
                self.unsnap(drag.app);
                self.set_size(drag.app, on, (w, h))?;
                // Held at the same part of its title bar.
                let (_, _, now, _) = self.desktop.bounds(drag.app + FRAME)?;
                drag.grab.0 = (i64::from(drag.grab.0) * i64::from(now) / i64::from(wide.max(1))) as i32;
                drag.from = (from_x, from_y);
                self.drag = Some(drag);
            }
            self.place(drag.app, px - drag.grab.0, py - drag.grab.1)?;
            let on = self.outputs.locate(px, py).map_or(self.main, |on| on.connector);
            let zone = self.outputs.area(on)
                .and_then(|area| Zone::at((px, py), (area.x, area.y, area.w, area.h)))
                .filter(|&zone| zone != Zone::Whole || resizable(drag.app));
            self.outline(zone.map(|zone| (on, zone)))
        }

        /// Show where a window goes if it is let go now.
        fn outline(&mut self, to: Option<(u8, Zone)>) -> Result<(), DeskError> {
            if self.helper.snap_to == to {
                return Ok(());
            }
            self.helper.snap_to = to;
            let Some((on, zone)) = to else {
                return SNAP_IDS.into_iter().try_for_each(|id| Ok(self.desktop.set_hidden(id, true)?));
            };
            self.end_glide()?;
            self.strips(zone.of(self.work(on)))
        }

        /// Have the outline there.
        fn strips(&mut self, (x, y, w, h): Area) -> Result<(), DeskError> {
            let (right, bottom) = (x + w.saturating_sub(STRIP) as i32, y + h.saturating_sub(STRIP) as i32);
            for (id, (x, y, w, h)) in SNAP_IDS.into_iter().zip([(x, y, w, STRIP), (x, bottom, w, STRIP), (x, y, STRIP, h), (right, y, STRIP, h)]) {
                // Hidden, only where it was and where it comes is painted.
                self.desktop.set_hidden(id, true)?;
                self.desktop.resize_painted(id, w, h)?;
                self.desktop.move_to(id, x, y)?;
                self.desktop.set_hidden(id, false)?;
                self.desktop.raise_all(&[id])?;
            }
            Ok(())
        }

        /// See which window came, went or took another part of the screen since
        /// the last time. If it is one, an outline is seen to go that way
        /// (ADR-0501); all of a desktop's windows just are there.
        #[inline(never)]
        fn see_moves(&mut self) -> Result<(), DeskError> {
            let (mut only, mut count) = (None, 0);
            for app in APPS {
                let now = match self.desktop.hidden(app)? {
                    true => None,
                    false => Some((self.desktop.bounds(app + FRAME)?, self.snapped(app).is_some())),
                };
                let before = core::mem::replace(&mut self.helper.stood[slot(app)], now);
                let going = match (before, now) {
                    (Some((from, was)), Some((to, is))) if was != is || is && from != to => Some((Some(from), Some(to))),
                    (None, Some((to, _))) => Some((None, Some(to))),
                    (Some((from, _)), None) => Some((Some(from), None)),
                    _ => None,
                };
                if let Some((from, to)) = going {
                    (only, count) = (Some((app, from, to)), count + 1);
                }
            }
            let (Some((app, from, to)), 1) = (only, count) else { return Ok(()) };
            let busy = self.drag.is_some() || self.helper.snap_to.is_some() || self.helper.view.is_some() || self.trying.is_some() || self.helper.sliding.is_some();
            if self.setup.ease.calm || busy || self.helper.motion.still() {
                return Ok(());
            }
            let (apps, count) = self.bar_apps();
            let (bx, by, width, height) = self.desktop.bounds(TASKBAR_ID)?;
            let button = apps[..count].iter().position(|&own| own == app).map(|n| {
                let (x, w) = taskbar::span(n, count, width);
                (bx + x as i32, by, w, height)
            });
            if let (Some(from), Some(to)) = (from.or(button), to.or(button)) {
                self.end_glide()?;
                self.helper.glide = Some(Glide::new(from, to, self.now));
                if self.helper.motion.begin(app) {
                    // The card stands for it until it is there.
                    self.helper.veiled = (self.desktop.hidden(app) == Ok(false)).then_some(app);
                    self.card(from)?;
                }
            }
            Ok(())
        }

        /// How far from its place a window is drawn, while its desktop comes
        /// in.
        fn aside(&self, app: u32) -> i32 {
            match self.helper.sliding {
                Some((on, slip)) if self.home(app).is_ok_and(|home| home == on) => slip.by,
                _ => 0,
            }
        }

        /// Have the card there that a window on its way is drawn as.
        fn card(&mut self, (x, y, w, h): Area) -> Result<(), DeskError> {
            let id = SNAP_IDS[0];
            self.desktop.set_hidden(id, true)?;
            self.desktop.resize_painted(id, w, h)?;
            self.desktop.move_to(id, x, y)?;
            self.desktop.set_hidden(id, false)?;
            Ok(self.desktop.raise_all(&[id])?)
        }

        /// Nothing is on its way any more: what it stood for is seen.
        fn end_glide(&mut self) -> Result<(), DeskError> {
            if self.helper.glide.take().is_none() {
                return Ok(());
            }
            SNAP_IDS.into_iter().try_for_each(|id| self.desktop.set_hidden(id, true))?;
            self.helper.motion.over();
            if let Some(app) = self.helper.veiled.take() {
                for id in [app + FRAME, app] {
                    let (_, _, width, height) = self.desktop.bounds(id)?;
                    self.desktop.changed(id, Rect { x: 0, y: 0, width, height })?;
                }
                self.desktop.set_margin(app + FRAME, 0)?;
                self.set_margins()?;
            }
            Ok(())
        }

        /// A desktop comes in from the side it is at.
        fn slide_in(&mut self, screen: u8, after: bool) {
            if self.setup.ease.calm || !self.helper.motion.cards() {
                return;
            }
            let wide = self.outputs.area(screen).map_or(0, |area| area.w as i32 / 8);
            self.helper.sliding = Some((screen, Slip::new(if after { wide } else { -wide }, self.now)));
            self.desktop.damage_all();
        }

        /// Show what moves by itself where it is at `now`.
        #[inline(never)]
        pub fn step_motion(&mut self, now: u64, screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            if self.count_down() {
                return self.compose(screen);
            }
            self.helper.motion.follow();
            if let Some((app, at)) = self.helper.rests
                && at != 0
                && now >= at
            {
                self.show_preview(app)?;
                return self.compose(screen);
            }
            if let Some((on, mut slip)) = self.helper.sliding {
                match slip.step(now) {
                    Some(true) => self.helper.sliding = Some((on, slip)),
                    Some(false) => {
                        self.helper.sliding = None;
                        self.helper.motion.over();
                    }
                    None => return Ok(None),
                }
                self.helper.motion.seen();
                self.desktop.damage_all();
                return self.compose(screen);
            }
            let Some(glide) = self.helper.glide.as_mut() else { return Ok(None) };
            match glide.step(now) {
                Step::Rest => return Ok(None),
                Step::At(area) => {
                    self.helper.motion.seen();
                    if self.helper.motion.carded() { self.card(area)? } else { self.strips(area)? }
                }
                Step::Over => self.end_glide()?,
            }
            self.compose(screen)
        }

        /// The button went up over a window that was moved.
        #[inline(never)]
        fn drop_window(&mut self, app: u32, from: (i32, i32)) -> Result<(), DeskError> {
            let to = self.helper.snap_to;
            self.outline(None)?;
            match to {
                Some((on, zone)) => self.snap(app, on, zone, from),
                // Pressed only: it fills what it did.
                None if self.snapped(app).is_some() => Ok(()),
                None => self.settle(app, false),
            }
        }

        /// Move a window to the other screen, as far from its corner.
        fn to_other_screen(&mut self, app: u32) -> Result<(), DeskError> {
            let on = self.home(app)?;
            let Some(other) = (0..SCREENS as u8).find(|&n| n != on && self.outputs.area(n).is_some()) else { return Ok(()) };
            if resizable(app) && self.is_maximized(app) {
                self.toggle_maximize(app)?;
            }
            let ((x, y, _, _), from, to) = (self.desktop.bounds(app + FRAME)?, self.work(on), self.work(other));
            self.place(app, x - from.0 + to.0, y - from.1 + to.1)?;
            self.settle_on(app, other, true)
        }

        /// After a window was moved: no larger than the screen it is on now
        /// has room for, and `whole` on it, or at least with enough of its
        /// title bar to take hold of.
        fn settle(&mut self, app: u32, whole: bool) -> Result<(), DeskError> {
            let on = self.home(app)?;
            self.settle_on(app, on, whole)
        }

        fn settle_on(&mut self, app: u32, on: u8, whole: bool) -> Result<(), DeskError> {
            if let Some(slot) = program(app) {
                if let Some((w, h)) = self.windows.size(slot) {
                    self.program_resize(slot, on, w, h)?;
                }
            } else if resizable(app) {
                let (cols, rows) = self.grid_of(app);
                self.resize_app(app, on, cols, rows)?;
            }
            let (left, top, w0, h0) = self.work(on);
            let (x, y, w, h) = self.desktop.bounds(app + FRAME)?;
            let (right, bottom) = (left + w0 as i32, top + h0 as i32);
            const HOLD: i32 = 64;
            let to = if whole {
                (x.clamp(left, (right - w as i32).max(left)), y.clamp(top, (bottom - h as i32).max(top)))
            } else {
                // Another screen may show the rest of it.
                let bounds = self.outputs.bounds().map_or((left, right), |all| (all.x, all.x + all.w as i32));
                (x.clamp(bounds.0 + HOLD - w as i32, bounds.1 - HOLD), y.clamp(top, bottom - window_frame::TITLE_H as i32))
            };
            if to != (x, y) { self.place(app, to.0, to.1) } else { Ok(()) }
        }

        /// The launcher's row at `y` units below its window's top.
        fn launcher_row(&self, y: i32) -> usize {
            (y - INPUT_MARGIN).max(0) as usize / self.helper.launcher_window.cell().1 as usize
        }

        /// Redraw the frames when the focused application changed.
        fn frames(&mut self) -> Result<(), DeskError> {
            let now = self.focused().and_then(app_of);
            if now == self.active {
                return Ok(());
            }
            // A program hears its window gain or lose the keyboard.
            for (app, focused) in [(self.active, false), (now, true)] {
                if let Some(slot) = app.and_then(program) {
                    self.windows.push(slot, app_windows::Event::focus(focused, self.program_keys.held()));
                }
            }
            for app in APPS {
                let (_, _, width, height) = self.desktop.bounds(app + FRAME)?;
                if self.active == Some(app) || now == Some(app) {
                    // What is in the frame stays as it is.
                    for (x, y, width, height) in window_frame::around(width, height) {
                        self.desktop.changed(app + FRAME, Rect { x, y, width, height })?;
                    }
                }
            }
            self.active = now;
            Ok(())
        }

        /// Light the button the pointer is on, on a frame or the taskbar;
        /// none while something is held.
        fn light(&mut self) -> Result<(), DeskError> {
            let (px, py) = self.router.pointer();
            let mut lit = (0, 0);
            if self.drag.is_none()
                && let Some(id) = self.desktop.hit(px, py)
            {
                let (x, y, w, h) = self.desktop.bounds(id)?;
                let (x, y) = (px - x, py - y);
                let button = match id {
                    TASKBAR_ID if taskbar::on_start(x, y, w) => Some(self.bar_apps().1),
                    TASKBAR_ID => taskbar::button_at(x, y, self.bar_apps().1, self.width),
                    _ => id.checked_sub(FRAME).filter(|app| APPS.contains(app)).and_then(|app| {
                        let part = if resizable(app) { window_frame::part_resizable(x, y, w, h) } else { window_frame::part(x, y, w, h) };
                        BUTTONS.iter().position(|&button| Some(button) == part)
                    }),
                };
                lit = button.map_or((0, 0), |button| (id, button));
            }
            let before = core::mem::replace(&mut self.helper.lit, lit);
            if before != lit {
                for id in [before.0, lit.0] {
                    if id != 0 {
                        let (_, _, width, height) = self.desktop.bounds(id)?;
                        self.desktop.changed(id, Rect { x: 0, y: 0, width, height: height.min(taskbar::HEIGHT) })?;
                    }
                }
            }
            Ok(())
        }

        /// The applications the taskbar has buttons for, in order: the
        /// desktop's own, then each program window open, as many as fit.
        fn bar_apps(&self) -> ([u32; APPS.len()], usize) {
            let room = taskbar::capacity(self.width).min(APPS.len());
            let mut apps = [TERMINAL_ID; APPS.len()];
            let mut count = 0;
            for app in APPS {
                if count < room && (program(app).is_none() && self.setup.off_bar & 1 << slot(app) == 0 || self.running[slot(app)]) {
                    apps[count] = app;
                    count += 1;
                }
            }
            (apps, count)
        }

        /// Redraw the taskbar when an application's state changed.
        fn taskbar(&mut self) -> Result<(), DeskError> {
            let states = APPS.map(|app| self.state(app));
            let (open, chosen) = (self.launcher_open(), self.helper.bar);
            if self.shown == Some((states, open, chosen)) {
                return Ok(());
            }
            self.desktop.changed(TASKBAR_ID, Rect { x: 0, y: 0, width: self.width, height: taskbar::HEIGHT })?;
            self.shown = Some((states, open, chosen));
            Ok(())
        }

        /// Where all of a screen is magnified the pointer goes as far on the screen as ever,
        /// not that much further.
        fn slowed(&mut self, dx: i32, dy: i32) -> (i32, i32) {
            let zoom = i64::from(self.setup.ease.zoom);
            if self.helper.lens == [None; SCREENS] {
                self.helper.rest = (0, 0);
                return (dx, dy);
            }
            let slow = |by: i32, rest: &mut i32| {
                let all = i64::from(by) * 100 + i64::from(*rest);
                *rest = (all % zoom) as i32;
                (all / zoom) as i32
            };
            (slow(dx, &mut self.helper.rest.0), slow(dy, &mut self.helper.rest.1))
        }

        /// One relative pointer movement and the buttons now held. A press
        /// on a window raises and focuses its application; a press on a
        /// title bar, or with Left GUI held, starts moving it; the title
        /// bar's buttons minimise or close it, and the taskbar's launch,
        /// bring back, focus or minimise. Motion is scaled by the pointer
        /// speed WolfSettings chose.
        pub fn pointer(
            &mut self,
            dx: i32,
            dy: i32,
            buttons: u8,
            held: &mut u8,
            screen: &mut dyn Output,
        ) -> Result<Option<Rect>, DeskError> {
            let (dx, dy) = self.slowed(dx.saturating_mul(self.speed.into()), dy.saturating_mul(self.speed.into()));
            let event = if dx == 0 && dy == 0 {
                None
            } else if self.second.is_none() {
                Some(Event::PointerBy { dx, dy })
            } else {
                // Screens of different heights leave corners of the
                // canvas that neither shows.
                let from = self.router.pointer();
                let to = (from.0.saturating_add(dx), from.1.saturating_add(dy));
                let (x, y) = self.outputs.pointer(from, to).unwrap_or(from);
                Some(Event::PointerTo { x, y })
            };
            self.steer(event, buttons, held, screen)
        }

        /// The pointer put at one 32768th of the first screen's glass each
        /// way, as a tablet has it, whichever way the screen is turned.
        #[cfg(any(test, protected_desktop))]
        pub fn pointer_at_glass(
            &mut self,
            (x, y): (u16, u16),
            buttons: u8,
            held: &mut u8,
            screen: &mut dyn Output,
        ) -> Result<Option<Rect>, DeskError> {
            let to = self.sizes()[0].zip(self.screen_view(0)).map(|((width, height), on)| {
                let along = |at: u16, size: u64| (u64::from(at) * size >> 15) as u32;
                let (x, y) =
                    on.turn.shown((width as u32, height as u32), on.inset, (along(x, width), along(y, height)));
                let (wide, high) = on.view.logical_size();
                let part = |at: i32, size: u32| on.view.unit(at).clamp(0, size as i32 - 1);
                (on.left + part(x, wide), on.top + part(y, high))
            });
            let event = to.filter(|&to| to != self.router.pointer()).map(|(x, y)| Event::PointerTo { x, y });
            self.steer(event, buttons, held, screen)
        }

        /// Follow the pointer to where `event` takes it, then the buttons.
        fn steer(
            &mut self,
            event: Option<Event>,
            buttons: u8,
            held: &mut u8,
            screen: &mut dyn Output,
        ) -> Result<Option<Rect>, DeskError> {
            let buttons = self.setup.habits.buttons(buttons);
            if let Some(event) = event {
                self.helper.typed = false;
                if self.helper.asking.is_some() {
                    // It moves over windows nobody sees.
                    self.router.handle(&mut self.desktop, event)?;
                    return self.asking_press(buttons, held, screen);
                }
                let moved = self.router.handle(&mut self.desktop, event)?;
                if let Some(Delivery::Pointer { id, x, y, buttons }) = moved {
                    match program(id) {
                        Some(slot) => {
                            self.windows.push_motion(slot, app_windows::Event::pointer(x, y, buttons));
                        }
                        None if buttons & 1 != 0 && self.router.captured() == Some(id) => self.own_drag(id, x, y)?,
                        None => {}
                    }
                }
                match self.drag {
                    Some(drag) if drag.resize => self.drag_resize(drag)?,
                    Some(drag) => self.drag_move(drag)?,
                    None => self.hover()?,
                }
            }
            if self.helper.asking.is_some() {
                return self.asking_press(buttons, held, screen);
            }
            let changed = *held ^ buttons;
            let mut pressed = false;
            for button in 0..3u8 {
                if changed & (1 << button) == 0 {
                    continue;
                }
                let down = buttons & (1 << button) != 0;
                if down {
                    self.gui_tap = false;
                    self.helper.bar = None;
                    self.helper.listen = self.now + LISTEN_TICKS;
                }
                if button == 0 && !down && self.helper.board.release() {
                    self.show_board(true)?;
                    continue;
                }
                if button == 0 && down && *held == 0 && self.desk_press()? {
                    continue;
                }
                if button == 1 && down && *held == 0 && self.about_at(self.router.pointer())? {
                    continue;
                }
                if button == 0 && !down && let Some(app) = self.helper.view.as_mut().and_then(|view| view.held.take()) {
                    self.view_release(app)?;
                    continue;
                }
                if button == 0 && !down && let Some(drag) = self.drag.take() {
                    if !drag.resize {
                        self.drop_window(drag.app, drag.from)?;
                    }
                    continue;
                }
                pressed |= down;
                let press = self.router.handle(&mut self.desktop, Event::Button { button, down })?;
                if let Some(Delivery::Button { id, x, y, button, down }) = press {
                    match program(id) {
                        Some(slot) => {
                            self.editor.clip().pressed(slot as u32, false);
                            self.windows.push(slot, app_windows::Event::button(x, y, button, down, buttons));
                        }
                        None => self.own_button(id, (x, y), button, down)?,
                    }
                }
            }
            *held = buttons;
            if pressed {
                // The router raised the window pressed; its frame comes along.
                if let Some(app) = self.focused().and_then(app_of) {
                    self.raise(app)?;
                }
            }
            self.after()?;
            self.compose(screen)
        }

        /// Steps of the wheel, positive towards the user, for the window
        /// under the pointer; the focus stays where it is. The desktop's own
        /// windows go on as with the arrow keys, and a program is told. What
        /// changed is shown with the pointer movement that comes with it.
        pub fn wheel(&mut self, dy: i32) -> Result<(), DeskError> {
            if self.trying.is_some() || self.drag.is_some() || self.helper.asking.is_some() {
                return Ok(());
            }
            let dy = if self.setup.habits.paper { dy.saturating_neg() } else { dy };
            let Some(Delivery::Wheel { id, x, y, dy }) = self.router.handle(&mut self.desktop, Event::Wheel { dy })? else {
                return Ok(());
            };
            self.gui_tap = false;
            if let Some(slot) = program(id) {
                self.windows.push_motion(slot, app_windows::Event::wheel(x, y, dy, self.router.buttons()));
                return Ok(());
            }
            let usage = if dy < 0 { UP } else { DOWN };
            let steps = dy.unsigned_abs().min(WHEEL_MOST);
            match id {
                TERMINAL_ID => {
                    let (x, ..) = self.desktop.bounds(TERMINAL_ID)?;
                    let pane = self.pane_at(self.router.pointer().0 - x);
                    self.in_tab(pane, |desk| desk.term.look_back(&mut desk.desktop, -((steps * WHEEL_LINES) as isize * dy.signum() as isize)))?
                }
                FILES_ID => {
                    self.files.scroll((steps * WHEEL_LINES) as i32 * dy.signum());
                    self.show_files()?;
                }
                EDITOR_ID => {
                    for _ in 0..steps * WHEEL_LINES {
                        let _ = self.editor.input(if dy < 0 { b"\x1b[A" } else { b"\x1b[B" });
                    }
                    self.show_editor()?;
                }
                SETTINGS_ID => {
                    for _ in 0..steps {
                        let _ = self.settings.key(usage, true, self.speed, self.audio, self.setup.ease);
                    }
                    self.show_settings()?;
                }
                MONITOR_ID => {
                    for _ in 0..steps {
                        self.monitor_key(usage)?;
                    }
                }
                PANEL_ID => {
                    for _ in 0..steps {
                        self.panel_key(usage)?;
                    }
                }
                LAUNCHER_ID => {
                    for _ in 0..steps {
                        let _ = self.helper.menu.key(usage, true);
                    }
                    self.show_launcher()?;
                }
                _ => {}
            }
            Ok(())
        }

        /// The menu's entry under the pointer is the chosen one.
        fn hover(&mut self) -> Result<(), DeskError> {
            let (px, py) = self.router.pointer();
            self.rest((px, py))?;
            if self.helper.view.is_some_and(|view| view.held.is_none()) && self.desktop.hit(px, py) == Some(VIEW_ID) {
                let (x, y, ..) = self.desktop.bounds(VIEW_ID)?;
                let (grid, apps, _) = self.view_grid();
                self.view_choose(grid.at((px - x, py - y)).map(|n| apps[n]));
            } else if self.helper.view.is_some() {
                let (x, y, width, _) = self.desktop.bounds(VIEW_ID)?;
                let over = overview::space_at((px - x, py - y), self.boxes(), width);
                if let Some(view) = &mut self.helper.view {
                    view.over = over;
                }
            }
            if self.menu_open() && self.desktop.hit(px, py) == Some(LAUNCHER_ID) {
                let (_, top, _, _) = self.desktop.bounds(LAUNCHER_ID)?;
                if self.helper.menu.point(self.launcher_row(py - top)) {
                    self.show_launcher()?;
                }
            }
            Ok(())
        }

        /// Whose button of the taskbar the pointer is on now: once it stays
        /// there, its window is shown small above it, and another's at once.
        fn rest(&mut self, (px, py): (i32, i32)) -> Result<(), DeskError> {
            let free = self.desktop.hit(px, py) == Some(TASKBAR_ID) && self.helper.view.is_none() && self.launched_from.is_none() && !self.setup.ease.reader;
            let on = if free {
                let (x, y, ..) = self.desktop.bounds(TASKBAR_ID)?;
                let (apps, count) = self.bar_apps();
                taskbar::button_at(px - x, py - y, count, self.width).map(|n| apps[n]).filter(|&app| self.running[slot(app)])
            } else {
                None
            };
            match (self.helper.rests, on) {
                (Some((was, _)), Some(app)) if was == app => Ok(()),
                (Some((_, 0)), Some(app)) => self.show_preview(app),
                (_, Some(app)) => {
                    self.helper.rests = Some((app, self.now + REST_TICKS));
                    Ok(())
                }
                (_, None) => self.close_preview(),
            }
        }

        fn close_preview(&mut self) -> Result<(), DeskError> {
            match self.helper.rests.take() {
                Some((_, 0)) => Ok(self.desktop.set_hidden(PREVIEW_ID, true)?),
                _ => Ok(()),
            }
        }

        /// How large a window's picture is, in hundredths.
        fn preview_percent(&self, (width, height): (u32, u32)) -> u32 {
            (PREVIEW.0 * 100 / width.max(1)).min(PREVIEW.1 * 100 / height.max(1)).clamp(1, 100)
        }

        #[inline(never)]
        fn show_preview(&mut self, app: u32) -> Result<(), DeskError> {
            let (apps, count) = self.bar_apps();
            let Some(n) = apps[..count].iter().position(|&own| own == app) else { return self.close_preview() };
            let (_, _, wide, high) = self.desktop.bounds(app)?;
            let percent = self.preview_percent((wide, high));
            let (w, h) = ((wide * percent / 100).max(PREVIEW.0 / 2) + 2 * PREVIEW_PAD, high * percent / 100 + PREVIEW_NAME + PREVIEW_PAD);
            let (bx, by, bar, _) = self.desktop.bounds(TASKBAR_ID)?;
            let (at, button) = taskbar::span(n, count, self.width);
            let x = ((at + button / 2) as i32 - w as i32 / 2).min(bar as i32 - w as i32 - 4).max(4);
            self.desktop.set_hidden(PREVIEW_ID, true)?;
            self.desktop.resize_painted(PREVIEW_ID, w, h)?;
            self.desktop.move_to(PREVIEW_ID, bx + x, by - h as i32 - 6)?;
            self.desktop.set_hidden(PREVIEW_ID, false)?;
            self.desktop.raise_all(&[PREVIEW_ID])?;
            self.helper.rests = Some((app, 0));
            Ok(())
        }

        /// The name of the window, and what it shows.
        #[inline(never)]
        fn paint_preview(&self, (w, h): (u32, u32), painter: &mut Painter<'_, '_>) {
            let (Some((app, _)), style) = (self.helper.rests, self.style()) else { return };
            let (t, pad) = (style.tokens(), PREVIEW_PAD as i32);
            let Ok((left, top, ..)) = self.desktop.bounds(PREVIEW_ID) else { return };
            let Ok((_, _, wide, high)) = self.desktop.bounds(app) else { return };
            painter.round(0, 0, w, h, style.corner(), t.raised);
            painter.ring(0, 0, w, h, style.corner(), (1, t.line));
            icon(app).draw(painter, (pad, (PREVIEW_NAME as i32 - 14) / 2), 14, (t.ink, style.accent()));
            window_frame::words(painter, (pad + 20, 0), PREVIEW_NAME, w.saturating_sub(2 * PREVIEW_PAD + 20), label(self.windows, app), Letters { em: STATUS_EM, colour: t.ink, bold: true });
            let percent = self.preview_percent((wide, high));
            let (pw, ph) = (wide * percent / 100, high * percent / 100);
            let (px, py) = ((w - pw) as i32 / 2, PREVIEW_NAME as i32);
            painter.outline(px - 1, py - 1, pw + 2, ph + 2, t.line);
            painter.enter(left + px, top + py, pw, ph);
            painter.shrink(percent as u16);
            painter.fill(0, 0, wide, high, t.surface);
            self.paint_content(app, wide, high, painter);
        }

        /// A primary press the desk handles itself, on a frame or the
        /// taskbar. Returns whether the press was taken.
        fn desk_press(&mut self) -> Result<bool, DeskError> {
            self.close_preview()?;
            let (px, py) = self.router.pointer();
            let Some(id) = self.desktop.hit(px, py) else {
                self.close_launcher(true)?;
                self.helper.screen = self.outputs.locate(px, py).map(|on| on.connector);
                return Ok(false);
            };
            let (wx, wy, ww, wh) = self.desktop.bounds(id)?;
            if id == BOARD_ID {
                if let Some(key) = screen_keys::at((px - wx, py - wy), ww, wh)
                    && self.helper.board.press(key)
                    && self.setup.ease.board == screen_keys::Show::On
                {
                    let ease = Ease { board: screen_keys::Show::Auto, ..self.setup.ease };
                    self.change_setup(Setup { ease, ..self.setup })?;
                }
                self.board_changed()?;
                self.show_board(true)?;
                return Ok(true);
            }
            if id == VIEW_ID {
                self.view_press((px - wx, py - wy), ww)?;
                return Ok(true);
            }
            self.close_view(true)?;
            if id == INPUT_ID {
                let row = ((py - wy - INPUT_MARGIN).max(0) / self.input.window.cell().1 as i32) as usize;
                if let Some(digit) = row.checked_sub(1).and_then(|at| char::from_digit(at as u32 + 1, 10)) {
                    self.input_stroke(Stroke::Char(digit))?;
                }
                return Ok(true);
            }
            if id == PANEL_ID {
                self.panel_press(py - wy, false)?;
                return Ok(true);
            }
            if id == QUESTION_ID {
                self.question_press(px - wx - INPUT_MARGIN, py - wy - INPUT_MARGIN)?;
                return Ok(true);
            }
            if id == STATUS_ID && taskbar::on_signs(px - wx, ww, self.helper.signs) {
                self.toggle_panel()?;
                return Ok(true);
            }
            if id == LAUNCHER_ID {
                let row = self.launcher_row(py - wy);
                let col = (px - wx - INPUT_MARGIN).max(0) as usize / self.helper.launcher_window.cell().0 as usize;
                match self.helper.menu.click(row, col) {
                    Choice::Chosen(entry) => self.pending = self.choose(entry)?,
                    Choice::Moved => self.show_launcher()?,
                    _ => {}
                }
                return Ok(true);
            }
            if id == TASKBAR_ID && taskbar::on_start(px - wx, py - wy, ww) {
                self.toggle_launcher()?;
                return Ok(true);
            }
            // A press anywhere else closes the launcher first.
            self.close_launcher(true)?;
            if id == TASKBAR_ID {
                let (apps, count) = self.bar_apps();
                if let Some(index) = taskbar::button_at(px - wx, py - wy, count, self.width) {
                    self.activate(apps[index])?;
                }
                return Ok(true);
            }
            let Some(app) = id.checked_sub(FRAME).filter(|app| APPS.contains(app)) else {
                return Ok(false);
            };
            let part = if resizable(app) {
                window_frame::part_resizable(px - wx, py - wy, ww, wh)
            } else {
                window_frame::part(px - wx, py - wy, ww, wh)
            };
            match part {
                Some(Part::Minimize) => self.hide(app)?,
                Some(Part::Maximize) => self.toggle_maximize(app)?,
                Some(Part::Close) => self.close_button(app)?,
                Some(Part::Title) if app == TERMINAL_ID && self.tab_press(px - wx, ww)? => {}
                Some(Part::Title) => {
                    self.drag = Some(Drag { app, grab: (px - wx, py - wy), from: (wx, wy), resize: false });
                    self.focus_app(app)?;
                }
                Some(Part::Resize) => {
                    // A resized window fills no part of the screen.
                    self.unsnap(app);
                    let corner = (wx + ww as i32, wy + wh as i32);
                    self.drag = Some(Drag { app, grab: (px - corner.0, py - corner.1), from: (wx, wy), resize: true });
                    self.focus_app(app)?;
                }
                Some(Part::Border) | None => self.focus_app(app)?,
            }
            Ok(true)
        }

        /// Whether a resizable application is maximised now.
        fn is_maximized(&self, app: u32) -> bool {
            match program(app) {
                Some(slot) => self.program_restore[slot].is_some(),
                None => self.restore[sized(app)].is_some(),
            }
        }

        /// A key for a program window: the usage, up or down, and the text
        /// it types on the chosen layout, queued for the program.
        fn program_key(&mut self, app: u32, code: u32, down: bool) {
            let Some(slot) = program(app) else { return };
            let Ok(usage) = u16::try_from(code) else { return };
            let first = self.program_keys.key(usage, down);
            let second = self.program_keys.pending();
            let mut text = [0u8; 8];
            let mut n = 0;
            for (key, mods) in first.into_iter().chain(second) {
                let bytes = encode(key, mods, false);
                for &b in bytes.as_bytes() {
                    if n < text.len() {
                        text[n] = b;
                        n += 1;
                    }
                }
            }
            if down {
                // Ctrl+V, or Shift+Insert.
                let paste = text[..n] == [CTRL_V] || (usage == INSERT && self.shift && !self.ctrl);
                self.editor.clip().pressed(slot as u32, paste);
            }
            self.windows.push(slot, app_windows::Event::key(usage, down, self.program_keys.held(), &text[..n]));
        }

        /// What sets the text of programs' windows; without it only plain
        /// letters show, at their own size.
        pub fn set_glyphs(&mut self, glyphs: &'a RefCell<Glyphs<'static>>) {
            self.glyphs = Some(glyphs);
            // With a font for them the terminal's cells are larger.
            self.even = glyphs.borrow().type_setter.as_ref().is_some_and(|setter| setter.has_even('a'));
        }

        /// How many pixels to a hundred units a program window of this size
        /// has: as many as the finest screen, or less where its buffer has
        /// no room for that (ADR-0457).
        fn detail(&self, width: u32, height: u32) -> u16 {
            let finest = (0..SCREENS).filter_map(|n| self.screen_view(n)).map(|on| on.view.percent()).max().unwrap_or(100);
            let fits = |percent: u16| {
                let (w, h) = (detailed(width, percent), detailed(height, percent));
                w.max(h) <= wolfgpu::MAX_SIDE.into() && w as usize * h as usize <= self.program_depth.len()
            };
            [finest, 300, 200, 100].into_iter().find(|&percent| percent <= finest && fits(percent)).unwrap_or(100)
        }

        /// A program window's size on screen `on` if it asks for `width` x `height`:
        /// within the work area, and as there is memory for its pixels.
        fn program_fit(&self, on: u8, width: u32, height: u32) -> (u32, u32) {
            let (_, _, work_w, work_h) = self.work(on);
            let (fit_w, fit_h) = window_frame::inner_resizable(work_w, work_h);
            let (w, h) = (width.min(fit_w).min(app_windows::MAX_W), height.min(fit_h).min(app_windows::MAX_H));
            if (w * h) as usize <= self.program_depth.len() { (w, h) } else { (w.min(app_windows::SURE_W), h.min(app_windows::SURE_H)) }
        }

        /// The largest window a program can have on the main screen (ADR-0563).
        pub fn program_most(&self) -> (u32, u32) {
            self.program_fit(self.main, app_windows::MAX_W, app_windows::MAX_H)
        }

        /// Give a program window `width` x `height` units, kept within its
        /// limits and the work area of screen `on`. What it shows stays until the
        /// program draws again, its frame is redrawn, and the program told the size
        /// it now has. It has the pixels the
        /// screens show it with, and is told of that too.
        fn program_resize(&mut self, slot: usize, on: u8, width: u32, height: u32) -> Result<(), DeskError> {
            let app = PROGRAM_IDS[slot];
            let (w, h) = self.program_fit(on, width, height);
            let Some((w, h)) = self.windows.set_size(slot, w, h) else {
                return Ok(());
            };
            let (_, _, cw, ch) = self.desktop.bounds(app)?;
            let detail = self.detail(w, h);
            let finer = detail != self.desktop.detail(app)?;
            if finer {
                self.windows.push(slot, app_windows::Event::scale(detail));
            }
            if (cw, ch) == (w, h) {
                if finer {
                    self.desktop.set_detail(app, detail)?;
                }
                return Ok(());
            }
            let (fw, fh) = window_frame::outer_resizable(w, h);
            self.desktop.resize_painted(app + FRAME, fw, fh)?;
            self.desktop.resize_kept(app, (w, h), detail, PROGRAM_BACKGROUND)?;
            self.windows.push(slot, app_windows::Event::resize(w, h));
            Ok(())
        }

        /// A window for process `pid`, `width` x `height` pixels, titled
        /// `title` (ADR-0349): shown, focused and cleared. Its handle.
        pub fn program_create(&mut self, pid: u64, width: u32, height: u32, title: &[u8]) -> Result<u64, ProgramError> {
            let owner = wolfgpu::Pid::try_from(pid).map_err(|_| ProgramError::Desk)?;
            let (slot, handle) = self.windows.create(pid, width, height, title).map_err(ProgramError::Window)?;
            match self.gpu.create(owner, surface(self.program_depth.len())) {
                Ok(surface) => self.surfaces[slot] = Some(surface),
                Err(error) => {
                    self.windows.destroy(slot);
                    return Err(ProgramError::Gpu(error));
                }
            }
            let app = PROGRAM_IDS[slot];
            self.unsnap(PROGRAM_IDS[slot]);
            // Whatever the last window in this slot was, this one starts
            // at its own size with its own title and a fresh keymap state.
            // One there is no room for begins as large as any can be, and is told so.
            let (w, h) = if (width * height) as usize <= self.program_depth.len() { (width, height) } else { (app_windows::MIN_W, app_windows::MIN_H) };
            let (fw, fh) = window_frame::outer_resizable(w, h);
            let made = self
                .desktop
                .resize_painted(app + FRAME, fw, fh)
                .and_then(|()| self.desktop.resize_detailed(app, (w, h), 100, |pixels, _| pixels.fill(PROGRAM_BACKGROUND)));
            if made.is_err() {
                self.release_surface(slot, pid);
                self.windows.destroy(slot);
                return Err(ProgramError::Desk);
            }
            // The fit keeps it inside the work area if the screen is small.
            let _ = self.program_resize(slot, self.main, width, height);
            let (left, top) = self.corner();
            let (fx, fy) = (MARGIN as i32 + 60 + 40 * slot as i32, (BELOW_STATUS + MARGIN + 40) as i32 + 30 * slot as i32);
            self.place(app, left + fx, top + fy).map_err(|_| ProgramError::Desk)?;
            // And its place, whole on the screen.
            self.settle_on(app, self.main, true).map_err(|_| ProgramError::Desk)?;
            self.helper.words[slot] = Line::new();
            self.helper.told[slot] = None;
            // An empty list is always taken.
            let _ = self.helper.trees[slot].set(b"");
            self.running[self::slot(app)] = true;
            self.helper.spaces.open(self::slot(app), self.main);
            // The new window draws as focused once the frames are redrawn, also
            // where the last one with the keyboard had the same place.
            if self.active == Some(app) {
                self.active = None;
            }
            self.show(app).map_err(|_| ProgramError::Desk)?;
            self.after().map_err(|_| ProgramError::Desk)?;
            Ok(handle)
        }

        /// `pid`'s window `handle` is made of this, in place of what it said
        /// before (ADR-0460). What changed in a part that is to be heard is
        /// said, if the keyboard is in the window but not on that part.
        #[inline(never)]
        pub fn program_access(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<(), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            let mut heard = Line::<512>::new();
            if !list.is_empty() {
                let new = Tree::check(list).map_err(|_| ProgramError::Access)?;
                if self.setup.ease.reader
                    && self.now < self.helper.listen
                    && self.focused() == Some(PROGRAM_IDS[slot])
                    && let Some(old) = self.helper.trees[slot].tree()
                {
                    for (n, (part, before)) in new.parts().zip(old.parts()).enumerate() {
                        if part.state & access_tree::LIVE != 0 && new.focus() != Some(n) && part.value != before.value {
                            heard.put(part.value.as_bytes());
                            heard.put(b" ");
                        }
                    }
                }
            }
            self.helper.trees[slot].set(list).map_err(|_| ProgramError::Access)?;
            self.hear(heard.as_bytes());
            // The magnifier follows to the part the keyboard went to.
            self.aim().map_err(|_| ProgramError::Desk)
        }

        /// Tell the person what the program says, after its window's title
        /// (ADR-0505); a program that says much is not heard each time.
        pub fn program_notice(&mut self, pid: u64, handle: u64, text: &str) -> Result<(), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            if self.now < self.helper.notice_from[slot] {
                return Err(ProgramError::Later);
            }
            self.helper.notice_from[slot] = self.now + PROGRAM_NOTICE_TICKS;
            let mut line = Line::<{ wolfos_model::notices::BYTES }>::new();
            line.put(self.windows.title(slot));
            line.put(b": ");
            line.put(text.as_bytes());
            self.notify(line.as_bytes()).map_err(|_| ProgramError::Desk)
        }

        /// Give `pid`'s window `handle` another title (ADR-0517).
        pub fn program_title(&mut self, pid: u64, handle: u64, title: &[u8]) -> Result<(), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            if self.windows.set_title(slot, title).map_err(ProgramError::Window)? {
                let frame = PROGRAM_IDS[slot] + FRAME;
                let (_, _, width, height) = self.desktop.bounds(frame).map_err(|_| ProgramError::Desk)?;
                self.desktop.changed(frame, Rect { x: 0, y: 0, width, height }).map_err(|_| ProgramError::Desk)?;
                // Its button on the taskbar has it, too.
                self.shown = None;
                self.after().map_err(|_| ProgramError::Desk)?;
            }
            Ok(())
        }

        /// The clipboard, and which window of programs `pid`'s `handle` is to
        /// it (ADR-0553).
        pub fn program_clip(&mut self, pid: u64, handle: u64) -> Result<(&mut wolfos_model::clipboard::Clipboard, u32), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            Ok((self.editor.clip(), slot as u32))
        }

        /// Give `pid`'s window `handle` another size (ADR-0517), as large as
        /// there is room for on its screen; it fills no part of that any more.
        #[inline(never)]
        pub fn program_size(&mut self, pid: u64, handle: u64, width: u32, height: u32) -> Result<(), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            if !(app_windows::MIN_W..=app_windows::MAX_W).contains(&width) || !(app_windows::MIN_H..=app_windows::MAX_H).contains(&height) {
                return Err(ProgramError::Window(app_windows::Fail::Size));
            }
            let app = PROGRAM_IDS[slot];
            let on = self.home(app).map_err(|_| ProgramError::Desk)?;
            self.unsnap(app);
            self.program_resize(slot, on, width, height)
                .and_then(|()| self.settle_on(app, on, true))
                .and_then(|()| self.after())
                .map_err(|_| ProgramError::Desk)
        }

        /// How the desktop looks, as programs are told: the theme, whether all
        /// keeps still, the language, the accent, and whether programs of other
        /// systems keep their own colours (ADR-0629); and how large text is.
        pub fn look(&self) -> (u16, u16) {
            let ease = self.setup.ease;
            let theme = match ease.theme() {
                Theme::Dark => 0,
                Theme::Light => 1,
                Theme::Strong => 2,
            };
            let code = theme | u16::from(ease.calm) << 2 | (self.setup.words as u16) << 3 | (ease.accent as u16) << 7 | u16::from(self.setup.habits.apart) << 10;
            (code, self.text_size())
        }

        /// Tell each program's window how the desktop looks, if it was told
        /// otherwise last.
        fn tell_looks(&mut self) {
            let look = self.look();
            for slot in 0..app_windows::SLOTS {
                let plain = (0, 100);
                if self.windows.owner(slot).is_none() {
                    self.helper.told[slot] = None;
                } else if self.helper.told[slot].unwrap_or(plain) != look && self.windows.push(slot, app_windows::Event::look(look.0, look.1)) {
                    self.helper.told[slot] = Some(look);
                }
            }
        }

        /// Run a command list on `pid`'s window `handle` (ADR-0348); only
        /// the area it drew is repainted. Nothing is drawn from a list
        /// that doesn't check.
        pub fn program_draw(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<wolfgfx::Drawn, ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            let owner = wolfgpu::Pid::try_from(pid).map_err(|_| ProgramError::Desk)?;
            let surface = self.surfaces[slot].ok_or(ProgramError::Desk)?;
            // A list that fails its check is refused before WolfGPU queues
            // anything.
            wolfgfx::check(list).map_err(ProgramError::List)?;
            let mut words = Line::new();
            wolfgfx::words(list, &mut |text| {
                words.put(text.as_bytes());
                words.put(b" ");
            });
            if !words.as_bytes().is_empty() {
                self.helper.words[slot] = words;
            }
            let mut outcome = Err(ProgramError::Desk);
            let app = PROGRAM_IDS[slot];
            let (_, _, width, height) = self.desktop.bounds(app).map_err(|_| ProgramError::Desk)?;
            let percent = self.desktop.detail(app).map_err(|_| ProgramError::Desk)?;
            // The painter has them only while it paints.
            let mut kept = self.glyphs.and_then(|glyphs| glyphs.try_borrow_mut().ok());
            let mut none = Glyphs::new(&mut [], &mut [], &mut []);
            let (gpu, desktop, depth) = (&mut self.gpu, &mut self.desktop, &mut *self.program_depth);
            let own = OwnImages { pid, images: &self.helper.images, pixels: &*self.image_pixels };
            let (edited, _fence) = gpu
                .run_now(owner, &[surface], || {
                    desktop.edit(app, |pixels, _| {
                        let mut surface = wolfgfx::Surface { pixels, width, height, percent };
                        let glyphs = match kept.as_deref_mut() {
                            Some(glyphs) => glyphs,
                            None => &mut none,
                        };
                        let drawn = wolfgfx::run_with(list, &mut surface, Some(&mut *depth), &own, glyphs);
                        let damage = drawn.as_ref().ok().and_then(|d| d.damage);
                        outcome = drawn.map_err(ProgramError::List);
                        // A screen with other pixels may show a changed one
                        // in part next to where it is.
                        damage.map(|d| {
                            let (x, y) = (d.x.saturating_sub(1), d.y.saturating_sub(1));
                            Rect { x, y, width: d.x + d.w + 1 - x, height: d.y + d.h + 1 - y }
                        })
                    })
                })
                .map_err(ProgramError::Gpu)?;
            edited.map_err(|_| ProgramError::Desk)?;
            outcome
        }

        /// A `width` x `height` image for `pid` (ADR-0382), clear until
        /// written: a WolfGPU texture its lists draw with IMAGE. Its handle.
        pub fn image_create(&mut self, pid: u64, width: u32, height: u32) -> Result<u64, ProgramError> {
            let owner = wolfgpu::Pid::try_from(pid).map_err(|_| ProgramError::Desk)?;
            if !(1..=IMAGE_SIDE).contains(&width) || !(1..=IMAGE_SIDE).contains(&height) {
                return Err(ProgramError::ImageSize);
            }
            let slot = self.helper.images.iter().position(Option::is_none).ok_or(ProgramError::Gpu(wolfgpu::Error::Full))?;
            let kind = wolfgpu::Kind::Texture { width: width as u16, height: height as u16 };
            self.reclaim_image_memory();
            let handle = self.gpu.create(owner, kind).map_err(ProgramError::Gpu)?;
            let range = match self.image_memory.alloc(handle.raw(), width * height) {
                Ok(range) => range,
                Err(error) => {
                    // No room in the pool: the texture never held memory.
                    let _ = self.gpu.destroy(owner, handle);
                    return Err(ProgramError::Memory(error));
                }
            };
            let offset = range.offset as usize;
            self.image_pixels[offset..offset + range.len as usize].fill(0);
            self.helper.images[slot] = Some(Image { handle, pid, width, height, offset });
            Ok(u64::from(handle.raw()))
        }

        fn image_slot(&self, pid: u64, handle: u64) -> Result<usize, ProgramError> {
            self.helper.images
                .iter()
                .position(|image| image.is_some_and(|image| image.pid == pid && u64::from(image.handle.raw()) == handle))
                .ok_or(ProgramError::NoImage)
        }

        /// Write whole rows of `pid`'s image `handle` from row `y`, as a
        /// fenced WolfGPU submission on the image.
        pub fn image_write(&mut self, pid: u64, handle: u64, y: u32, rows: &[u32]) -> Result<(), ProgramError> {
            let slot = self.image_slot(pid, handle)?;
            let owner = wolfgpu::Pid::try_from(pid).map_err(|_| ProgramError::Desk)?;
            let image = self.helper.images[slot].ok_or(ProgramError::NoImage)?;
            let count = rows.len() as u32;
            if count == 0 || count % image.width != 0 || y + count / image.width > image.height {
                return Err(ProgramError::ImageSize);
            }
            let start = image.offset + (y * image.width) as usize;
            let pixels = &mut self.image_pixels[start..start + rows.len()];
            self.gpu.run_now(owner, &[image.handle], || pixels.copy_from_slice(rows)).map_err(ProgramError::Gpu)?;
            Ok(())
        }

        /// Give `pid`'s image `handle` back to WolfGPU.
        pub fn image_destroy(&mut self, pid: u64, handle: u64) -> Result<(), ProgramError> {
            let slot = self.image_slot(pid, handle)?;
            self.release_image(slot)
        }

        fn release_image(&mut self, slot: usize) -> Result<(), ProgramError> {
            let image = self.helper.images[slot].take().ok_or(ProgramError::NoImage)?;
            let owner = wolfgpu::Pid::try_from(image.pid).map_err(|_| ProgramError::Desk)?;
            self.gpu.destroy(owner, image.handle).map_err(ProgramError::Gpu)?;
            // Its pixels wait until WolfGPU has finished every submission
            // that writes them.
            self.image_memory.retire(image.handle.raw()).map_err(ProgramError::Memory)?;
            self.reclaim_image_memory();
            Ok(())
        }

        fn reclaim_image_memory(&mut self) {
            let gpu = &self.gpu;
            self.image_memory.reclaim(|raw| gpu.released(wolfgpu::Handle::from_raw(raw)));
        }

        /// The next input event for `pid`'s window `handle`, if one waits.
        /// Its last two bytes say how many events were dropped so far and
        /// how many still wait, each at most 255, so a program knows when
        /// it fell behind and when to read on without waiting.
        pub fn program_event(&mut self, pid: u64, handle: u64) -> Result<Option<app_windows::Event>, ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            Ok(self.windows.pop(slot).map(|mut event| {
                event.bytes[app_windows::DROPPED] = self.windows.dropped(slot).min(255) as u8;
                event.bytes[app_windows::WAITING] = self.windows.waiting(slot).min(255) as u8;
                event
            }))
        }

        /// Close `pid`'s window `handle`.
        pub fn program_destroy(&mut self, pid: u64, handle: u64) -> Result<(), ProgramError> {
            let slot = self.windows.find(pid, handle).map_err(ProgramError::Window)?;
            self.drop_program_window(slot).map_err(|_| ProgramError::Desk)
        }

        /// A process ended: every window it still had is closed, so
        /// nothing of it stays on the screen. How many there were.
        pub fn programs_ended(&mut self, pid: u64) -> Result<usize, DeskError> {
            self.helper.questions.ended(pid);
            self.settle_questions()?;
            let mut slots = [0usize; app_windows::SLOTS];
            let mut count = 0;
            for slot in self.windows.owned(pid) {
                slots[count] = slot;
                count += 1;
            }
            for &slot in &slots[..count] {
                self.drop_program_window(slot)?;
            }
            // Its images go with it.
            for slot in 0..IMAGES {
                if self.helper.images[slot].is_some_and(|image| image.pid == pid) {
                    let _ = self.release_image(slot);
                }
            }
            Ok(count)
        }

        /// A program asks something of the person (ADR-0536): what it is told
        /// now, which is that it waits until they answer.
        #[inline(never)]
        pub fn ask_person(&mut self, pid: u64, program: &str, kind: questions::Kind, name: &[u8]) -> Result<i64, DeskError> {
            let (name, Some(asker)) = (questions::Name::new(name), questions::Name::new(program.as_bytes())) else { return Ok(questions::EINVAL) };
            let name = match (kind.named(), name) {
                (true, Some(name)) => name,
                (false, None) => questions::Name::EMPTY,
                _ => return Ok(questions::EINVAL),
            };
            let Some(procs) = self.procs.as_deref_mut() else { return Ok(questions::EPERM) };
            if !kind.named() && let Some(value) = procs.may(pid, program, kind) {
                self.helper.questions.settled(pid, kind);
                self.settle_questions()?;
                return Ok(value);
            }
            if let Some(value) = self.helper.questions.known(pid, kind, &name) {
                return Ok(value);
            }
            let path = package_place(kind, program, &name);
            let package = if kind.named() {
                match procs.package_told(kind, path.as_str(), &mut ShellVolume(&mut *self.files, &mut self.spare)) {
                    Ok(package) => Some(package),
                    Err(why) => return Ok(why),
                }
            } else {
                None
            };
            let value = self.helper.questions.ask(pid, asker, kind, name, package);
            if value == questions::EAGAIN {
                let new = Question { number: 0, pid, program: asker, kind, name, package };
                procs.asked(&new);
                let mut line = Line::<NOTICE_BYTES>::new();
                line.put(program.as_bytes());
                line.put(b": ");
                line.put(self.own("a question for you"));
                self.notify(line.as_bytes())?;
                self.settle_questions()?;
            }
            Ok(value)
        }

        /// Show the first question there is, or none: programs end, and what
        /// they ask for is allowed in WolfTerminal too.
        #[inline(never)]
        fn settle_questions(&mut self) -> Result<(), DeskError> {
            while let Some(question) = self.helper.questions.first().copied() {
                let settled = !question.kind.named()
                    && self.procs.as_deref_mut().is_some_and(|procs| procs.may(question.pid, question.program.as_str(), question.kind).is_some());
                if !settled {
                    break;
                }
                self.helper.questions.settled(question.pid, question.kind);
            }
            let first = self.helper.questions.first().map(|question| question.number);
            if first == self.helper.shown_question.map(|shown| shown.number) {
                return Ok(());
            }
            let held = self.focused() == Some(QUESTION_ID);
            let from = if held { self.helper.shown_question.and_then(|shown| shown.from) } else { None };
            // The keyboard never stays for the next one: that was not read.
            if held {
                self.leave_question()?;
            }
            self.helper.shown_question = first.map(|number| Shown { number, since: self.now, yes: false, from });
            self.desktop.set_hidden(QUESTION_ID, first.is_none())?;
            if first.is_some() {
                self.desktop.raise_all(&[QUESTION_ID])?;
            }
            self.show_question()
        }

        fn leave_question(&mut self) -> Result<(), DeskError> {
            let from = self.helper.shown_question.and_then(|shown| shown.from).filter(|&id| self.desktop.hidden(id) == Ok(false));
            match from.or_else(|| self.topmost()) {
                Some(id) => Ok(self.desktop.front(id)?),
                None => Ok(self.desktop.unfocus()),
            }
        }

        /// Super+Y: the keyboard goes to the question, on the button that says
        /// no, and back.
        fn to_question(&mut self) -> Result<(), DeskError> {
            let from = self.focused();
            let Some(shown) = &mut self.helper.shown_question else { return Ok(()) };
            if from == Some(QUESTION_ID) {
                self.leave_question()?;
            } else {
                (shown.from, shown.yes) = (from, false);
                self.close_view(true)?;
                self.close_launcher(true)?;
                self.desktop.front(QUESTION_ID)?;
            }
            self.show_question()
        }

        #[inline(never)]
        fn show_question(&mut self) -> Result<(), DeskError> {
            let held = self.focused() == Some(QUESTION_ID);
            let own = self.setup.words;
            let Helper { questions, question: window, shown_question, .. } = &mut *self.helper;
            let (Some(shown), Some(question)) = (shown_question, questions.first()) else { return Ok(()) };
            question_text::write(question, own, held.then_some(shown.yes), &mut |part| window.term.feed(part));
            window.redraw(&mut self.desktop)?;
            let (_, _, width, height) = self.desktop.bounds(QUESTION_ID)?;
            Ok(self.desktop.changed(QUESTION_ID, Rect { x: 0, y: 0, width, height })?)
        }

        fn question_key(&mut self, usage: u16) -> Result<(), DeskError> {
            let Some(shown) = &mut self.helper.shown_question else { return Ok(()) };
            match usage {
                LEFT => shown.yes = true,
                RIGHT => shown.yes = false,
                TAB => shown.yes = !shown.yes,
                ENTER | SPACE => {
                    let yes = shown.yes;
                    return self.answer_question(yes);
                }
                ESCAPE => self.leave_question()?,
                _ => return Ok(()),
            }
            self.show_question()
        }

        /// A press at (`x`, `y`) of its text.
        fn question_press(&mut self, x: i32, y: i32) -> Result<(), DeskError> {
            let (w, h) = self.helper.question.cell();
            let (Ok(x), Ok(y)) = (u32::try_from(x), u32::try_from(y)) else { return Ok(()) };
            let (Some(shown), Some(question)) = (self.helper.shown_question, self.helper.questions.first()) else { return Ok(()) };
            if self.now.saturating_sub(shown.since) < QUESTION_TICKS {
                return Ok(());
            }
            match question_text::pressed(question, self.setup.words, (y / h) as usize, (x / w) as usize) {
                Some(yes) => self.answer_question(yes),
                None => Ok(()),
            }
        }

        /// The person answered the question that is shown.
        #[inline(never)]
        fn answer_question(&mut self, yes: bool) -> Result<(), DeskError> {
            let Some(question) = self.helper.questions.first().copied() else { return Ok(()) };
            self.helper.questions.answer(question.number, yes);
            let path = package_place(question.kind, question.program.as_str(), &question.name);
            if let Some(procs) = self.procs.as_deref_mut() {
                let value = procs.answered(&question, yes, path.as_str(), &mut ShellVolume(&mut *self.files, &mut self.spare));
                if yes {
                    self.helper.questions.done(question.number, value);
                }
            }
            if yes && question.kind.named() {
                self.files_changed()?;
            }
            self.settle_questions()
        }

        /// Give the window's surface back to WolfGPU; it is freed once no
        /// work on it is outstanding.
        fn release_surface(&mut self, slot: usize, pid: u64) {
            if let (Some(surface), Ok(owner)) = (self.surfaces[slot].take(), wolfgpu::Pid::try_from(pid)) {
                let _ = self.gpu.destroy(owner, surface);
            }
        }

        fn drop_program_window(&mut self, slot: usize) -> Result<(), DeskError> {
            let app = PROGRAM_IDS[slot];
            if let Some(owner) = self.windows.owner(slot) {
                self.release_surface(slot, owner);
            }
            self.windows.destroy(slot);
            self.editor.clip().closed(slot as u32);
            self.unsnap(PROGRAM_IDS[slot]);
            if self.drag.is_some_and(|drag| drag.app == app) {
                self.drag = None;
            }
            self.hide(app)?;
            self.running[self::slot(app)] = false;
            self.after()
        }

        fn show_status(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let facts = self.facts;
            let facts = &facts;
            let mut line = Line::<256>::new();
            line.put(b"\x1b[?25l\x1b[H\x1b[2K\x1b[7m WolfOS \x1b[m");
            line.say(b"  layout ", own);
            line.put(self.layout.code().as_bytes());
            let (waiting, locked) = self.sticky.held();
            for (bit, name) in [&b"Ctrl"[..], b"Shift", b"Alt", b"", b"Ctrl", b"Shift", b"AltGr"].into_iter().enumerate() {
                if (waiting | locked) & 1 << bit != 0 {
                    line.put(b" [");
                    line.put(name);
                    line.put(if locked & 1 << bit != 0 { b" locked]" } else { b"]" });
                }
            }
            line.say(b"  cpus ", own);
            line.number(facts.cpus as u64);
            line.say(b"  free ", own);
            line.number(free_mib(facts));
            line.say(b" MiB  display ", own);
            line.number(facts.width);
            line.put(b"x");
            line.number(facts.height);
            self.minute = self.this_minute();
            if let Some(now) = self.minute.and_then(|minute| Civil::at(minute * 60)) {
                let (text, len) = now.clock(self.setup.habits.half);
                line.put(b"  ");
                line.put(&text[..len]);
            }
            if let Some((percent, flow)) = self.charge {
                line.say(b"  battery ", own);
                line.number(percent.into());
                line.say(if flow == Flow::Charging { b"% charging" } else { b"%" }, own);
            }
            if let Some(pid) = self.watching {
                line.put(b"  \x1b[7m ");
                line.say(b"camera: PID ", own);
                line.number(pid);
                line.put(b" \x1b[m");
            }
            // Only somebody who uses more than one reads of them.
            let now = self.space_now();
            if now > 0 || APPS.into_iter().any(|app| self.state(app) == State::Away) {
                line.say(b"  desktop ", own);
                line.number(u64::from(now) + 1);
            }
            let trying = self.trying().map(|(screen, size)| {
                let left = self.trying.as_mut().map_or(0, |trying| {
                    trying.left = trying.trial.left(self.now).unwrap_or(0);
                    trying.left
                });
                (screen, size, left)
            });
            match &self.notice {
                _ if let Some((screen, size, left)) = trying => {
                    let mut text = [0u8; 11];
                    if self.trying.as_ref().is_some_and(|trying| trying.sized) {
                        line.say(b"\r\n\x1b[2K \x1b[7m Screen ", own);
                        line.number(screen as u64 + 1);
                        line.put(b" \x1b[m ");
                        line.put(screen_modes::text(size, &mut text));
                    } else {
                        line.put(b"\r\n\x1b[2K \x1b[7m ");
                        line.say(b"Screens", own);
                        line.put(b" \x1b[m ");
                        line.say(b"as asked", own);
                    }
                    line.say(b": Enter keeps it, Esc goes back. Back by itself in ", own);
                    line.number(left);
                    line.put(b" s");
                }
                Some((notice, _)) => {
                    line.put(b"\r\n\x1b[2K \x1b[7m ");
                    line.say(b"Notice", own);
                    line.put(b" \x1b[m ");
                    line.put(notice.as_bytes());
                }
                // Until the keys were looked at once, it says how to.
                None if !self.setup.known => line.say(b"\r\n\x1b[2K Left GUI with F1 shows the keys", own),
                None => line.put(b"\r\n\x1b[2K"),
            }
            self.status.write(&mut self.desktop, line.as_bytes())?;
            // Its text is not at the window's corner, where `write` takes it
            // to be.
            let (_, _, width, height) = self.desktop.bounds(STATUS_ID)?;
            Ok(self.desktop.changed(STATUS_ID, Rect { x: 0, y: 0, width, height })?)
        }

        /// WolfMonitor: the machine at a glance, refreshed after commands;
        /// its processors, or where each program runs, on its other pages.
        fn show_monitor(&mut self) -> Result<(), DeskError> {
            // Nobody sees it: it is written again when it is shown.
            if self.desktop.hidden(MONITOR_ID) == Ok(true) {
                return Ok(());
            }
            let own = self.setup.words;
            match self.monitor_page {
                1 => return self.show_processors(),
                2 => return self.show_placement(),
                DEVICE_PAGE => return self.show_devices(),
                4 => return self.show_sensors(),
                RADIO_PAGE => return self.show_radio(),
                USAGE_PAGE => return self.show_usage(),
                PROGRAMS_PAGE => return self.show_programs(),
                _ => {}
            }
            let facts = self.facts;
            let facts = &facts;
            let mut text = Line::<768>::new();
            text.say(b"\x1b[?25l\x1b[H\x1b[2J CPUs          ", own);
            text.number(facts.cpus as u64);
            // Each processor's share of the last sample running programs
            // (ADR-0360), boot processor first: "2  40/100%". More than four
            // do not fit: then their mean and the busiest (ADR-0363).
            let shown = self.cores.shown.iter().flatten();
            let count = shown.clone().count();
            if count > 4 {
                let sum: u64 = shown.clone().map(|p| u64::from(*p)).sum();
                text.say(b"  avg ", own);
                text.number(sum / count as u64);
                text.say(b"% max ", own);
                text.number(u64::from(shown.max().copied().unwrap_or(0)));
                text.put(b"%");
            } else {
                let mut first = true;
                for percent in shown {
                    text.put(if first { b"  " } else { b"/" });
                    text.number(u64::from(*percent));
                    first = false;
                }
                if !first {
                    text.put(b"%");
                }
            }
            text.say(b"\r\n Memory free   ", own);
            text.number(free_mib(facts));
            text.say(b" of ", own);
            text.number(facts.total_frames as u64 / 256);
            text.put(b" MiB");
            text.say(b"\r\n PCI devices   ", own);
            text.number(facts.pci_devices as u64);
            text.say(b"\r\n Display, net  ", own);
            text.number(facts.pci_displays as u64);
            text.put(b", ");
            text.number(facts.pci_networks as u64);
            text.say(b"\r\n Storage       ", own);
            text.number(facts.pci_storage as u64);
            text.say(b"\r\n Screen        ", own);
            text.number(facts.width);
            text.put(b"x");
            text.number(facts.height);
            text.say(b"\r\n Commands run  ", own);
            text.number(self.commands);
            text.say(b"\r\n Power         ", own);
            text.say(if facts.power_plan { b"ACPI S5" } else { b"none" }, own);
            // Live: what the desktop itself is using.
            text.say(b"\r\n Key, mouse IRQ ", own);
            text.number(self.irqs.0 as u64);
            text.put(b", ");
            text.number(self.irqs.1 as u64);
            text.say(b"\r\n WolfFS (RAM)  ", own);
            match self.files.summary() {
                Some((generation, files, free)) => {
                    let total = self.files.capacity_kib();
                    let free = free * wolf_files::BLOCK as u64 / 1024;
                    text.number(total.saturating_sub(free));
                    text.say(b" of ", own);
                    text.number(total);
                    text.put(b" KiB");
                    text.say(b"\r\n Files, gen    ", own);
                    text.number(files as u64);
                    text.put(b", ");
                    text.number(generation);
                }
                None => {
                    text.say(b"none", own);
                    text.say(b"\r\n Files, gen    ", own);
                    text.put(b"-");
                }
            }
            text.say(b"\r\n Apps open     ", own);
            // The desktop's own applications; program windows show as
            // their processes below.
            let mine = APPS.iter().filter(|&&app| program(app).is_none());
            text.number(mine.clone().filter(|&&app| self.running[slot(app)]).count() as u64);
            text.say(b" of ", own);
            text.number(mine.count() as u64);
            // Ring 3 processes (ADR-0341): Up/Down select, Delete ends.
            let mut rows = [None; MONITOR_PROCS];
            let mut live = 0;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.each(&mut |info| {
                    if live < MONITOR_PROCS {
                        rows[live] = Some(*info);
                    }
                    live += 1;
                });
            }
            self.selected = self.selected.min(live.min(MONITOR_PROCS).saturating_sub(1));
            text.say(b"\r\n Processes     ", own);
            text.number(live as u64);
            text.say(b" live, ", own);
            text.number(self.ended);
            text.say(b" ended", own);
            for (row, info) in rows.iter().enumerate() {
                text.put(b"\r\n");
                let Some(info) = info else { continue };
                text.put(if row == self.selected { b" >" } else { b"  " });
                text.number(info.pid);
                text.put(b" ");
                let name = info.name.as_str().as_bytes();
                // All of a row's 34 columns are taken by a number of two digits.
                let field = 8usize.saturating_sub(info.pid.max(10).ilog10() as usize).max(2);
                let name = &name[..name.len().min(field - 1)];
                text.put(name);
                for _ in name.len()..field {
                    text.put(b" ");
                }
                text.say(match info.state {
                    ProcState::Ready => b"ready    ",
                    ProcState::Sleeping => b"sleeping ",
                    ProcState::Ended(_) => b"ended    ",
                }, own);
                // CPU share since the last sample, then memory in use.
                let percent = self.helper.cpu.percent(info.pid);
                text.put(&b"  "[..usize::from(percent < 10) + usize::from(percent < 100)]);
                text.number(u64::from(percent));
                text.put(b"%  ");
                // A longer row would go on in the next one and push all up.
                let kib = info.frames as u64 * 4;
                let (many, unit) = if kib < 1000 { (kib, b" KiB") } else { (kib.div_ceil(1024), b" MiB") };
                text.number(many);
                text.say(unit, own);
            }
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// Have a page's text in WolfMonitor. It is written with each key and
        /// each second, and few of its rows are others then.
        fn write_monitor(&mut self, text: &[u8]) -> Result<(), DeskError> {
            let now = Some((self.monitor_page, self.style()));
            // Its graphs move while its text stays.
            if core::mem::replace(&mut self.helper.monitor_shown, now) == now && self.monitor_page != USAGE_PAGE {
                self.monitor.rewrite(&mut self.desktop, text)?;
            } else {
                self.monitor.write(&mut self.desktop, text)?;
            }
            Ok(())
        }

        /// The page of what was used in the last minute (ADR-0624).
        #[inline(never)]
        fn show_usage(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let card = self.procs.as_deref_mut().map_or_else(Default::default, |procs| procs.gpu(0));
            let mut text = Line::<768>::new();
            let usage = &self.helper.usage;
            text.say(b"\x1b[?25l\x1b[H\x1b[2J The last minute", own);
            let kib = |bytes: u64| bytes.div_ceil(1024);
            let mut pair = |row: usize, name: &[u8], values: Option<(u64, &[u8], u64, &[u8])>| {
                text.put(b"\x1b[");
                text.number(row as u64 + 1);
                text.put(b";1H ");
                text.say(name, own);
                match values {
                    Some((one, between, other, after)) => {
                        text.number(one);
                        text.say(between, own);
                        text.number(other);
                        text.say(after, own);
                    }
                    None => text.say(b"none", own),
                }
            };
            let (count, mean) = usage.processors();
            pair(1, b"Processors  ", (count > 0).then_some((count as u64, b", all: ", mean.into(), b"%")));
            pair(7, b"Memory  ", (usage.now.memory.1 > 0).then_some((usage.now.memory.0, b" of ", usage.now.memory.1, b" MiB")));
            let (net, disk) = (usage.network_rate, usage.disk_rate);
            pair(10, b"Network  ", usage.now.network.map(|_| (kib(net.0), &b" in, "[..], kib(net.1), &b" out KiB/s"[..])));
            pair(13, b"Disk  ", usage.now.disk.map(|_| (kib(disk.0), &b" read, "[..], kib(disk.1), &b" written KiB/s"[..])));
            text.put(b"\r\n\r\n ");
            text.say(b"Graphics  ", own);
            let name = if card.name.is_empty() { self.own("none") } else { card.name.as_bytes() };
            text.put(&name[..name.len().min(12)]);
            if card.memory > 0 {
                text.put(b", ");
                text.number(card.memory >> 20);
                text.put(b" MiB");
            }
            text.put(b"\r\n ");
            // Neither its own load nor its memory in use is told by any.
            text.say(b"Its load is not measured", own);
            self.write_monitor(text.as_bytes())?;
            // The graphs are not text.
            let (_, _, width, height) = self.desktop.bounds(MONITOR_ID)?;
            Ok(self.desktop.changed(MONITOR_ID, Rect { x: 0, y: 0, width, height })?)
        }

        #[inline(never)]
        fn paint_usage(&self, painter: &mut Painter<'_, '_>) {
            let (style, usage, (cw, ch)) = (self.style(), &self.helper.usage, self.monitor.pitch);
            let width = MONITOR_COLS as u32 * cw - 16;
            let at = |from: usize, rows: usize| (8, (from as u32 * ch) as i32 + 2, width, rows as u32 * ch - 4);
            usage.paint_cores(at(2, 5), style, painter);
            usage.paint_memory(at(8, 2), style, painter);
            usage.paint_network(at(11, 2), style, painter);
            usage.paint_disk(at(14, 1), style, painter);
        }

        /// Add what was counted by tick `now` to the last minute's.
        #[inline(never)]
        fn count_usage(&mut self, now: u64) {
            let all = self.facts.total_frames as u64 / 256;
            let mut counts = usage::Counts { clock: now, memory: (all.saturating_sub(free_mib(&self.facts)), all), ..Default::default() };
            if let Some(procs) = self.procs.as_deref_mut() {
                if let Some(cores) = procs.cores() {
                    counts.busy = cores.busy;
                }
                counts.network = procs.network(&mut |_| {}).map(|network| network.moved);
            }
            counts.disk = self.files.on_disk().then(|| self.files.moved());
            self.helper.usage.take(counts);
        }

        /// The page of the programs there are (ADR-0624).
        #[inline(never)]
        fn show_programs(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let Helper { list, cpu, .. } = &mut *self.helper;
            let procs = &mut self.procs;
            list.set(&mut |each| {
                if let Some(procs) = procs.as_deref_mut() {
                    procs.each(&mut |info| {
                        let ended = matches!(info.state, ProcState::Ended(_));
                        let mut row = usage::Row { pid: info.pid, percent: cpu.percent(info.pid), kib: if ended { 0 } else { info.frames as u64 * 4 }, ended, share: share_of(info.priority), ..usage::Row::NONE };
                        row.set_name(info.name.as_str());
                        each(row);
                    });
                }
            });
            let mut text = Line::<1024>::new();
            text.put(b"\x1b[?25l\x1b[H\x1b[2J ");
            if list.query().is_empty() {
                text.say(b"Programs ", own);
                text.number(list.rows().len() as u64);
            } else {
                text.put(b"> ");
                text.put(list.query().as_bytes());
                text.put(b"\x1b[7m \x1b[m");
            }
            for ((sort, name), col) in [(usage::Sort::Pid, &b"PID"[..]), (usage::Sort::Name, b"Name"), (usage::Sort::Cpu, b"CPU"), (usage::Sort::Memory, b"Memory")].into_iter().zip(LIST_COLS) {
                text.put(b"\x1b[2;");
                text.number(col as u64 + 2);
                text.put(if sort == list.sort { b"H\x1b[1m" } else { b"H\x1b[90m" });
                text.say(name, own);
                text.put(b"\x1b[m");
            }
            let first = list.first(LISTED);
            for (n, row) in list.rows().iter().enumerate().skip(first).take(LISTED) {
                text.put(if Some(n) == list.at() { b"\r\n\x1b[7m>" } else { b"\r\n " });
                let _ = core::fmt::write(&mut text, format_args!("{:<5} {:13.13}{}", row.pid, row.name(), ['-', ' ', '+'][(row.share + 1) as usize]));
                if row.ended {
                    text.say(b"ended", own);
                } else {
                    let _ = core::fmt::write(&mut text, format_args!("{:3}% {:>5}K", row.percent, row.kib));
                }
                text.put(b"\x1b[m");
            }
            if list.rows().is_empty() {
                text.say(b"\r\n no programs running", own);
            }
            text.put(b"\x1b[17;1H ");
            match list.ending.and_then(|pid| list.rows().iter().find(|row| row.pid == pid)) {
                Some(row) => {
                    text.put(b"\x1b[7m ");
                    text.put(cells(row.name(), 10).as_bytes());
                    text.say(b": Delete again ends it", own);
                    text.put(b" \x1b[m");
                }
                None => text.say(b"Space: order Del: end +-: share", own),
            }
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// Give program `pid` its share of the processors.
        fn set_share(&mut self, pid: u64, share: Priority) -> Result<(), DeskError> {
            if let Some(procs) = self.procs.as_deref_mut()
                && let Err(why) = procs.set_priority(pid, share)
            {
                self.notify(why.as_bytes())?;
            }
            self.show_monitor()
        }

        fn list_asks(&mut self, ask: usage::Ask) -> Result<(), DeskError> {
            if let usage::Ask::Share(pid, more) = ask {
                let now = self.helper.list.rows().iter().find(|row| row.pid == pid).map_or(0, |row| row.share);
                let share = match now + if more { 1 } else { -1 } {
                    ..0 => Priority::Low,
                    0 => Priority::Normal,
                    1.. => Priority::High,
                };
                return self.set_share(pid, share);
            }
            if let usage::Ask::End(pid) = ask
                && let Some(procs) = self.procs.as_deref_mut()
                && let Err(why) = procs.kill(pid)
            {
                self.notify(why.as_bytes())?;
            }
            if ask == usage::Ask::None { Ok(()) } else { self.show_monitor() }
        }

        /// The list's headings put it in their order; a program is chosen.
        fn list_press(&mut self, row: usize, col: usize) -> Result<(), DeskError> {
            let list = &mut self.helper.list;
            match row {
                1 => {
                    let at = LIST_COLS.iter().rposition(|&from| from <= col).unwrap_or(0);
                    list.sort = [usage::Sort::Pid, usage::Sort::Name, usage::Sort::Cpu, usage::Sort::Memory][at];
                }
                _ if (2..2 + LISTED).contains(&row) => list.choose(list.first(LISTED) + row - 2),
                _ => {}
            }
            self.show_monitor()
        }

        /// WolfMonitor's second page (ADR-0366): each processor's state,
        /// queue, busy and waiting share, two to a row past eight; what
        /// moved and how the TLB and the FPU state are kept.
        fn show_processors(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let mut text = Line::<1024>::new();
            let report = self.procs.as_deref_mut().and_then(|p| p.smp());
            let Some(report) = report else {
                text.say(b"\x1b[?25l\x1b[H\x1b[2J Processors (Left, Right)", own);
                text.say(b"\r\n no processor report", own);
                self.write_monitor(text.as_bytes())?;
                return Ok(());
            };
            let present = report.cores.iter().filter(|c| c.state != CoreState::Absent).count();
            let faults = report.cores.iter().filter(|c| c.state == CoreState::Quarantined).count();
            text.say(b"\x1b[?25l\x1b[H\x1b[2J Processors ", own);
            text.number(present as u64);
            text.say(b", faults ", own);
            text.number(faults as u64);
            // Past eight, two to a row, without the waiting share.
            let wide = present > 8;
            text.put(if wide { b"\r\n  # STATE  Q BUSY  # STATE  Q BUSY" as &[u8] } else { b"\r\n CPU STATE   QUEUE BUSY WAIT" });
            let half = if wide { present.div_ceil(2) } else { present };
            for row in 0..half {
                text.put(b"\r\n");
                for cpu in [Some(row), wide.then_some(row + half)].into_iter().flatten().filter(|&c| c < present) {
                    let core = report.cores[cpu];
                    let name = core.state.name().as_bytes();
                    if wide {
                        text.put(b" ");
                        text.padded(cpu as u64, 2);
                        text.put(b" ");
                        text.put(name);
                        for _ in name.len()..6 {
                            text.put(b" ");
                        }
                        text.padded(u64::from(core.runnable), 2);
                        text.padded(u64::from(core.busy), 4);
                        text.put(b"%");
                    } else {
                        text.put(b"  ");
                        text.number(cpu as u64);
                        text.put(b" ");
                        text.put(name);
                        for _ in name.len()..7 {
                            text.put(b" ");
                        }
                        text.padded(u64::from(core.runnable), 5);
                        text.padded(u64::from(core.busy), 4);
                        text.put(b"%");
                        text.padded(u64::from(core.waiting), 4);
                        text.put(b"%");
                    }
                }
            }
            text.say(b"\r\n Moves ", own);
            text.number(report.moves);
            text.say(b", recalls ", own);
            text.number(report.recalls);
            text.put(b"\r\n TLB rounds ");
            text.number(report.rounds);
            text.put(b" (");
            text.number(report.acks);
            text.put(b" acks)\r\n TLB ");
            text.put(report.tlb.as_bytes());
            if report.warm + report.cold > 0 {
                text.say(b" kept ", own);
                text.number(report.warm);
                text.say(b", dropped ", own);
                text.number(report.cold);
            }
            text.put(b"\r\n FPU ");
            text.put(report.fpu.as_bytes());
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// WolfMonitor's third page (ADR-0366): each live program's CPU,
        /// the CPUs it may run on, how often it moved and its CPU share.
        fn show_placement(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let mut text = Line::<1024>::new();
            text.say(b"\x1b[?25l\x1b[H\x1b[2J Programs on CPUs", own);
            text.say(b"\r\n PID NAME    CPU MASK   MOVES USE", own);
            let mut rows = [None; 15];
            let mut live = 0;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.each(&mut |info| {
                    if live < rows.len() {
                        rows[live] = Some(*info);
                    }
                    live += 1;
                });
            }
            for info in rows.iter().flatten() {
                text.put(b"\r\n");
                text.padded(info.pid, 4);
                text.put(b" ");
                text.put(info.name.as_str().as_bytes());
                for _ in info.name.as_str().len()..7 {
                    text.put(b" ");
                }
                text.padded(info.cpu as u64, 4);
                text.put(b" ");
                let mut digits = Line::<20>::new();
                digits.put(b"0x");
                digits.hex_minimal(info.affinity);
                text.put(digits.as_bytes());
                for _ in digits.as_bytes().len()..7 {
                    text.put(b" ");
                }
                text.padded(u64::from(info.migrations), 5);
                text.padded(u64::from(self.helper.cpu.percent(info.pid)), 4);
                text.put(b"%");
            }
            if live == 0 {
                text.say(b"\r\n no programs running", own);
            }
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// WolfMonitor's page of the machine and its devices, without
        /// what is part of the board (ADR-0470).
        fn show_devices(&mut self) -> Result<(), DeskError> {
            match self.device_view {
                DeviceView::List => self.list_devices(),
                DeviceView::One(at) => self.show_device(at),
                DeviceView::Troubles => self.show_troubles(),
            }
        }

        #[inline(never)]
        fn list_devices(&mut self) -> Result<(), DeskError> {
            let mut text = Line::<1024>::new();
            text.put(b"\x1b[?25l\x1b[H\x1b[2J ");
            text.put(self.setup.device.unwrap_or(self.facts.device.decision.profile).name().as_bytes());
            text.put(b"\r\n DEVICE             USE     DMA");
            let count = self.device_at(usize::MAX).1;
            // Some may have gone since a key was pressed.
            self.device_row = self.device_row.min(count.saturating_sub(1));
            let (chosen, mut row) = (self.device_row, 0);
            let first = (chosen + 1).saturating_sub(DEVICE_ROWS);
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.devices(&mut |device| {
                    if device.system {
                        return;
                    }
                    let own = row;
                    row += 1;
                    if !(first..first + DEVICE_ROWS).contains(&own) {
                        return;
                    }
                    text.put(if own == chosen { b"\r\n\x1b[7m " } else { b"\r\n " });
                    let name = if device.name.as_str().is_empty() { device.kind } else { device.name.as_str() };
                    let dma = match device.dma {
                        Some(Dma::Off) => "off",
                        Some(Dma::On) => "ON",
                        Some(Dma::Isolated) => "walled",
                        None => "usb",
                    };
                    let _ = core::fmt::write(&mut text, format_args!("{name:18.18} {:8}{dma}\x1b[m", device.word));
                });
            }
            let _ = if count == 0 {
                core::fmt::write(&mut text, format_args!("\r\n No devices   E: errors"))
            } else {
                core::fmt::write(&mut text, format_args!("\r\n {} of {count}  Enter: more  E: errors", chosen + 1))
            };
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// The device in a row of WolfMonitor's list, and how many there are.
        fn device_at(&mut self, row: usize) -> (Option<DevicePlace>, usize) {
            let (mut found, mut count) = (None, 0);
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.devices(&mut |device| if !device.system {
                    if count == row {
                        found = Some(device.at);
                    }
                    count += 1;
                });
            }
            (found, count)
        }

        /// All there is to know of one device, and what can be done with it.
        #[inline(never)]
        fn show_device(&mut self, at: DevicePlace) -> Result<(), DeskError> {
            let own = self.setup.words;
            let mut text = Line::<1024>::new();
            text.put(b"\x1b[?25l\x1b[H\x1b[2J ");
            let mut there = false;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.devices(&mut |device| {
                    if device.at != at {
                        return;
                    }
                    there = true;
                    let name = if device.name.as_str().is_empty() { device.kind } else { device.name.as_str() };
                    let _ = core::fmt::write(&mut text, format_args!("{name:.32}\r\n\r\n Kind    {:.24}\r\n Place   {at}", device.kind));
                    if let Some((vendor, id)) = device.ids {
                        let _ = core::fmt::write(&mut text, format_args!("\r\n Number  {vendor:04x}:{id:04x}"));
                    }
                    let _ = core::fmt::write(&mut text, format_args!("\r\n Use     {:.24}\r\n State   {}", Spaced(device.support), device.word));
                    let memory = match device.dma {
                        Some(Dma::Off) => "cannot reach it",
                        Some(Dma::On) => "NOT LIMITED",
                        Some(Dma::Isolated) => "its own domain only",
                        None => "through its controller",
                    };
                    let _ = core::fmt::write(&mut text, format_args!("\r\n Memory  {memory}"));
                });
                let mut last = None;
                procs.troubles(&mut |trouble| if matches!((trouble.what, at), (usb_ledger::What::Usb(port), DevicePlace::Usb(own)) if port == own) {
                    last = Some(*trouble);
                });
                if let Some(trouble) = last {
                    let _ = core::fmt::write(&mut text, format_args!("\r\n Error   {:.24}", Spaced(trouble.why)));
                }
            }
            if !there {
                text.say(b"It is no longer there.", own);
            }
            if !self.device_said.is_empty() {
                let _ = core::fmt::write(&mut text, format_args!("\r\n\r\n {:.32}", self.device_said));
            }
            text.put(b"\r\n");
            if there {
                text.say(b"\r\n S  let go, to take it out", own);
                text.say(b"\r\n R  reset", own);
            }
            text.say(b"\r\n Esc  the list", own);
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// What went wrong with devices, the newest first.
        #[inline(never)]
        fn show_troubles(&mut self) -> Result<(), DeskError> {
            let own = self.setup.words;
            let mut text = Line::<1024>::new();
            text.say(b"\x1b[?25l\x1b[H\x1b[2J Device errors, the newest last", own);
            // Two rows each; the first of them give way to later ones.
            const SHOWN: usize = (MONITOR_ROWS - 3) / 2;
            let (mut lines, mut count) = ([None; SHOWN], 0);
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.troubles(&mut |trouble| {
                    lines[count % SHOWN] = Some(*trouble);
                    count += 1;
                });
            }
            for n in count.saturating_sub(SHOWN)..count {
                let Some(usb_ledger::Trouble { second, what, why, times }) = lines[n % SHOWN] else { continue };
                let _ = core::fmt::write(&mut text, format_args!("\r\n {}:{:02} {what}", second / 60, second % 60));
                if times > 1 {
                    let _ = core::fmt::write(&mut text, format_args!(", {times} times"));
                }
                let _ = core::fmt::write(&mut text, format_args!("\r\n   {:.30}", Spaced(why)));
            }
            if count == 0 {
                text.say(b"\r\n No device had trouble.", own);
            }
            text.say(b"\r\n Esc  the list", own);
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// A key on WolfMonitor's page of devices.
        #[inline(never)]
        fn device_key(&mut self, code: u16) -> Result<(), DeskError> {
            match (self.device_view, code) {
                (DeviceView::List, UP) => self.device_row = self.device_row.saturating_sub(1),
                // Drawing the list keeps it inside.
                (DeviceView::List, DOWN) => self.device_row += 1,
                (DeviceView::List, ENTER) => {
                    let Some(at) = self.device_at(self.device_row).0 else { return Ok(()) };
                    (self.device_view, self.device_said) = (DeviceView::One(at), "");
                }
                (DeviceView::List, E) => self.device_view = DeviceView::Troubles,
                (DeviceView::One(at), S | R) => {
                    let done = self.procs.as_deref_mut().map_or(Err("unavailable"), |procs| procs.stop_device(at, code == R));
                    self.device_said = match (done, at, code) {
                        (Err(why), ..) => why,
                        (Ok(()), DevicePlace::Usb(_), R) => "It is looked at anew.",
                        (Ok(()), _, R) => "Reset and switched off.",
                        (Ok(()), ..) => "It can be taken out now.",
                    };
                }
                (DeviceView::One(_) | DeviceView::Troubles, ESCAPE | BACKSPACE | ENTER) => self.device_view = DeviceView::List,
                _ => return Ok(()),
            }
            self.show_devices()
        }

        #[inline(never)]
        fn radio(&mut self) -> Option<bluetooth_page::Now> {
            self.procs.as_deref_mut()?.radio()
        }

        /// WolfMonitor's last page: Bluetooth's keyboards and mice (ADR-0554).
        #[inline(never)]
        fn show_radio(&mut self) -> Result<(), DeskError> {
            let (now, mut text) = (self.radio(), Line::<1536>::new());
            self.radio_page.text(now.as_ref(), self.setup.words, &mut |part| text.put(part));
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// Do what the page asked for, and show how it is then.
        #[inline(never)]
        fn ask_radio(&mut self, ask: Option<bluetooth_page::Ask>) -> Result<(), DeskError> {
            use super::desktop_shell::BluetoothAsk;
            if let (Some(ask), Some(procs)) = (ask, self.procs.as_deref_mut()) {
                let ask = match ask {
                    bluetooth_page::Ask::Find => BluetoothAsk::Find,
                    bluetooth_page::Ask::Pair(number) => BluetoothAsk::Pair(number),
                    bluetooth_page::Ask::Forget(number) => BluetoothAsk::Forget(number),
                };
                if let Err(why) = procs.bluetooth(ask, &mut |_| {}) {
                    self.radio_page.refused(why);
                }
            }
            self.show_radio()
        }

        /// WolfMonitor's sensors: power and temperature (ADR-0478).
        #[inline(never)]
        fn show_sensors(&mut self) -> Result<(), DeskError> {
            let mut text = Line::<768>::new();
            text.put(b"\x1b[?25l\x1b[H\x1b[2J");
            let readings = self.procs.as_deref_mut().map(|procs| procs.sensors()).unwrap_or_default();
            // One more would scroll the first away.
            let mut left = MONITOR_ROWS;
            let mut put = |line: core::fmt::Arguments<'_>| {
                if left == 0 {
                    return;
                }
                text.put(if left == MONITOR_ROWS { b" " } else { b"\r\n " });
                let _ = core::fmt::write(&mut text, line);
                left -= 1;
            };
            if !sensor_lines(&readings, &mut put) {
                put(format_args!("No battery, temperature or fan"));
            }
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.speeds(&mut put);
            }
            self.write_monitor(text.as_bytes())?;
            Ok(())
        }

        /// The machine read again and the input interrupts counted so far:
        /// WolfMonitor shows them, and what WolfFS and the desktop are
        /// using, at once. Returns what to repaint.
        pub fn sample(&mut self, facts: Facts, irqs: (usize, usize), screen: &mut dyn Output) -> Result<Option<Rect>, DeskError> {
            self.facts = self.complete(facts);
            self.tell_time(facts.unix)?;
            self.irqs = irqs;
            self.show_monitor()?;
            self.compose(screen)
        }

        /// WolfSettings' text for the values in use.
        /// WolfFiles' listing or the file it shows.
        fn show_files(&mut self) -> Result<(), DeskError> {
            let window = &mut *self.files_window;
            let (cols, rows) = window.grid();
            self.files.grid = (cols, rows);
            self.files.peek_at();
            self.files.text_to(cols, rows, &mut |bytes| {
                window.term.feed(bytes);
                Some(())
            });
            self.files_window.redraw(&mut self.desktop)?;
            Ok(())
        }

        /// Write the layout and pointer speed in use to WolfFS, in one
        /// transaction, and say on WolfSettings' last row how it went.
        fn store_settings(&mut self) -> Result<(), DeskError> {
            // Another machine waits on the disk: one change, and it is lost.
            if self.comes_back() {
                return Ok(());
            }
            let mut text = [0u8; wolf_settings::FILE_BYTES];
            let n = wolf_settings::store((self.layout, self.other), self.speed, self.audio, self.setup, self.zone, self.chosen, &mut text);
            let written = self.files.write_file(wolf_settings::FILE, &text[..n]).is_ok();
            (self.stored, self.stored_network) = (Some(written), false);
            self.settings_saves += u64::from(written);
            self.show_settings()?;
            self.show_files()
        }

        /// Change what the user decided about the network, and keep it.
        #[inline(never)]
        fn decide_network(&mut self, change: &mut dyn FnMut(&mut Policy) -> bool) -> Result<(), DeskError> {
            let mut changed = false;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.net_policy(&mut |policy| {
                    changed = change(policy);
                    changed
                });
            }
            if changed { self.store_network() } else { Ok(()) }
        }

        /// Whether the user decided anything about the network.
        #[inline(never)]
        fn network_decided(&mut self) -> bool {
            let mut decided = false;
            if let Some(procs) = self.procs.as_deref_mut() {
                procs.net_policy(&mut |policy| {
                    decided = !policy.damaged && *policy != Policy::new();
                    false
                });
            }
            decided
        }

        /// Write what the user decided about the network to WolfFS.
        #[inline(never)]
        fn store_network(&mut self) -> Result<(), DeskError> {
            let Some(procs) = self.procs.as_deref_mut() else { return Ok(()) };
            let mut text = [0u8; net_policy::FILE_BYTES];
            let mut n = 0;
            procs.net_policy(&mut |policy| {
                n = policy.store(&mut text);
                false
            });
            let written = self.files.write_file(net_policy::FILE, &text[..n]).is_ok();
            (self.stored, self.stored_network) = (Some(written), true);
            self.show_settings()?;
            self.show_files()
        }

        /// What WolfFS keeps of it holds from now on; without such a file,
        /// what a new system starts with. A file that is there but cannot be
        /// read keeps the network off.
        #[inline(never)]
        fn apply_network(&mut self) {
            let Some(procs) = self.procs.as_deref_mut() else { return };
            let mut text = [0u8; 2 * net_policy::FILE_BYTES];
            let kept = match self.files.read_file(net_policy::FILE, &mut text) {
                Ok(n) => Policy::load(&text[..n]),
                Err(_) if !self.files.exists(net_policy::FILE) => Policy::new(),
                Err(_) => Policy::load(b"?"),
            };
            procs.net_policy(&mut |policy| {
                *policy = kept;
                true
            });
        }

        /// The network as WolfSettings shows it.
        #[inline(never)]
        fn network_now(&mut self) -> wolf_settings::Net {
            let Some(procs) = self.procs.as_deref_mut() else { return wolf_settings::Net::default() };
            let mut net = wolf_settings::Net {
                state: match procs.network(&mut |_| {}) {
                    None => NetNow::NoDevice,
                    Some(now) if !now.link => NetNow::NoLink,
                    Some(now) if now.address.is_none() && now.address6.is_none() => NetNow::NoAddress,
                    Some(_) => NetNow::Connected,
                },
                ..wolf_settings::Net::default()
            };
            procs.net_policy(&mut |policy| {
                (net.off, net.rules) = (policy.off, policy.rules().count());
                net.apps = wolf_settings::NET_APPS.map(|app| policy.access(app));
                false
            });
            net
        }

        /// Use the settings kept in WolfFS, if the file is there: each
        /// value it holds that the desktop offers. Nothing is written back.
        fn apply_stored(&mut self) -> Result<(), DeskError> {
            self.apply_spaces();
            let mut text = [0u8; 4 * wolf_settings::FILE_BYTES];
            let Ok(n) = self.files.read_file(wolf_settings::FILE, &mut text) else {
                return Ok(());
            };
            let stored = wolf_settings::load(&text[..n]);
            self.other = stored.other.unwrap_or(self.other);
            if let Some(layout) = stored.layout.filter(|&layout| layout != self.layout) {
                self.set_layout(layout)?;
            }
            if let Some(speed) = stored.speed {
                self.speed = speed;
            }
            if let Some(volume) = stored.volume { self.audio.set_volume(volume); }
            if let Some(muted) = stored.muted { self.audio.set_muted(muted); }
            if let Some(zone) = stored.zone { self.zone = zone; }
            // Sizes the user confirmed, where the screen still offers them.
            for (screen, chosen) in stored.screens.into_iter().enumerate() {
                let Some(size) = chosen else { continue };
                self.chosen[screen] = chosen;
                let info = self.infos()[screen];
                if info.size != size && size.is_none_or(|size| info.offers(size)) {
                    self.set_screen(screen, size)?;
                }
            }
            if let Some(setup) = stored.setup {
                // Kept from other screens, it may not fit these.
                let before = core::mem::replace(&mut self.setup, setup);
                for (n, size) in self.sizes().into_iter().enumerate() {
                    if size.is_some_and(|size| self.shown_as(n, size, display_viewport::AUTO).is_none()) {
                        self.setup.turns[n] = before.turns[n];
                    }
                }
                self.lay_out()?;
            }
            self.show_settings()
        }

        /// Audio preferences used by the kernel-owned WolfAudio service.
        pub const fn audio_controls(&self) -> wolfos_model::audio_service::Controls { self.audio }

        /// Settings written to WolfFS so far.
        pub const fn settings_saves(&self) -> u64 {
            self.settings_saves
        }

        /// WolfEditor's text and note, drawn again: fed to its window as
        /// the editor lays it out, then drawn once.
        fn show_editor(&mut self) -> Result<(), DeskError> {
            let (cols, rows) = self.editor_window.grid();
            let window = &mut *self.editor_window;
            self.editor.render_to(cols, rows, &mut |bytes| {
                window.term.feed(bytes);
                Some(())
            });
            self.editor_window.redraw(&mut self.desktop)?;
            Ok(())
        }

        /// Files WolfEditor saved so far, and the last one's size.
        pub const fn editor_saves(&self) -> (u64, usize) {
            self.saves
        }

        /// The file WolfEditor edits, empty for a new text.
        pub fn editor_path(&self) -> &str {
            self.editor.path()
        }

        /// How many files WolfFiles has read and checked, and the last
        /// one's size.
        pub const fn files_opened(&self) -> (u64, usize) {
            self.opened
        }

        #[cfg(wolfos_desktop)]
        pub fn files_viewing_archive(&self) -> bool {
            self.files.viewing_archive()
        }

        /// WolfFiles' volume: generation, file count and free blocks.
        pub fn files_summary(&self) -> Option<(u64, usize, u64)> {
            self.files.summary()
        }

        /// The path WolfFiles shows: a folder, or the file read.
        pub fn files_path<'o>(&self, out: &'o mut [u8; wolf_files::PATH_BYTES]) -> &'o str {
            self.files.path(out)
        }

        fn show_settings(&mut self) -> Result<(), DeskError> {
            let (names, screens) = ((self.layout.name().as_bytes(), self.other.name().as_bytes()), self.infos());
            self.settings.net = self.network_now();
            self.settings.radio = self.radio().map(|now| now.counts());
            self.settings.device = self.facts.device.decision;
            self.settings.panel = self.facts.panel.map(|now| now.level);
            self.settings.files = super::desktop_shell::Volume::sealing(&mut ShellVolume(&mut *self.files, &mut self.spare));
            self.settings.tpm = self.facts.tpm;
            let free = self.facts.total_frames.saturating_sub(self.facts.metadata_frames + self.facts.allocated_frames);
            self.settings.known = wolf_settings::Known {
                build: self.facts.machine.build,
                cpu: self.facts.machine.cpu,
                cpus: self.facts.cpus,
                memory: (free as u64 / 256, self.facts.total_frames as u64 / 256),
                virtual_by: self.facts.machine.hypervisor,
                on_disk: self.files.on_disk(),
                room: self.files.summary().map(|(_, _, free)| (free * wolf_files::BLOCK as u64 / 1024, self.files.capacity_kib())),
                disk: self.files.disk_kib(),
                parts: if self.settings.about("Storage") { self.files.partitions() } else { [None; 2] },
                battery: self.charge.map(|(percent, flow)| (percent, flow == Flow::Charging)),
                no_sleep: self.facts.no_sleep,
                // Only who looks at it has the disk asked.
                system: if self.settings.about("Recovery") { self.files.system() } else { None }.and_then(Result::ok).map(|state| {
                    let state = installed(state);
                    wolf_settings::System { starts: state.active as u8, before: state.previous, trial: state.trial, gave_up: state.gave_up }
                }),
            };
            (self.settings.habits, self.settings.zone) = (self.setup.habits, self.zone);
            let window = &mut *self.settings_window;
            self.settings.sound = self.speaker.borrow().heard;
            self.settings.text(names, self.speed, self.audio, self.setup, screens, &mut |bytes| window.term.feed(bytes));
            words::say(wolf_settings::stored_note(self.stored, self.stored_network, self.progress.waits()), self.setup.words, &mut |part| window.term.feed(part));
            self.settings_window.redraw(&mut self.desktop)?;
            self.show_panel()
        }
    }

    /// As much of `text` as `room` cells hold, with a sign that there is more.
    fn cells(text: &str, room: usize) -> Line<{ 4 * notices::BYTES }> {
        let mut line = Line::new();
        let width = |text: &str| text.chars().map(wolfos_model::unicode_text::width).sum::<usize>();
        if width(text) <= room {
            line.put(text.as_bytes());
            return line;
        }
        let mut left = room.saturating_sub(1);
        for ch in text.chars() {
            let wide = wolfos_model::unicode_text::width(ch);
            if wide > left {
                break;
            }
            left -= wide;
            line.put(ch.encode_utf8(&mut [0; 4]).as_bytes());
        }
        line.put("…".as_bytes());
        line
    }

    /// Bytes typed for a line of text: for Ctrl+V the clipboard's first line
    /// without what acts, so that a paste never runs a command or moves the
    /// cursor.
    fn paste<'b>(typed: &'b [u8], clipboard: &[u8], room: &'b mut [u8; PASTE_BYTES]) -> &'b [u8] {
        if typed != [CTRL_V] {
            return typed;
        }
        let line = clipboard.split(|&b| b == b'\n' || b == b'\r').next().unwrap_or(b"");
        let mut n = 0;
        for c in core::str::from_utf8(line).unwrap_or("").chars().filter(|&c| !wolfos_model::unicode_text::acts(c)) {
            if n + c.len_utf8() > PASTE_BYTES {
                break;
            }
            n += c.encode_utf8(&mut room[n..]).len();
        }
        &room[..n]
    }

    /// The layout a step on from `layout` in WolfSettings' order.
    fn step_layout(layout: KeyLayout, step: i8) -> KeyLayout {
        let next = (layout.place() as isize + isize::from(step)).rem_euclid(KeyLayout::COUNT as isize);
        KeyLayout::at(next as usize)
    }

    fn free_mib(facts: &Facts) -> u64 {
        let usable = facts.total_frames.saturating_sub(facts.metadata_frames);
        usable.saturating_sub(facts.allocated_frames) as u64 / 256
    }

    /// What WolfMonitor's CPU column needs: each listed process's ticks at
    /// the last sample, and its share of the ticks between the last two.
    struct CpuSample {
        at: u64,
        ticks: [(u64, u64); usage::MOST],
        shown: [(u64, u8); usage::MOST],
    }

    impl CpuSample {
        const fn new() -> Self {
            Self { at: 0, ticks: [(0, 0); usage::MOST], shown: [(0, 0); usage::MOST] }
        }

        /// Sample at tick `now`. A process first seen counts every tick it
        /// ran as since the last sample.
        fn take(&mut self, now: u64, procs: &mut dyn Processes) {
            let window = now.saturating_sub(self.at);
            if window == 0 {
                return;
            }
            let (mut ticks, mut shown) = ([(0, 0); usage::MOST], [(0, 0); usage::MOST]);
            let mut n = 0;
            procs.each(&mut |info| {
                if n < usage::MOST {
                    let before = self.ticks.iter().find(|(pid, _)| *pid == info.pid).map_or(0, |(_, t)| *t);
                    let used = info.ticks.saturating_sub(before);
                    ticks[n] = (info.pid, info.ticks);
                    shown[n] = (info.pid, (used * 100 / window).min(100) as u8);
                    n += 1;
                }
            });
            (self.at, self.ticks, self.shown) = (now, ticks, shown);
        }

        fn percent(&self, pid: u64) -> u8 {
            self.shown.iter().find(|(p, _)| *p == pid && pid != 0).map_or(0, |(_, percent)| *percent)
        }
    }

    /// Each processor's share of the clock spent running programs between
    /// two samples (ADR-0360).
    struct CoreSample {
        last: Option<CoreTicks>,
        shown: [Option<u8>; CORES],
    }

    impl CoreSample {
        const fn new() -> Self {
            Self { last: None, shown: [None; CORES] }
        }

        /// Sample `now`; nothing is shown until two samples a tick or more
        /// apart, or where the processors are not counted.
        fn take(&mut self, now: Option<CoreTicks>) {
            let Some(now) = now else {
                (self.last, self.shown) = (None, [None; CORES]);
                return;
            };
            let Some(last) = self.last else {
                self.last = Some(now);
                return;
            };
            let window = now.clock.saturating_sub(last.clock);
            if window == 0 {
                return;
            }
            for (core, shown) in self.shown.iter_mut().enumerate() {
                *shown = now.busy[core].map(|busy| {
                    let used = busy.saturating_sub(last.busy[core].unwrap_or(0));
                    (used * 100 / window).min(100) as u8
                });
            }
            self.last = Some(now);
        }
    }

    /// Text for a window, cut at `N` bytes.
    struct Line<const N: usize> {
        bytes: [u8; N],
        len: usize,
    }

    impl<const N: usize> core::fmt::Write for Line<N> {
        fn write_str(&mut self, text: &str) -> core::fmt::Result {
            self.put(text.as_bytes());
            Ok(())
        }
    }

    impl<const N: usize> Line<N> {
        const fn new() -> Self {
            Self { bytes: [0; N], len: 0 }
        }

        fn put(&mut self, bytes: &[u8]) {
            let room = N - self.len;
            let take = bytes.len().min(room);
            self.bytes[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
        }

        /// Words of the desktop's own, in its language (ADR-0533).
        fn say(&mut self, text: &[u8], language: Language) {
            words::say(text, language, &mut |part| self.put(part));
        }

        /// The text, up to where it is no longer whole characters.
        fn as_str(&self) -> &str {
            match core::str::from_utf8(self.as_bytes()) {
                Ok(text) => text,
                Err(error) => core::str::from_utf8(&self.as_bytes()[..error.valid_up_to()]).unwrap_or(""),
            }
        }

        fn number(&mut self, mut value: u64) {
            let mut digits = [0u8; 20];
            let mut at = digits.len();
            loop {
                at -= 1;
                digits[at] = b'0' + (value % 10) as u8;
                value /= 10;
                if value == 0 {
                    break;
                }
            }
            let digits = digits;
            self.put(&digits[at..]);
        }

        /// `value` right-aligned in `width` columns.
        fn padded(&mut self, value: u64, width: usize) {
            let mut digits = Line::<20>::new();
            digits.number(value);
            for _ in digits.len..width {
                self.put(b" ");
            }
            self.put(digits.as_bytes());
        }

        /// `value` in hex with no leading zeros.
        fn hex_minimal(&mut self, value: u64) {
            let nibbles = (64 - value.leading_zeros()).div_ceil(4).max(1);
            for at in (0..nibbles).rev() {
                self.put(&[b"0123456789abcdef"[(value >> (at * 4) & 0xf) as usize]]);
            }
        }

        fn as_bytes(&self) -> &[u8] {
            &self.bytes[..self.len]
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        const SHIFT: u16 = 0xe1;

        fn facts() -> Facts {
            Facts {
                tpm: false,
                sound: false,
                cpus: 2,
                width: 1024,
                height: 768,
                pci_devices: 6,
                pci_displays: 1,
                pci_networks: 1,
                pci_storage: 1,
                total_frames: 131_072,
                metadata_frames: 4,
                allocated_frames: 1_024,
                setup: Setup::PLAIN,
                screens: Default::default(),
                unix: None,
                zone: 0,
                power_plan: true,
                no_sleep: None,
                panel: None,
                device: Default::default(),
                machine: Default::default(),
            }
        }

        const SCREEN_PIXELS: usize = SCREENS * (MAX_WIDTH * MAX_HEIGHT) as usize;

        /// The canvas at 100%, its rows one after another.
        impl Output for Vec<u32> {
            fn show(&mut self, desk: &Desk<'_>, changes: &Changes) {
                use wolfos_model::{display_viewport::{Area, Viewport}, paint};
                let (width, height) = desk.canvas();
                // Moved pixels are moved, not painted: they must be right.
                if let Some(slide) = changes.slide {
                    let from = slide.from;
                    let rows = |y: u32| (y * width + from.x) as usize..(y * width + from.x + from.width) as usize;
                    let was: Vec<Vec<u32>> = (from.y..from.y + from.height).map(|y| self[rows(y)].to_vec()).collect();
                    for (y, row) in (from.y as i32 + slide.by.1..).zip(was) {
                        for (x, pixel) in (from.x as i32 + slide.by.0..).zip(row) {
                            if (0..width as i32).contains(&x) && (0..height as i32).contains(&y) {
                                self[y as usize * width as usize + x as usize] = pixel;
                            }
                        }
                    }
                }
                let (mut slots, mut samples, mut pool) = (vec![None; paint::SLOTS], vec![0; paint::SAMPLES], vec![0; paint::POOL]);
                let mut glyphs = Glyphs::new(&mut slots, &mut samples, &mut pool);
                let map = Map::new(Viewport::scaled(1920, 1080, 100).unwrap(), 0, 0);
                let mut tile = Vec::new();
                for Rect { x, y, width: w, height: h } in changes.iter() {
                    tile.resize((w * h) as usize, 0);
                    let mut painter = Painter::new(&mut tile, map, Area { x, y, width: w, height: h }, &mut glyphs).unwrap();
                    desk.paint(&mut painter);
                    for (row, line) in tile.chunks(w as usize).enumerate() {
                        let at = (y as usize + row) * width as usize + x as usize;
                        self[at..at + w as usize].copy_from_slice(line);
                    }
                }
            }
        }

        fn closed<const C: usize, const R: usize>(layout: Layout) -> Box<TerminalWindow<C, R>> {
            let mut slot = Box::new_uninit();
            TerminalWindow::closed(&mut slot, layout);
            // SAFETY: `closed` wrote all of it.
            unsafe { slot.assume_init() }
        }

        struct Bufs {
            screen: Vec<u32>,
            settings_window: Box<SettingsWindow>,
            terminal_window: Box<Term>,
            wolf_files: Box<Files<'static>>,
            files_window: Box<FilesWindow>,
            editor_window: Box<EditorWindow>,
            wolf_editor: Box<Editor>,
            programs: [Vec<u32>; app_windows::SLOTS],
            program_depth: Vec<u16>,
            program_images: Vec<u32>,
            image_memory: ImageMemory,
            program_windows: AppWindows,
            input: Box<Input>,
            reader: Box<Reader>,
            helper: Box<Helper>,
            speaker: RefCell<Speaker>,
            console: Box<Console>,
        }

        fn bufs() -> Bufs {
            Bufs {
                screen: vec![0; SCREEN_PIXELS],
                settings_window: closed(Layout::Us),
                terminal_window: {
                    let mut window: Box<Term> = closed(Layout::TurkishQ);
                    // SAFETY: all of it zero is an empty one.
                    window.keep_in(Box::leak(unsafe { Box::<super::super::terminal::Past>::new_zeroed().assume_init() }));
                    window
                },
                wolf_files: Box::new(Files::start(Box::leak(vec![0u8; wolf_files::RAM_BYTES].into_boxed_slice()))),
                files_window: closed(Layout::Us),
                editor_window: closed(Layout::TurkishQ),
                wolf_editor: Box::new(Editor::new()),
                programs: core::array::from_fn(|_| vec![0; PROGRAM_PIXELS]),
                program_depth: vec![0; PROGRAM_PIXELS],
                program_images: vec![0; IMAGE_POOL],
                // Stale on purpose: opening the desktop must reset it.
                image_memory: ImageMemory::new(IMAGE_ALIGN, IMAGE_ALIGN),
                program_windows: AppWindows::new(),
                input: Box::new(Input::new()),
                reader: Box::new(Reader::new()),
                helper: Box::new(Helper::new()),
                speaker: RefCell::new(Speaker::new()),
                console: Box::new(Console::new()),
            }
        }

        fn another_tab<'a>() -> Option<Tab<'a>> {
            Some(Tab { term: Box::leak(closed(Layout::TurkishQ)), shell: Box::leak(Box::new(Shell::new())), console: Box::leak(Box::new(Console::new())) })
        }

        /// Open a desk on every buffer but the screen.
        macro_rules! open {
            ($w:expr, $h:expr, $b:ident) => {
                Desk::open(
                    $w,
                    $h,
                    Buffers {
                        settings_window: &mut $b.settings_window,
                        terminal_window: &mut $b.terminal_window,
                        wolf_files: &mut $b.wolf_files,
                        files_window: &mut $b.files_window,
                        editor_window: &mut $b.editor_window,
                        wolf_editor: &mut $b.wolf_editor,
                        programs: {
                            $b.programs.each_mut().map(|pixels| pixels.as_mut_slice())
                        },
                        program_depth: &mut $b.program_depth,
                        program_images: &mut $b.program_images,
                        image_memory: &mut $b.image_memory,
                        program_windows: &mut $b.program_windows,
                        input: &mut $b.input,
                        reader: &mut $b.reader,
                        helper: &mut $b.helper,
                        speaker: &$b.speaker,
                        console: &mut $b.console,
                        more: another_tab,
                        words: Words::NONE,
                    },
                )
            };
        }

        /// US-positioned HID usages for lower-case ASCII, space and Enter.
        fn usage(c: u8) -> u16 {
            match c {
                b'a'..=b'z' => 0x04 + u16::from(c - b'a'),
                b'1'..=b'9' => 0x1e + u16::from(c - b'1'),
                b'0' => 0x27,
                b' ' => 0x2c,
                b'\r' => 0x28,
                b'.' => 0x37,
                _ => panic!("no usage for {c}"),
            }
        }

        fn type_line(desk: &mut Desk<'_>, line: &[u8], screen: &mut dyn Output) -> Outcome {
            let mut last = None;
            for &c in line {
                desk.key(usage(c), true, facts, screen).unwrap();
                last = Some(desk.key(usage(c), false, facts, screen).unwrap());
                if c == b'\r' {
                    // The press ran it; the release changes nothing.
                }
            }
            last.unwrap()
        }

        fn row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.terminal().row_text(row))
        }

        /// The terminal keeps ISO-8859-9 cells; decode the six Turkish letters.
        fn latin5(bytes: &[u8]) -> String {
            bytes
                .iter()
                .map(|&b| match b {
                    0xd0 => 'Ğ',
                    0xdd => 'İ',
                    0xde => 'Ş',
                    0xf0 => 'ğ',
                    0xfd => 'ı',
                    0xfe => 'ş',
                    other => char::from(other),
                })
                .collect::<String>()
                .trim_end_matches(['\0', ' '])
                .to_string()
        }

        fn rows(desk: &Desk<'_>) -> Vec<String> {
            (0..ROWS).map(|r| row(desk, r)).collect()
        }

        #[test]
        fn the_desktop_fits_every_screen() {
            assert_eq!(size(639, 480), None);
            assert_eq!(size(640, 479), None);
            assert_eq!(size(640, 480), Some((640, 480)));
            assert_eq!(size(1920, 1080), Some((1280, 720)));
            // No canvas is cut to a size known beforehand.
            assert_eq!(size(1366, 768), Some((1366, 768)));
            assert_eq!(size(3440, 1440), Some((1720, 720)));
            assert_eq!(size(7680, 4320), Some((1920, 1080)));
            let mut b = bufs();
            assert!(matches!(open!(639, 480, b), Err(DeskError::Screen)));
            assert!(matches!(open!(MAX_WIDTH + 1, 600, b), Err(DeskError::Screen)));
            for (w, h) in [(MIN_WIDTH, MIN_HEIGHT), (800, 600), (1280, 720), (1366, 768), (3440, 1440), (MAX_WIDTH, MAX_HEIGHT)] {
                let mut b = bufs();
                let mut desk = open!(w, h, b).unwrap();
                let area = desk.start(facts(), &mut b.screen).unwrap().unwrap();
                assert_eq!((area.x, area.y, area.width, area.height), (0, 0, w, h));
                assert_eq!(desk.focused(), Some(TERMINAL_ID));
            }
        }

        #[test]
        fn start_shows_the_banner_prompt_and_status() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(row(&desk, 0).starts_with("WolfOS desktop terminal."));
            assert_eq!(row(&desk, 1), "wolf:~$");
            let status = String::from_utf8_lossy(&desk.status().row_text(0)).to_string();
            assert!(status.contains("WolfOS"), "{status}");
            assert!(status.contains("layout tr-q"));
            assert!(status.contains("cpus 2"));
            assert!(status.contains("free 507 MiB"), "{status}");
            assert!(status.contains("display 1024x768"));
            // Every pixel of the desktop was painted.
            assert!(b.screen[..800 * 600].iter().all(|&p| p >> 24 == 0xff));
        }

        #[test]
        fn the_brightness_is_chosen_where_there_is_a_screen_for_it() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_layout(KeyLayout::Us).unwrap();
            type_line(&mut desk, b"brightness 40\r", &mut b.screen);
            desk.brighten(1).unwrap();
            assert_eq!(desk.setup.bright, 0);
            let now = |level| Some(wolfos_model::panel_light::Now { level, darker: 30, brighter: 50 });
            desk.tell_panel(now(80)).unwrap();
            type_line(&mut desk, b"brightness 40\r", &mut b.screen);
            assert_eq!(desk.setup.bright, 40);
            desk.tell_panel(now(40)).unwrap();
            desk.brighten(1).unwrap();
            assert_eq!(desk.setup.bright, 50);
            // What else is known is read anew; this is not.
            desk.sample(facts(), (0, 0), &mut b.screen).unwrap();
            type_line(&mut desk, b"brightness down\r", &mut b.screen);
            assert_eq!(desk.setup.bright, 30);
        }

        #[test]
        fn a_typed_command_runs_and_repaints_only_the_terminal() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let out = desk.key(usage(b'm'), true, facts, &mut b.screen).unwrap();
            assert_eq!((out.ran, out.action), (None, Action::None));
            let area = out.repaint.expect("the echo is shown");
            assert!(area.width < 800 && area.height < 600);
            assert_eq!(row(&desk, 1), "wolf:~$ m");
            // A release changes nothing on screen.
            let out = desk.key(usage(b'm'), false, facts, &mut b.screen).unwrap();
            assert_eq!(out.repaint, None);
            type_line(&mut desk, b"em\r", &mut b.screen);
            let text = rows(&desk);
            assert_eq!(text[1], "wolf:~$ mem");
            assert_eq!(text[2], "memory (4 KiB frames)");
            assert!(text.iter().any(|r| r == "  free: 130044 (507 MiB)"), "{text:?}");
            assert!(text.iter().any(|r| r == "wolf:~$"));
        }

        #[test]
        fn the_press_that_runs_a_command_reports_it() {
            let mut b = bufs();
            let mut desk = open!(640, 480, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for c in b"help" {
                desk.key(usage(*c), true, facts, &mut b.screen).unwrap();
                desk.key(usage(*c), false, facts, &mut b.screen).unwrap();
            }
            let out = desk.key(0x28, true, facts, &mut b.screen).unwrap();
            assert_eq!((out.ran, out.action), (Some("help"), Action::None));
            assert!(out.repaint.is_some());
        }

        #[test]
        fn layout_us_changes_the_keymap_and_the_status_bar() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // On Turkish Q the key at US ';' types 'ş'.
            desk.key(0x33, true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ ş");
            desk.key(0x2a, true, facts, &mut b.screen).unwrap();
            let out = type_line(&mut desk, b"layout us\r", &mut b.screen);
            let _ = out;
            assert_eq!(desk.layout(), KeyLayout::Us);
            let status = String::from_utf8_lossy(&desk.status().row_text(0)).to_string();
            assert!(status.contains("layout us"), "{status}");
            desk.key(0x33, true, facts, &mut b.screen).unwrap();
            assert!(rows(&desk).iter().any(|r| r == "wolf:~$ ;"), "{:?}", rows(&desk));
        }

        #[test]
        fn shifted_keys_and_power_actions_reach_the_kernel() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.key(SHIFT, true, facts, &mut b.screen).unwrap();
            desk.key(usage(b'h'), true, facts, &mut b.screen).unwrap();
            desk.key(SHIFT, false, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ H");
            desk.key(0x2a, true, facts, &mut b.screen).unwrap();
            for c in b"halt" {
                desk.key(usage(*c), true, facts, &mut b.screen).unwrap();
            }
            let out = desk.key(0x28, true, facts, &mut b.screen).unwrap();
            assert_eq!((out.ran, out.action), (Some("halt"), Action::Halt));
        }

        #[test]
        fn the_status_bar_never_takes_the_keys() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // A click on the status bar focuses it; its keys go nowhere.
            let mut held = 0;
            desk.pointer(-10_000, -10_000, 0, &mut held, &mut b.screen).unwrap();
            desk.pointer(100 + 20, 4 + 3, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.focused(), Some(STATUS_ID));
            let out = desk.key(usage(b'x'), true, facts, &mut b.screen).unwrap();
            assert_eq!(out.ran, None);
            assert_eq!(row(&desk, 1), "wolf:~$");
            // A click on the terminal gives it the keys back.
            desk.pointer(200, 200, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            desk.key(usage(b'x'), true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ x");
        }

        #[test]
        fn the_pointer_starts_centred_and_stays_on_the_screen() {
            let mut b = bufs();
            let mut desk = open!(640, 480, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.pointer_at(), (320, 240));
            let mut held = 0;
            // A bare move repaints nothing: the arrow is drawn when shown.
            assert_eq!(desk.pointer(5, -7, 0, &mut held, &mut b.screen).unwrap(), None);
            assert_eq!(desk.pointer_at(), (325, 233));
            desk.pointer(10_000, 10_000, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.pointer_at(), (639, 479));
            desk.pointer(-10_000, -10_000, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.pointer_at(), (0, 0));
        }

        #[test]
        fn dragging_with_left_gui_moves_the_terminal_and_repaints_both_places() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            let (x0, y0, w, h) = desk.window(TERMINAL_ID).unwrap();
            // The terminal opens at its first grid, not its largest.
            assert_eq!((w, h), ((COLS * CELL_W) as u32, (ROWS * CELL_H) as u32));
            assert_eq!(desk.window(99), None);
            let mut held = 0;
            // Without Left GUI a press only focuses; nothing moves.
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(30, 20, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.window(TERMINAL_ID).unwrap(), (x0, y0, w, h));
            // With it held the window follows the pointer.
            desk.key(0xe3, true, facts, &mut b.screen).unwrap();
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            let area = desk.pointer(-40, -16, 1, &mut held, &mut b.screen).unwrap().expect("moved");
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            desk.key(0xe3, false, facts, &mut b.screen).unwrap();
            assert_eq!(desk.window(TERMINAL_ID).unwrap(), (x0 - 40, y0 - 16, w, h));
            // Its frame followed.
            let (fx, fy, _, _) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert_eq!((fx + OFFSET.0, fy + OFFSET.1), (x0 - 40, y0 - 16));
            // The repaint covers where it was and where it is.
            assert!(area.x as i32 <= x0 - 40 && area.y as i32 <= y0 - 16);
            assert!(area.x + area.width >= x0 as u32 + w && area.y + area.height >= y0 as u32 + h);
            // The background shows where the window no longer is.
            let right = (x0 as u32 + w - 1) as usize;
            let bottom = (y0 as u32 + h - 1) as usize;
            assert_eq!(b.screen[bottom * 800 + right], BACKGROUND);
            // Keys still reach the moved terminal.
            desk.key(usage(b'x'), true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ x");
        }

        #[test]
        fn errors_name_their_cause() {
            let mut b = bufs();
            let error = open!(100, 100, b).err().unwrap();
            assert_eq!(format!("{error}"), "screen");
            assert_eq!(format!("{}", DeskError::from(Error::InvalidImage)), "compositor_InvalidImage");
            assert_eq!(format!("{}", DeskError::from(RouteError::InvalidButton)), "route_InvalidButton");
        }

        fn mon_row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.monitor().row_text(row))
        }

        /// Move the pointer to (`x`, `y`) from wherever it is.
        fn to(desk: &mut Desk<'_>, x: i32, y: i32, held: &mut u8, screen: &mut dyn Output) {
            let (px, py) = desk.pointer_at();
            let buttons = *held;
            desk.pointer(x - px, y - py, buttons, held, screen).unwrap();
            assert_eq!(desk.pointer_at(), (x, y));
        }

        fn click(desk: &mut Desk<'_>, x: i32, y: i32, screen: &mut dyn Output) {
            let mut held = 0;
            to(desk, x, y, &mut held, screen);
            desk.pointer(0, 0, 1, &mut held, screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, screen).unwrap();
        }

        fn alt_tab(desk: &mut Desk<'_>, screen: &mut dyn Output) {
            for (usage, down) in [(LEFT_ALT, true), (TAB, true), (TAB, false), (LEFT_ALT, false)] {
                let out = desk.key(usage, down, facts, screen).unwrap();
                assert_eq!(out.ran, None);
            }
        }

        fn title_pixel(desk: &Desk<'_>, app: u32, screen: &[u32]) -> u32 {
            let (x, y, _, _) = desk.window(app + FRAME).unwrap();
            screen[(y as usize + 2) * 800 + x as usize + 12]
        }

        #[test]
        fn every_application_has_a_frame_right_below_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let order: Vec<u32> = desk.order().collect();
            assert_eq!(
                order,
                // The hidden launcher sits below the focused terminal.
                [
                    STATUS_ID,
                    // Hidden until an input method has something to show.
                    INPUT_ID,
                    // And until the screen reader is on.
                    CAPTION_ID,
                    // And until it is wanted.
                    BOARD_ID,
                    // And while no window is carried to an edge.
                    SNAP_IDS[0],
                    SNAP_IDS[1],
                    SNAP_IDS[2],
                    SNAP_IDS[3],
                    // And until the task view is opened.
                    PANEL_ID,
                    // And while no program asks anything.
                    QUESTION_ID,
                    VIEW_ID,
                    PREVIEW_ID,
                    // The program windows, hidden until a program opens one.
                    PROGRAM_IDS[0] + FRAME,
                    PROGRAM_IDS[0],
                    PROGRAM_IDS[1] + FRAME,
                    PROGRAM_IDS[1],
                    PROGRAM_IDS[2] + FRAME,
                    PROGRAM_IDS[2],
                    PROGRAM_IDS[3] + FRAME,
                    PROGRAM_IDS[3],
                    MONITOR_ID + FRAME,
                    MONITOR_ID,
                    SETTINGS_ID + FRAME,
                    SETTINGS_ID,
                    FILES_ID + FRAME,
                    FILES_ID,
                    EDITOR_ID + FRAME,
                    EDITOR_ID,
                    LAUNCHER_ID,
                    TERMINAL_ID + FRAME,
                    TERMINAL_ID,
                    TASKBAR_ID
                ]
            );
            for app in APPS {
                let (cx, cy, cw, ch) = desk.window(app).unwrap();
                let (fx, fy, fw, fh) = desk.window(app + FRAME).unwrap();
                assert_eq!((fx + OFFSET.0, fy + OFFSET.1), (cx, cy));
                // WolfTerminal's frame carries the resize strip below.
                let outer = if resizable(app) { window_frame::outer_resizable } else { window_frame::outer };
                assert_eq!(outer(cw, ch), (fw, fh));
                assert_eq!(app_of(app + FRAME), Some(app));
            }
            assert_eq!(app_of(STATUS_ID), None);
            assert_eq!(app_of(STATUS_ID + FRAME), None);
            // The focused terminal's title bar is the active colour.
            assert_eq!(title_pixel(&desk, TERMINAL_ID, &b.screen), window_frame::title_colour(true));
            // The monitor's is not, where it shows beside the terminal.
            let (mx, my, mw, _) = desk.window(MONITOR_ID + FRAME).unwrap();
            assert_eq!(b.screen[(my as usize + 2) * 800 + (mx + mw as i32 - 12) as usize], window_frame::title_colour(false));
            // Both fit, at 640x480 too.
            let mut b = bufs();
            let mut desk = open!(640, 480, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for id in [STATUS_ID, TERMINAL_ID, TERMINAL_ID + FRAME, MONITOR_ID + FRAME] {
                let (x, y, w, h) = desk.window(id).unwrap();
                assert!(x >= 0 && y >= 0 && x as u32 + w <= 640 && y as u32 + h <= 480, "{id}");
            }
        }

        #[test]
        fn a_modifier_let_go_elsewhere_is_held_nowhere() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            // Alt+Shift+Tab away, both let go there, and back.
            for (usage, down) in [(LEFT_ALT, true), (LEFT_SHIFT, true), (TAB, true), (TAB, false), (LEFT_SHIFT, false), (LEFT_ALT, false)] {
                desk.key(usage, down, facts, &mut b.screen).unwrap();
            }
            assert_ne!(desk.focused(), Some(TERMINAL_ID));
            desk.focus_app(TERMINAL_ID).unwrap();
            say(&mut desk, b"ab", &mut b.screen);
            // Another window is chosen with the mouse while Ctrl is down.
            desk.open_app(App::Settings).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            desk.key(LEFT_CTRL, true, facts, &mut b.screen).unwrap();
            desk.focus_app(SETTINGS_ID).unwrap();
            desk.key(LEFT_CTRL, false, facts, &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            say(&mut desk, b"c", &mut b.screen);
            let (row, _) = desk.term.terminal().cursor();
            let line = latin5(&desk.term.terminal().row_text(row));
            assert!(line.ends_with("$ abc"), "{line}");
        }

        #[test]
        fn letters_of_the_terminal_are_copied_with_the_mouse() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            type_line(&mut desk, b"x bar baz\r", &mut b.screen);
            let rows = desk.term.grid().1;
            let (row, col) = (0..rows).find_map(|row| latin5(&desk.terminal().row_text(row)).find("bar baz").map(|col| (row as i32, col as i32))).unwrap();
            let ((x, y, _, _), (w, h)) = (desk.window(TERMINAL_ID).unwrap(), desk.term.cell());
            let at = |line: i32, n: i32| {
                let n = if line == row { col + n } else { n };
                (x + n * w as i32 + 1, y + line * h as i32 + 1)
            };
            let drag = |desk: &mut Desk<'_>, from: (i32, i32), to_: (i32, i32), screen: &mut Vec<u32>| {
                let mut held = 0;
                to(desk, from.0, from.1, &mut held, screen);
                desk.pointer(0, 0, 1, &mut held, screen).unwrap();
                to(desk, to_.0, to_.1, &mut held, screen);
                desk.pointer(0, 0, 0, &mut held, screen).unwrap();
            };
            to(&mut desk, at(row, 5).0, at(row, 5).1, &mut 0, &mut b.screen);
            let before = b.screen.clone();
            drag(&mut desk, at(row, 0), at(row, 5), &mut b.screen);
            assert!(b.screen != before, "it is seen");
            // The key is for what is chosen, and the line stays.
            for &b_ in b"ls" {
                press(&mut desk, usage(b_), &mut b.screen);
            }
            assert!(!desk.terminal().has_chosen(), "typing lets go of it");
            drag(&mut desk, at(row, 0), at(row, 5), &mut b.screen);
            chord(&mut desk, &[0xe0], usage(b'c'), &mut b.screen);
            assert_eq!(desk.editor.clipboard(), b"bar ba");
            assert!(!desk.terminal().has_chosen());
            let cursor = desk.terminal().cursor();
            chord(&mut desk, &[0xe0], usage(b'v'), &mut b.screen);
            assert_eq!(desk.terminal().cursor(), (cursor.0, cursor.1 + 6), "pasted behind ls");
            // Twice for a word, which Escape lets go of without the line.
            click(&mut desk, at(row, 5).0, at(row, 5).1, &mut b.screen);
            click(&mut desk, at(row, 5).0, at(row, 5).1, &mut b.screen);
            assert!(desk.terminal().has_chosen());
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_eq!((desk.terminal().has_chosen(), desk.terminal().cursor().1), (false, cursor.1 + 6));
            // Pulled over the window's top it goes on in the older lines.
            for _ in 0..4 {
                chord(&mut desk, &[0xe0], usage(b'c'), &mut b.screen);
                type_line(&mut desk, b"help\r", &mut b.screen);
            }
            drag(&mut desk, at(1, 0), at(-1, 3), &mut b.screen);
            assert_eq!(desk.terminal().back().0, 1);
            chord(&mut desk, &[0xe0], usage(b'c'), &mut b.screen);
            assert_eq!(desk.editor.clipboard().iter().filter(|&&b| b == b'\n').count(), 2);
        }

        #[test]
        fn a_word_is_looked_for_in_the_terminals_lines() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for line in [&b"echo wolf one\r"[..], b"help\r", b"help\r", b"echo two\r"] {
                type_line(&mut desk, line, &mut b.screen);
            }
            type_line(&mut desk, b"ec", &mut b.screen);
            let before = b.screen.clone();
            let shown = |desk: &Desk<'_>| {
                let (row, rows) = (desk.terminal().size().1, desk.term.grid().1);
                (0..row.min(rows)).filter(|&row| (0..80).any(|col| desk.terminal().is_chosen(row, col))).map(|row| latin5(&desk.terminal().row_text(row))).collect::<String>()
            };
            // Its letters do not come to the shell's line.
            chord(&mut desk, &[LEFT_CTRL, LEFT_SHIFT], usage(b'f'), &mut b.screen);
            assert!(b.screen != before && desk.finding.is_some());
            type_line(&mut desk, b"wolf ox", &mut b.screen);
            assert_eq!(desk.finding.as_ref().unwrap().of, (0, 0));
            press(&mut desk, BACKSPACE, &mut b.screen);
            // What it said, and before that what was typed.
            assert_eq!((desk.finding.as_ref().unwrap().of, shown(&desk).trim_end()), ((1, 2), "wolf one"));
            assert_ne!(desk.terminal().back().0, 0);
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!(desk.finding.as_ref().unwrap().of, (2, 2));
            assert!(shown(&desk).contains("echo wolf one"));
            // What is looked for is in the bar: black on grey.
            let bar = |desk: &Desk<'_>, screen: &[u32]| {
                let ((x, y, w, h), line) = (desk.window(TERMINAL_ID).unwrap(), desk.term.cell().1);
                let rows = desk.term.grid().1 as u32;
                assert!(h >= rows * line);
                let colours = super::super::terminal_render::palette(desk.theme());
                let row = |y: i32| &screen[y as usize * 1024 + x as usize..][..w as usize];
                let place = y + ((rows - 1) * line) as i32;
                [colours[0], colours[7]].map(|colour| (place..place + line as i32).map(|y| row(y).iter().filter(|&&p| p == colour).count()).sum::<usize>())
            };
            let [ink, ground] = bar(&desk, &b.screen);
            assert!((60..600).contains(&ink) && ground > 4 * ink, "{ink} {ground}");
            let second = b.screen.clone();
            chord(&mut desk, &[LEFT_SHIFT], ENTER, &mut b.screen);
            assert_eq!(desk.finding.as_ref().unwrap().of, (1, 2));
            press(&mut desk, UP, &mut b.screen);
            assert!(b.screen == second);
            // Escape leaves it chosen, to be copied; the shell's line is as it was.
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.finding.is_none() && desk.terminal().has_chosen());
            chord(&mut desk, &[LEFT_CTRL], usage(b'c'), &mut b.screen);
            assert_eq!(desk.editor.clipboard(), b"wolf o");
            type_line(&mut desk, b"h", &mut b.screen);
            let line = latin5(&desk.terminal().row_text(desk.terminal().cursor().0));
            assert_eq!((desk.terminal().back().0, line.trim_end()), (0, "wolf:~$ ech"));
        }

        #[test]
        fn older_lines_of_the_terminal_are_a_key_or_the_wheel_away() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for _ in 0..4 {
                type_line(&mut desk, b"help\r", &mut b.screen);
            }
            let first = |desk: &Desk<'_>| latin5(&desk.terminal().row_text(0));
            let (newest, rows) = (first(&desk), desk.term.grid().1);
            let before = b.screen.clone();
            let shifted = |desk: &mut Desk<'_>, usage, screen: &mut Vec<u32>| {
                desk.key(LEFT_SHIFT, true, facts, screen).unwrap();
                press(desk, usage, screen);
                desk.key(LEFT_SHIFT, false, facts, screen).unwrap();
            };
            shifted(&mut desk, PAGE_UP, &mut b.screen);
            assert_eq!(desk.terminal().back().0, rows - 1);
            assert!(b.screen != before);
            shifted(&mut desk, HOME, &mut b.screen);
            assert_eq!(desk.terminal().back().0, desk.terminal().back().1);
            assert!(first(&desk) != newest);
            shifted(&mut desk, END, &mut b.screen);
            assert!(first(&desk) == newest && b.screen == before, "as if nothing had been");
            // The wheel, then a letter, which is seen.
            let ((x, y, w, h), (px, py)) = (desk.window(TERMINAL_ID).unwrap(), desk.pointer_at());
            desk.speed = 1;
            desk.pointer(x + w as i32 / 2 - px, y + h as i32 / 2 - py, 0, &mut 0, &mut b.screen).unwrap();
            desk.wheel(-2).unwrap();
            assert_eq!(desk.terminal().back().0, 6);
            desk.wheel(1).unwrap();
            assert_eq!(desk.terminal().back().0, 3);
            press(&mut desk, usage(b'a'), &mut b.screen);
            assert_eq!((desk.terminal().back().0, first(&desk)), (0, newest));
            // The mark at the edge is there with larger letters too.
            let theme = super::super::terminal_render::palette(desk.theme());
            desk.change_setup(Setup { letters: 200, ..desk.setup }).unwrap();
            shifted(&mut desk, PAGE_UP, &mut b.screen);
            let (x, y, w, h) = desk.window(TERMINAL_ID).unwrap();
            let edge = |x: i32| (y..y + h as i32).filter(|&y| b.screen[y as usize * 1024 + x as usize] == theme[15]).count();
            assert!(edge(x + w as i32 - 1) >= PLACE_LEAST as usize && edge(x + w as i32 - 8) < edge(x + w as i32 - 1), "{} {}", edge(x + w as i32 - 1), desk.term.zoom);
            // Whoever signs in next has none of them.
            desk.sign_out();
            drop(desk);
            let desk = open!(1024, 768, b).unwrap();
            assert_eq!(desk.terminal().back(), (0, 0));
        }

        #[test]
        fn the_wheel_moves_what_is_under_the_pointer_and_not_the_focus() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for app in [App::Settings, App::Files, App::Editor] {
                desk.open_app(app).unwrap();
            }
            for _ in 0..9 {
                let _ = desk.editor.input(b"\r");
            }
            let mut held = 0;
            for app in [SETTINGS_ID, FILES_ID, EDITOR_ID] {
                desk.focus_app(app).unwrap();
                // The keyboard is with another window, which may cover a part.
                desk.focus_app(MONITOR_ID).unwrap();
                let (x, y, w, h) = desk.window(app).unwrap();
                let (px, py) = desk.pointer_at();
                let mut seen = (0..w as i32 * h as i32).map(|n| (x + n % w as i32, y + n / w as i32));
                let at = seen.find(|&(x, y)| desk.desktop.hit(x, y) == Some(app)).unwrap();
                let to = (at.0 - px, at.1 - py);
                desk.speed = 1;
                desk.pointer(to.0, to.1, 0, &mut held, &mut b.screen).unwrap();
                let text = |desk: &Desk<'_>| -> Vec<String> {
                    let (settings, files, editor) = (desk.settings_window.terminal(), desk.files_window.terminal(), desk.editor_window.terminal());
                    match app {
                        SETTINGS_ID => (0..settings.size().1).map(|row| latin5(&settings.row_text(row))).collect(),
                        FILES_ID => (0..files.size().1).map(|row| latin5(&files.row_text(row))).collect(),
                        _ => (0..editor.size().1).map(|row| latin5(&editor.row_text(row))).collect(),
                    }
                };
                let before = text(&desk);
                desk.wheel(-1).unwrap();
                desk.wheel(1).unwrap();
                desk.wheel(1).unwrap();
                assert_eq!(desk.focused(), Some(MONITOR_ID));
                if app != EDITOR_ID {
                    assert_ne!(text(&desk), before, "{app}");
                }
                desk.wheel(0).unwrap();
            }
            // Three lines up from the last of ten.
            desk.wheel(-1).unwrap();
            let _ = desk.editor.input(b"x");
            assert_eq!(desk.editor.text(), b"\n\n\n\n\n\nx\n\n\n");
        }

        #[test]
        fn wolfmonitor_shows_the_machine_and_counts_commands() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2");
            assert_eq!(mon_row(&desk, 1), " Memory free   507 of 512 MiB");
            assert_eq!(mon_row(&desk, 2), " PCI devices   6");
            assert_eq!(mon_row(&desk, 5), " Screen        1024x768");
            assert_eq!(mon_row(&desk, 6), " Commands run  0");
            assert_eq!(mon_row(&desk, 7), " Power         ACPI S5");
            type_line(&mut desk, b"mem\r", &mut b.screen);
            type_line(&mut desk, b"\r", &mut b.screen);
            assert_eq!(mon_row(&desk, 6), " Commands run  2");
        }

        /// The pointer goes up from the taskbar, off its buttons.
        fn aside(desk: &mut Desk<'_>, screen: &mut dyn Output) {
            desk.pointer(0, -15, 0, &mut 0, screen).unwrap();
            assert_eq!(desk.helper.lit, (0, 0));
        }

        #[test]
        fn the_button_under_the_pointer_lights_up_and_goes_out() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let (x, y, w, _) = desk.window(TERMINAL_ID + FRAME).unwrap();
            let (cx, cy) = (x + w as i32 - 14, y + 12);
            let mut held = 0;
            let mut to = |desk: &mut Desk<'_>, x: i32, y: i32, screen: &mut Vec<u32>| {
                let (px, py) = desk.pointer_at();
                let speed = i32::from(desk.speed);
                desk.pointer((x - px) / speed, (y - py) / speed, 0, &mut held, screen).unwrap();
                desk.helper.lit
            };
            let close = ((y + 6) * 800 + x + w as i32 - 14) as usize;
            let clear = b.screen[close];
            assert_eq!(to(&mut desk, cx, cy, &mut b.screen), (TERMINAL_ID + FRAME, 2));
            assert_ne!(b.screen[close], clear);
            assert_eq!(to(&mut desk, x + 60, cy, &mut b.screen), (0, 0));
            assert_eq!(b.screen[close], clear);
            // On the taskbar, the Wolf button after the last.
            let (_, by, bw, _) = desk.window(TASKBAR_ID).unwrap();
            assert_eq!(to(&mut desk, 20, by + 10, &mut b.screen), (TASKBAR_ID, 0));
            let count = desk.bar_apps().1;
            assert_eq!(to(&mut desk, taskbar::start_x(bw) as i32 + 10, by + 10, &mut b.screen), (TASKBAR_ID, count));
        }

        #[test]
        fn alt_tab_moves_the_focus_and_raises_without_leaving_alt_held() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            let order: Vec<u32> = desk.order().collect();
            assert_eq!(&order[order.len() - 3..], [MONITOR_ID + FRAME, MONITOR_ID, TASKBAR_ID]);
            assert_eq!(title_pixel(&desk, MONITOR_ID, &b.screen), window_frame::title_colour(true));
            // Keys typed now don't reach the shell.
            let out = desk.key(usage(b'x'), true, facts, &mut b.screen).unwrap();
            assert_eq!(out.ran, None);
            assert_eq!(row(&desk, 1), "wolf:~$");
            // Back again; the terminal didn't keep Alt held, so 'x' is 'x'.
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            assert_eq!(title_pixel(&desk, TERMINAL_ID, &b.screen), window_frame::title_colour(true));
            desk.key(usage(b'x'), true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ x");
            desk.key(usage(b'x'), false, facts, &mut b.screen).unwrap();
            // The other way, and Shift doesn't stay held either.
            for (usage, down) in
                [(LEFT_ALT, true), (LEFT_SHIFT, true), (TAB, true), (TAB, false), (LEFT_SHIFT, false), (LEFT_ALT, false)]
            {
                desk.key(usage, down, facts, &mut b.screen).unwrap();
            }
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            alt_tab(&mut desk, &mut b.screen);
            desk.key(usage(b'y'), true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ xy");
            // Tab without Alt is the terminal's.
            desk.key(TAB, true, facts, &mut b.screen).unwrap();
            desk.key(TAB, false, facts, &mut b.screen).unwrap();
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
        }

        #[test]
        fn a_title_bar_drag_moves_the_window_with_its_frame() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let (fx, fy, _, _) = desk.window(MONITOR_ID + FRAME).unwrap();
            let (cx, cy, _, _) = desk.window(MONITOR_ID).unwrap();
            let mut held = 0;
            // The part of the monitor's title bar right of the terminal.
            to(&mut desk, 720, fy + 5, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            desk.pointer(-300, 200, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.window(MONITOR_ID + FRAME).unwrap().0, fx - 300);
            assert_eq!(desk.window(MONITOR_ID + FRAME).unwrap().1, fy + 200);
            assert_eq!(desk.window(MONITOR_ID).unwrap().0, cx - 300);
            assert_eq!(desk.window(MONITOR_ID).unwrap().1, cy + 200);
            // On top, frame right below.
            let order: Vec<u32> = desk.order().collect();
            assert_eq!(&order[order.len() - 3..], [MONITOR_ID + FRAME, MONITOR_ID, TASKBAR_ID]);
            // A later move without a button moves nothing.
            desk.pointer(10, 10, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.window(MONITOR_ID).unwrap().0, cx - 300);
            // A press on the border, below the title, focuses but doesn't move.
            let (fx, fy, fw, fh) = desk.window(MONITOR_ID + FRAME).unwrap();
            // Focus the status bar first, so the press has a focus to move.
            click(&mut desk, 400, 10, &mut b.screen);
            assert_eq!(desk.focused(), Some(STATUS_ID));
            assert_eq!(title_pixel(&desk, MONITOR_ID, &b.screen), window_frame::title_colour(false));
            let mut held = 0;
            to(&mut desk, fx + fw as i32 - 1, fy + fh as i32 - 1, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(-50, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            assert_eq!(desk.window(MONITOR_ID + FRAME).unwrap(), (fx, fy, fw, fh));
        }

        #[test]
        fn a_click_on_a_window_brings_its_frame_up_with_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let (mx, my, mw, _) = desk.window(MONITOR_ID).unwrap();
            // The monitor's content right of the terminal.
            click(&mut desk, mx + mw as i32 - 4, my + 10, &mut b.screen);
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            let order: Vec<u32> = desk.order().collect();
            assert_eq!(
                order,
                [
                    STATUS_ID,
                    // Hidden until an input method has something to show.
                    INPUT_ID,
                    // And until the screen reader is on.
                    CAPTION_ID,
                    // And until it is wanted.
                    BOARD_ID,
                    // And while no window is carried to an edge.
                    SNAP_IDS[0],
                    SNAP_IDS[1],
                    SNAP_IDS[2],
                    SNAP_IDS[3],
                    // And until the task view is opened.
                    PANEL_ID,
                    // And while no program asks anything.
                    QUESTION_ID,
                    VIEW_ID,
                    PREVIEW_ID,
                    // The program windows, hidden until a program opens one.
                    PROGRAM_IDS[0] + FRAME,
                    PROGRAM_IDS[0],
                    PROGRAM_IDS[1] + FRAME,
                    PROGRAM_IDS[1],
                    PROGRAM_IDS[2] + FRAME,
                    PROGRAM_IDS[2],
                    PROGRAM_IDS[3] + FRAME,
                    PROGRAM_IDS[3],
                    SETTINGS_ID + FRAME,
                    SETTINGS_ID,
                    FILES_ID + FRAME,
                    FILES_ID,
                    EDITOR_ID + FRAME,
                    EDITOR_ID,
                    LAUNCHER_ID,
                    TERMINAL_ID + FRAME,
                    TERMINAL_ID,
                    MONITOR_ID + FRAME,
                    MONITOR_ID,
                    TASKBAR_ID
                ]
            );
            assert_eq!(title_pixel(&desk, MONITOR_ID, &b.screen), window_frame::title_colour(true));
            assert_eq!(title_pixel(&desk, TERMINAL_ID, &b.screen), window_frame::title_colour(false));
        }

        /// The events waiting for a program window, oldest first, with
        /// the counts in their last two bytes taken off.
        fn events(desk: &mut Desk<'_>, pid: u64, handle: u64) -> Vec<app_windows::Event> {
            core::iter::from_fn(|| desk.program_event(pid, handle).unwrap())
                .map(|mut event| {
                    event.bytes[app_windows::DROPPED] = 0;
                    event.bytes[app_windows::WAITING] = 0;
                    event
                })
                .collect()
        }

        #[test]
        fn an_event_says_how_many_wait_behind_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let handle = desk.program_create(6, 100, 80, b"Counts").unwrap();
            // Focus, then a key down and up.
            desk.key(usage(b'z'), true, facts, &mut b.screen).unwrap();
            desk.key(usage(b'z'), false, facts, &mut b.screen).unwrap();
            let waiting: Vec<u8> = core::iter::from_fn(|| desk.program_event(6, handle).unwrap())
                .map(|event| event.bytes[app_windows::WAITING])
                .collect();
            assert_eq!(waiting, [2, 1, 0]);
        }

        #[test]
        fn a_new_program_window_takes_the_keyboard_from_the_last_one() {
            use app_windows::Event;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let mut handles = [0; 2];
            for (n, (pid, name)) in [(6, &b"One"[..]), (7, b"Two")].into_iter().enumerate() {
                handles[n] = desk.program_create(pid, 200, 120, name).unwrap();
                desk.compose(&mut b.screen).unwrap();
                let seen = b.screen.to_vec();
                desk.desktop.damage_all();
                desk.compose(&mut b.screen).unwrap();
                assert!(seen == b.screen[..], "a frame stood as it was");
            }
            assert_eq!(events(&mut desk, 6, handles[0]), [Event::focus(true, 0), Event::focus(false, 0)]);
        }

        #[test]
        fn a_program_hears_how_the_desktop_looks_and_can_tell_the_person_something() {
            use app_windows::Event;
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let look = |desk: &mut Desk<'_>, ease: Ease, letters: u16| {
                desk.change_setup(Setup { ease, letters, ..desk.setup }).unwrap();
                desk.after().unwrap();
            };
            let first = desk.program_create(6, 200, 120, b"One").unwrap();
            assert_eq!(events(&mut desk, 6, first), [Event::focus(true, 0)], "dark is how it starts");
            look(&mut desk, Ease { light: true, ..Ease::PLAIN }, 150);
            assert_eq!(events(&mut desk, 6, first), [Event::look(1, 150)]);
            desk.after().unwrap();
            assert_eq!(events(&mut desk, 6, first), [], "told once");
            // A new window hears of it first thing.
            let second = desk.program_create(7, 200, 120, b"Two").unwrap();
            assert!(events(&mut desk, 7, second).contains(&Event::look(1, 150)));
            look(&mut desk, Ease { contrast: true, calm: true, ..Ease::PLAIN }, 100);
            assert!(events(&mut desk, 6, first).contains(&Event::look(2 | 4, 100)));
            look(&mut desk, Ease::PLAIN, 100);
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(0, 100)]));
            // Of the accent, and whether programs of other systems keep their colours.
            look(&mut desk, Ease { accent: wolfos_model::theme::Accent::Pine, ..Ease::PLAIN }, 100);
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(2 << 7, 100)]));
            desk.change_setup(Setup { habits: Habits { apart: true, ..desk.setup.habits }, ..desk.setup }).unwrap();
            desk.after().unwrap();
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(2 << 7 | 1 << 10, 100)]));
            desk.change_setup(Setup { ease: Ease::PLAIN, habits: Habits { apart: false, ..desk.setup.habits }, ..desk.setup }).unwrap();
            desk.after().unwrap();
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(0, 100)]));
            // And of the language it is to write.
            desk.change_setup(Setup { words: Language::Turkish, ..desk.setup }).unwrap();
            desk.after().unwrap();
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(8, 100)]));
            desk.change_setup(Setup { words: Language::English, ..desk.setup }).unwrap();
            desk.after().unwrap();
            assert!(events(&mut desk, 7, second).ends_with(&[Event::look(0, 100)]));
            // One notice at a time, under the window's title.
            desk.tell_ticks(2000);
            assert_eq!(desk.program_notice(7, first, "x"), Err(ProgramError::Window(app_windows::Fail::Handle)));
            desk.program_notice(6, first, "çay hazır").unwrap();
            assert_eq!(desk.helper.notices.list()[0].text(), "One: çay hazır");
            assert_eq!(desk.program_notice(6, first, "again"), Err(ProgramError::Later));
            desk.program_notice(7, second, "mine").unwrap();
            // Not by closing the window and opening another either.
            desk.program_destroy(6, first).unwrap();
            let again = desk.program_create(6, 200, 120, b"One").unwrap();
            assert_eq!(desk.program_notice(6, again, "again"), Err(ProgramError::Later));
            desk.tell_ticks(2500);
            desk.program_notice(6, again, "again").unwrap();
        }

        #[test]
        fn the_desktop_writes_the_language_chosen_everywhere_at_once() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for id in [MONITOR_ID, SETTINGS_ID, FILES_ID, EDITOR_ID] {
                desk.launch(id).unwrap();
            }
            desk.notify(b"The screens stand as before again").unwrap();
            let all = |desk: &mut Desk<'_>| {
                desk.show_launcher().unwrap();
                macro_rules! text { ($($window:tt)+) => { (0..desk.$($window)+.grid().1).map(|n| latin5(&desk.$($window)+.term.row_text(n)) + "\n").collect::<String>() } }
                [text!(status), text!(monitor), text!(settings_window), text!(files_window), text!(editor_window), text!(helper.launcher_window)]
            };
            let english = all(&mut desk);
            desk.change_setup(Setup { words: Language::Turkish, ..desk.setup }).unwrap();
            let turkish = all(&mut desk);
            for (part, (words, english)) in turkish.iter().zip(["klavye", "Boş bellek", "Klavye düzeni", "dosya", "(dosya yok)", "Yeniden başlat"].into_iter().zip(&english)) {
                assert!(part.contains(words) && !english.contains(words), "{words}: {part}");
            }
            assert!(!turkish.concat().contains("ended") && turkish[1].contains("bitti"), "{}", turkish[1]);
            // Kept, and back again the same way.
            desk.change_setup(Setup { words: Language::English, ..desk.setup }).unwrap();
            let again = all(&mut desk);
            assert_eq!((again[2].replace("Saved to", "Kept in"), &again[5]), (english[2].clone(), &english[5]));
            for (part, words) in again.iter().zip(["klavye", "Boş bellek", "Klavye düzeni", "dosya", "(dosya yok)", "Yeniden başlat"]) {
                assert!(!part.contains(words), "{words}: {part}");
            }
        }

        #[test]
        fn a_program_gives_its_window_another_title_and_size() {
            use app_windows::Event;
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let handle = desk.program_create(6, 200, 120, b"One").unwrap();
            let app = PROGRAM_IDS[0];
            desk.compose(&mut b.screen).unwrap();
            events(&mut desk, 6, handle);
            let bar = |screen: &[u32]| screen[800 * (600 - taskbar::HEIGHT as usize)..].to_vec();
            let before = (bar(&b.screen), b.screen.clone());
            desk.program_title(6, handle, "Two şey".as_bytes()).unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert_ne!(bar(&b.screen), before.0, "the taskbar has the new title");
            let (fx, fy, fw, _) = desk.window(app + FRAME).unwrap();
            let title = |screen: &[u32]| {
                (fy as usize..fy as usize + 14).flat_map(|y| screen[800 * y + fx as usize..][..fw as usize].to_vec()).collect::<Vec<u32>>()
            };
            assert_ne!(title(&b.screen), title(&before.1));
            assert_eq!(events(&mut desk, 6, handle), [], "no event comes of it");
            assert_eq!(desk.program_title(6, handle, b""), Err(ProgramError::Window(app_windows::Fail::Title)));
            assert_eq!(desk.program_title(6, handle, &[0xff]), Err(ProgramError::Window(app_windows::Fail::Title)));
            assert_eq!(desk.program_title(7, handle, b"x"), Err(ProgramError::Window(app_windows::Fail::Handle)));

            desk.program_size(6, handle, 300, 200).unwrap();
            assert_eq!(events(&mut desk, 6, handle), [Event::resize(300, 200)]);
            // As large as the work area at most, and whole on the screen.
            desk.program_size(6, handle, 1024, 768).unwrap();
            let (_, _, work_w, work_h) = desk.work(0);
            let room = window_frame::inner_resizable(work_w, work_h);
            assert_eq!(events(&mut desk, 6, handle), [Event::resize(room.0, room.1)]);
            let (x, y, w, h) = desk.window(app + FRAME).unwrap();
            assert!(x >= 0 && y >= 0 && x + w as i32 <= 800 && y + h as i32 <= 600);
            assert_eq!(desk.program_size(6, handle, 10, 200), Err(ProgramError::Window(app_windows::Fail::Size)));
            assert_eq!(desk.program_size(7, handle, 100, 200), Err(ProgramError::Window(app_windows::Fail::Handle)));
            // One that filled the screen does not any more.
            desk.program_size(6, handle, 200, 120).unwrap();
            frame_button(&mut desk, app, MAXIMIZE, &mut b.screen);
            assert!(desk.program_restore[0].is_some());
            desk.program_size(6, handle, 200, 120).unwrap();
            assert!(desk.program_restore[0].is_none());
        }

        #[test]
        fn programs_share_the_clipboard_as_the_person_copies_and_pastes() {
            use wolfos_model::clipboard::No;
            const CTRL: u16 = 0xe0;
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let first = desk.program_create(6, 200, 120, b"First").unwrap();
            let other = desk.program_create(7, 200, 120, b"Other").unwrap();
            assert!(matches!(desk.program_clip(6, other), Err(ProgramError::Window(app_windows::Fail::Handle))));
            let take = |desk: &mut Desk<'_>, pid, handle| {
                let (clip, window) = desk.program_clip(pid, handle).unwrap();
                clip.take(window, 0).map(|text| String::from_utf8(text.to_vec()).unwrap())
            };
            let give = |desk: &mut Desk<'_>, pid, handle, text: &str| {
                let (clip, window) = desk.program_clip(pid, handle).unwrap();
                clip.give(window, 0, text.as_bytes())
            };
            // Copied in WolfEditor: neither has it before it is pasted there.
            desk.editor.set_clipboard("gizli\nsöz");
            assert_eq!((take(&mut desk, 6, first), take(&mut desk, 7, other)), (Err(No::Denied), Err(No::Denied)));
            press(&mut desk, usage(b'v'), &mut b.screen);
            assert_eq!(take(&mut desk, 7, other), Err(No::Denied));
            chord(&mut desk, &[CTRL], usage(b'v'), &mut b.screen);
            assert_eq!((take(&mut desk, 6, first), take(&mut desk, 7, other)), (Err(No::Denied), Ok("gizli\nsöz".into())));
            // The one the person types in may put a text there, once.
            assert_eq!(give(&mut desk, 6, first, "mine"), Err(No::Denied));
            chord(&mut desk, &[CTRL], usage(b'c'), &mut b.screen);
            assert_eq!((give(&mut desk, 7, other, "yeni\r\nmetin"), give(&mut desk, 7, other, "again")), (Ok(11), Err(No::Denied)));
            assert_eq!(desk.editor.clipboard(), "yeni\nmetin".as_bytes());
            assert_eq!(take(&mut desk, 7, other), Err(No::Denied));
            // Shift+Insert asks for it, too; a click lets it copy, no more.
            chord(&mut desk, &[SHIFT], INSERT, &mut b.screen);
            assert_eq!(take(&mut desk, 7, other), Ok("yeni\nmetin".into()));
            desk.show(PROGRAM_IDS[0]).unwrap();
            let (x, y, _, _) = desk.window(PROGRAM_IDS[0]).unwrap();
            click(&mut desk, x + 5, y + 7, &mut b.screen);
            assert_eq!((take(&mut desk, 6, first), give(&mut desk, 6, first, "clicked")), (Err(No::Denied), Ok(7)));
            // Whoever comes to the place of a window that is gone starts anew.
            desk.show(PROGRAM_IDS[1]).unwrap();
            chord(&mut desk, &[CTRL], usage(b'v'), &mut b.screen);
            desk.program_destroy(7, other).unwrap();
            let next = desk.program_create(8, 200, 120, b"Next").unwrap();
            assert_eq!((take(&mut desk, 8, next), give(&mut desk, 8, next, "x")), (Err(No::Denied), Err(No::Denied)));
        }

        #[test]
        fn a_program_window_draws_its_list_and_hears_its_input() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let pid = 6;
            let handle = desk.program_create(pid, 200, 120, b"Demo").unwrap();
            let app = PROGRAM_IDS[0];
            assert_eq!(desk.focused(), Some(app));
            assert_eq!(desk.window(app).unwrap().2, 200);
            assert_eq!(desk.window(app).unwrap().3, 120);
            // Its taskbar button follows the desktop's five.
            assert_eq!(desk.bar_apps().1, 6);
            assert_eq!(desk.state(app), State::Focused);
            // Another process can't reach it.
            assert_eq!(desk.program_draw(7, handle, &[]), Err(ProgramError::Window(app_windows::Fail::Handle)));
            let mut list = wolfgfx::List::<256>::new();
            list.clear(0xff00_0080).rect(10, 10, 20, 10, 0xffff_ff00);
            let drawn = desk.program_draw(pid, handle, list.as_bytes()).unwrap();
            assert_eq!(drawn.commands, 2);
            desk.compose(&mut b.screen).unwrap();
            let (x, y, _, _) = desk.window(app).unwrap();
            let at = |px: i32, py: i32| b.screen[(py as usize) * 800 + px as usize];
            assert_eq!(at(x + 15, y + 12), 0xffff_ff00);
            assert_eq!(at(x + 2, y + 2), 0xff00_0080);
            // A list that doesn't check draws nothing.
            assert!(matches!(desk.program_draw(pid, handle, &[0xee]), Err(ProgramError::List(_))));
            // The first event says it has the keyboard; a key types text.
            assert_eq!(events(&mut desk, pid, handle), [app_windows::Event::focus(true, 0)]);
            desk.key(usage(b'a'), true, facts, &mut b.screen).unwrap();
            desk.key(usage(b'a'), false, facts, &mut b.screen).unwrap();
            assert_eq!(
                events(&mut desk, pid, handle),
                [app_windows::Event::key(usage(b'a'), true, 0, b"a"), app_windows::Event::key(usage(b'a'), false, 0, b"")]
            );
            // With each key it hears which modifiers are held.
            for (key, down) in [(LEFT_CTRL, true), (usage(b'g'), true), (usage(b'g'), false), (LEFT_CTRL, false)] {
                desk.key(key, down, facts, &mut b.screen).unwrap();
            }
            assert_eq!(events(&mut desk, pid, handle).iter().map(|e| e.bytes[8]).collect::<Vec<_>>(), [1, 1, 1, 0]);
            // A click lands at window coordinates.
            click(&mut desk, x + 5, y + 7, &mut b.screen);
            let got = events(&mut desk, pid, handle);
            assert!(got.contains(&app_windows::Event::button(5, 7, 0, true, 1)), "{got:?}");
            assert!(got.contains(&app_windows::Event::button(5, 7, 0, false, 0)), "{got:?}");
            // The wheel is heard by the window under the pointer.
            for steps in [1, 1, -3] {
                desk.wheel(steps).unwrap();
            }
            assert_eq!(events(&mut desk, pid, handle), [app_windows::Event::wheel(5, 7, -1, 0)]);
            desk.show(SETTINGS_ID).unwrap();
            let (mx, my, _, _) = desk.window(SETTINGS_ID).unwrap();
            let row = desk.settings.selected();
            to(&mut desk, mx + 4, my + 4, &mut 0, &mut b.screen);
            desk.wheel(1).unwrap();
            assert_ne!(desk.settings.selected(), row);
            assert!(events(&mut desk, pid, handle).iter().all(|event| event.bytes[0] != app_windows::WHEEL));
            desk.show(TERMINAL_ID).unwrap();
            desk.show(app).unwrap();
            // The close button asks the program; the window stays.
            frame_button(&mut desk, app, CLOSE, &mut b.screen);
            assert_eq!(events(&mut desk, pid, handle).last(), Some(&app_windows::Event::close()));
            assert_eq!(desk.state(app), State::Focused);
            // Maximise gives it the work area, as large as it may be.
            frame_button(&mut desk, app, MAXIMIZE, &mut b.screen);
            let (_, _, w, h) = desk.window(app).unwrap();
            let (_, _, work_w, work_h) = desk.work(0);
            assert_eq!((w, h), window_frame::inner_resizable(work_w, work_h));
            assert!(events(&mut desk, pid, handle).contains(&app_windows::Event::resize(w, h)));
            frame_button(&mut desk, app, MAXIMIZE, &mut b.screen);
            assert_eq!(desk.window(app).unwrap().2, 200);
            desk.program_destroy(pid, handle).unwrap();
            assert_eq!(desk.state(app), State::Closed);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            assert_eq!(desk.program_event(pid, handle), Err(ProgramError::Window(app_windows::Fail::Handle)));
        }

        #[test]
        fn a_program_window_has_the_pixels_of_the_finest_screen() {
            use app_windows::Event as E;
            let mut b = bufs();
            // Room for the largest window at 200 percent.
            for pixels in &mut b.programs {
                pixels.resize(4 * PROGRAM_PIXELS, 0);
            }
            b.program_depth.resize(4 * PROGRAM_PIXELS, 0);
            let mut screens = two((1920, 1080), None, [screen_modes::fitting(64 << 20); 2]);
            let mut desk = open!(1920, 1080, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(desk.set_scale(150).unwrap());
            let (pid, app) = (6, PROGRAM_IDS[0]);
            let handle = desk.program_create(pid, 200, 120, b"Demo").unwrap();
            assert_eq!(events(&mut desk, pid, handle), [E::scale(150), E::focus(true, 0)]);
            assert_eq!((desk.desktop.detail(app), desk.desktop.pixels(app).unwrap().len()), (Ok(150), 4 * PROGRAM_PIXELS));
            // A list in units gives the surface's pixels, and the screen has
            // the same ones.
            let mut list = wolfgfx::List::<64>::new();
            list.clear(0xff00_0080).rect(1, 1, 1, 1, 0xffff_ff00).rect(199, 119, 1, 1, 0xffff_0000);
            desk.program_draw(pid, handle, list.as_bytes()).unwrap();
            let pixels = desk.desktop.pixels(app).unwrap();
            let lit: Vec<usize> = (0..300 * 180).filter(|&at| pixels[at] == 0xffff_ff00).collect();
            assert_eq!(lit, [2 * 300 + 2]);
            assert_eq!(pixels[180 * 300 - 1], 0xffff_0000);
            let view = desk.screen_view(0).unwrap();
            let (x, y, w, h) = desk.window(app).unwrap();
            let map = Map::new(view.view, view.left, view.top);
            let area = map.area(x, y, w, h).unwrap();
            let mut shown = vec![0; (area.width * area.height) as usize];
            let mut none = Glyphs::new(&mut [], &mut [], &mut []);
            desk.paint(&mut Painter::new(&mut shown, map, area, &mut none).unwrap());
            assert_eq!(shown[(2 * area.width + 2) as usize], 0xffff_ff00);
            // Another scale is told; what was drawn stays where it was.
            assert!(desk.set_scale(200).unwrap());
            assert_eq!(events(&mut desk, pid, handle), [E::scale(200)]);
            let pixels = desk.desktop.pixels(app).unwrap();
            assert_eq!((pixels[3 * 400 + 3], pixels[240 * 400 - 1]), (0xffff_ff00, 0xffff_0000));
            assert!(desk.set_scale(100).unwrap());
            assert_eq!(events(&mut desk, pid, handle), [E::scale(100)]);
            // A size the buffer has no such detail for gets less.
            assert_eq!([(1024, 768), (512, 384), (100, 80)].map(|(w, h)| desk.detail(w, h)), [100; 3]);
            assert!(desk.set_scale(200).unwrap());
            assert_eq!([(1024, 768), (512, 384)].map(|(w, h)| desk.detail(w, h)), [200; 2]);
            // Its text is set as the desktop's own is, and is as large.
            use wolfos_model::paint;
            let memory = (vec![None; paint::SLOTS].leak(), vec![0; paint::SAMPLES].leak(), vec![0; paint::POOL].leak());
            let glyphs = RefCell::new(Glyphs::new(memory.0, memory.1, memory.2));
            desk.set_glyphs(&glyphs);
            let mut ink = |percent: u16, side: usize| {
                desk.set_scale(percent).unwrap();
                desk.program_draw(pid, handle, wolfgfx::List::<64>::new().clear(0xff00_0000).text(4, 4, 0xffff_ffff, 1, "WolfOS").as_bytes()).unwrap();
                desk.desktop.pixels(app).unwrap()[..side * (side * 120 / 200)].iter().map(|&pixel| f64::from(pixel & 0xff) / 255.0).sum::<f64>()
            };
            let (small, large) = (ink(100, 200), ink(200, 400));
            assert!(small > 50.0 && (3.0..5.0).contains(&(large / small)), "{small} {large}");
            desk.program_destroy(pid, handle).unwrap();
        }

        #[test]
        fn a_window_without_room_for_more_pixels_keeps_whole_units() {
            let mut b = bufs();
            let mut screens = two((3840, 2160), None, [screen_modes::fitting(64 << 20); 2]);
            let mut desk = open!(1920, 1080, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(desk.set_scale(400).unwrap());
            for ((w, h), detail) in [((256, 192), 400), ((300, 200), 300), ((400, 300), 200), ((900, 500), 100)] {
                assert_eq!(desk.detail(w, h), detail);
                let handle = desk.program_create(6, w, h, b"Demo").unwrap();
                assert_eq!(desk.desktop.detail(PROGRAM_IDS[0]), Ok(detail), "{w}x{h}");
                desk.program_destroy(6, handle).unwrap();
            }
        }

        #[test]
        fn a_process_that_ends_takes_its_windows_with_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let one = desk.program_create(6, 100, 80, b"One").unwrap();
            let two = desk.program_create(6, 100, 80, b"Two").unwrap();
            for _ in 2..app_windows::SLOTS {
                desk.program_create(6, 100, 80, b"More").unwrap();
            }
            assert_eq!(desk.program_create(7, 100, 80, b"Three"), Err(ProgramError::Window(app_windows::Fail::Full)));
            assert_eq!(desk.program_create(7, 10, 80, b"Tiny"), Err(ProgramError::Window(app_windows::Fail::Size)));
            assert_eq!(desk.state(PROGRAM_IDS[app_windows::SLOTS - 1]), State::Focused);
            assert_eq!(desk.programs_ended(6).unwrap(), app_windows::SLOTS);
            for app in PROGRAM_IDS {
                assert_eq!(desk.state(app), State::Closed);
            }
            assert_eq!(desk.bar_apps().1, 5);
            // A new window in a freed slot is a new handle.
            let again = desk.program_create(7, 100, 80, b"Again").unwrap();
            assert!(again != one && again != two);
            assert_eq!(desk.program_draw(6, one, &[]), Err(ProgramError::Window(app_windows::Fail::Handle)));
        }

        #[test]
        fn program_windows_are_wolfgpu_surfaces_their_process_owns() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let one = desk.program_create(6, 100, 80, b"One").unwrap();
            let two = desk.program_create(7, 100, 80, b"Two").unwrap();
            assert_eq!(desk.gpu.in_use(), 2);
            assert_eq!(desk.gpu.held(6), surface(PROGRAM_PIXELS).bytes());
            // Each draw is a fenced submission, finished before it returns.
            let mut list = wolfgfx::List::<64>::new();
            list.clear(0xff00_0080);
            desk.program_draw(6, one, list.as_bytes()).unwrap();
            desk.program_draw(7, two, list.as_bytes()).unwrap();
            assert_eq!(desk.gpu.oldest(), None);
            assert!(desk.gpu.signaled(wolfgpu::Fence(2)));
            // A list that fails its check queues nothing.
            assert!(matches!(desk.program_draw(6, one, &[0xee]), Err(ProgramError::List(_))));
            assert!(!desk.gpu.signaled(wolfgpu::Fence(3)));
            // Closing a window and ending a process give the surfaces back.
            desk.program_destroy(6, one).unwrap();
            assert_eq!((desk.gpu.in_use(), desk.gpu.held(6)), (1, 0));
            assert_eq!(desk.programs_ended(7).unwrap(), 1);
            assert_eq!(desk.gpu.in_use(), 0);
            // The freed slots make new surfaces for new windows.
            let again = desk.program_create(6, 100, 80, b"Again").unwrap();
            desk.program_draw(6, again, list.as_bytes()).unwrap();
            assert_eq!(desk.gpu.in_use(), 1);
        }

        #[test]
        fn programs_draw_their_own_images_and_lose_them_when_they_end() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let window = desk.program_create(6, 100, 80, b"Pics").unwrap();
            let image = desk.image_create(6, 2, 2).unwrap();
            desk.image_write(6, image, 0, &[0xff11_1111, 0xff22_2222]).unwrap();
            desk.image_write(6, image, 1, &[0xff33_3333, 0x0000_0000]).unwrap();
            assert_eq!(desk.gpu.held(6), surface(PROGRAM_PIXELS).bytes() + 16);
            let mut list = wolfgfx::List::<64>::new();
            list.clear(0xff00_0080).image(image as u32, (0, 0, 2, 2), (10, 10));
            desk.program_draw(6, window, list.as_bytes()).unwrap();
            let shown = |desk: &mut Desk<'_>, x: u32, y: u32| {
                let mut seen = 0;
                desk.desktop.edit(PROGRAM_IDS[0], |pixels, width| {
                    seen = pixels[(y * width + x) as usize];
                    None
                }).unwrap();
                seen
            };
            assert_eq!([shown(&mut desk, 10, 10), shown(&mut desk, 11, 10), shown(&mut desk, 10, 11)], [0xff11_1111, 0xff22_2222, 0xff33_3333]);
            // The clear pixel lets the window show through.
            assert_eq!(shown(&mut desk, 11, 11), 0xff00_0080);
            // Another process can neither write nor draw this image.
            let other = desk.program_create(7, 100, 80, b"Other").unwrap();
            assert_eq!(desk.image_write(7, image, 0, &[0, 0]), Err(ProgramError::NoImage));
            assert_eq!(desk.program_draw(7, other, list.as_bytes()), Err(ProgramError::List(wolfgfx::Error::Operand { at: 5 })));
            // Rows must be whole and inside the image; sizes are bounded.
            assert_eq!(desk.image_write(6, image, 1, &[0, 0, 0, 0]), Err(ProgramError::ImageSize));
            assert_eq!(desk.image_write(6, image, 0, &[0]), Err(ProgramError::ImageSize));
            assert_eq!(desk.image_create(6, IMAGE_SIDE + 1, 1), Err(ProgramError::ImageSize));
            // Every image slot can be taken, by one process or several.
            let more: Vec<u64> = (1..IMAGES).map(|_| desk.image_create(7, 1, 1).unwrap()).collect();
            assert_eq!(desk.image_create(7, 1, 1), Err(ProgramError::Gpu(wolfgpu::Error::Full)));
            desk.image_destroy(7, more[0]).unwrap();
            assert_eq!(desk.image_destroy(7, more[0]), Err(ProgramError::NoImage));
            // A process that ends gives its images back with its windows.
            assert_eq!(desk.programs_ended(6).unwrap(), 1);
            assert_eq!(desk.gpu.held(6), 0);
            assert_eq!(desk.image_destroy(6, image), Err(ProgramError::NoImage));
            assert_eq!(desk.gpu.in_use(), 1 + (IMAGES - 2));
            assert!(desk.image_create(6, IMAGE_SIDE, IMAGE_SIDE).is_ok());
        }

        #[test]
        fn images_share_one_pool_and_get_its_ranges_back() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let side = IMAGE_SIDE;
            let whole = [0; LARGE_IMAGES].map(|_| desk.image_create(6, side, side).unwrap());
            // The pool holds so many of the largest images and nothing more.
            assert_eq!(desk.image_create(6, 1, 1), Err(ProgramError::Memory(wolfgpu_memory::Error::NoRoom)));
            // A refused image holds nothing in WolfGPU either.
            assert_eq!(desk.gpu.held(6), 4 * LARGE_IMAGES as u64 * u64::from(side * side));
            let pixel = 0xff40_4040;
            desk.image_write(6, whole[2], side - 1, &vec![pixel; side as usize]).unwrap();
            desk.image_destroy(6, whole[1]).unwrap();
            // Two half images fit where one whole one was, cleared, and
            // writing them leaves the neighbours alone.
            let halves = [0; 2].map(|_| desk.image_create(6, side, side / 2).unwrap());
            assert_eq!(desk.image_create(6, 1, 1), Err(ProgramError::Memory(wolfgpu_memory::Error::NoRoom)));
            let range = |desk: &Desk<'_>, handle: u64| desk.image_memory.range(handle as u32).unwrap();
            assert_eq!(range(&desk, halves[0]).offset, range(&desk, whole[0]).end());
            assert_eq!(range(&desk, halves[1]).end(), range(&desk, whole[2]).offset);
            let at = |desk: &Desk<'_>, handle: u64| range(desk, handle).offset as usize;
            assert!(desk.image_pixels[at(&desk, halves[0])..at(&desk, whole[2])].iter().all(|&p| p == 0));
            desk.image_write(6, halves[1], side / 2 - 1, &vec![0xff00_ff00; side as usize]).unwrap();
            let last = at(&desk, whole[2]) + (side * side) as usize;
            assert!(desk.image_pixels[last - side as usize..last].iter().all(|&p| p == pixel));
            // Ending the process returns the whole pool in one piece.
            assert_eq!(desk.programs_ended(6).unwrap(), 0);
            assert_eq!((desk.image_memory.free(), desk.image_memory.largest_free()), (IMAGE_POOL as u32, IMAGE_POOL as u32));
            assert_eq!(desk.gpu.in_use(), 0);
        }

        fn taskbar_button(desk: &mut Desk<'_>, index: i32, screen: &mut dyn Output) {
            let (_, by, _, _) = desk.window(TASKBAR_ID).unwrap();
            click(desk, 4 + index * (taskbar::button_w(desk.canvas().0) as i32 + 4) + 20, by + 10, screen);
        }

        fn frame_button(desk: &mut Desk<'_>, app: u32, from_right: i32, screen: &mut dyn Output) {
            let (fx, fy, fw, _) = desk.window(app + FRAME).unwrap();
            click(desk, fx + fw as i32 - from_right, fy + 12, screen);
        }

        const CLOSE: i32 = 1 + 4 + 9;
        const MINIMIZE: i32 = CLOSE + 22;

        /// WolfTerminal, WolfMonitor and WolfSettings, as the taskbar shows them.
        fn states(desk: &Desk<'_>) -> [State; 3] {
            [TERMINAL_ID, MONITOR_ID, SETTINGS_ID].map(|app| desk.state(app))
        }

        fn set_row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.settings_window.terminal().row_text(row))
        }

        #[test]
        fn the_taskbar_shows_every_application_and_launches_wolfsettings() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(states(&desk), [State::Focused, State::Open, State::Closed]);
            let (bx, by, bw, bh) = desk.window(TASKBAR_ID).unwrap();
            assert_eq!((bx, by, bw, bh), (0, 560, 800, taskbar::HEIGHT));
            // The focused application's button shows it.
            assert_eq!(b.screen[575 * 800 + 4 + 98], taskbar::button_colour(State::Focused));
            assert_eq!(b.screen[575 * 800 + 118 + 98], taskbar::button_colour(State::Open));
            // A press on WolfSettings' button launches it, focused, on top.
            taskbar_button(&mut desk, 2, &mut b.screen);
            assert_eq!(states(&desk), [State::Open, State::Open, State::Focused]);
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            let order: Vec<u32> = desk.order().collect();
            assert_eq!(&order[order.len() - 3..], [SETTINGS_ID + FRAME, SETTINGS_ID, TASKBAR_ID]);
            assert!(set_row(&desk, 0).contains("WolfSettings"));
            assert!(set_row(&desk, 2).contains("Keyboard layout  Turkish Q"));
            assert_eq!(b.screen[575 * 800 + 232 + 98], taskbar::button_colour(State::Focused));
            // Every window fits above the taskbar, at 640x480 too.
            let mut b = bufs();
            let mut desk = open!(640, 480, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for id in [TERMINAL_ID + FRAME, MONITOR_ID + FRAME, SETTINGS_ID + FRAME] {
                let (_, y, _, h) = desk.window(id).unwrap();
                assert!(y as u32 + h <= 480 - taskbar::HEIGHT, "{id}");
            }
        }

        #[test]
        fn minimise_hides_a_window_and_the_taskbar_brings_it_back() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            let (mx, my, mw, _) = desk.window(MONITOR_ID).unwrap();
            frame_button(&mut desk, MONITOR_ID, MINIMIZE, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Minimized, State::Closed]);
            // Where it was shows the background now.
            assert_eq!(b.screen[(my as usize + 10) * 800 + (mx + mw as i32 - 4) as usize], BACKGROUND);
            // Alt-Tab skips it.
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            // Its button brings it back, focused; a second press minimises.
            taskbar_button(&mut desk, 1, &mut b.screen);
            assert_eq!(states(&desk), [State::Open, State::Focused, State::Closed]);
            taskbar_button(&mut desk, 1, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Minimized, State::Closed]);
            // Minimising the focused terminal passes the focus on.
            taskbar_button(&mut desk, 1, &mut b.screen);
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(states(&desk), [State::Minimized, State::Focused, State::Closed]);
        }

        #[test]
        fn close_stops_an_application_and_relaunch_starts_it_afresh() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            type_line(&mut desk, b"mem", &mut b.screen);
            frame_button(&mut desk, TERMINAL_ID, CLOSE, &mut b.screen);
            assert_eq!(states(&desk), [State::Closed, State::Focused, State::Closed]);
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            // Keys go to the monitor, never to the closed shell.
            type_line(&mut desk, b"x\r", &mut b.screen);
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Open, State::Closed]);
            // A fresh session: banner, empty prompt, the old line gone.
            assert!(row(&desk, 0).starts_with("WolfOS desktop terminal."));
            assert_eq!(row(&desk, 1), "wolf:~$");
            let out = type_line(&mut desk, b"mem\r", &mut b.screen);
            assert_eq!(out.ran, None);
            assert!(rows(&desk).iter().any(|r| r.starts_with("memory")));
            // WolfSettings closes too and comes back on its first row.
            taskbar_button(&mut desk, 2, &mut b.screen);
            desk.key(0x51, true, facts, &mut b.screen).unwrap();
            frame_button(&mut desk, SETTINGS_ID, CLOSE, &mut b.screen);
            assert_eq!(desk.state(SETTINGS_ID), State::Closed);
            taskbar_button(&mut desk, 2, &mut b.screen);
            assert!(set_row(&desk, 2).contains("> Keyboard layout"));
        }

        #[test]
        fn wolfsettings_changes_the_layout_and_the_pointer_speed() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 2, &mut b.screen);
            // Right switches the layout everywhere.
            desk.key(0x4f, true, facts, &mut b.screen).unwrap();
            desk.key(0x4f, false, facts, &mut b.screen).unwrap();
            assert_eq!(desk.layout(), KeyLayout::Us);
            assert!(set_row(&desk, 2).contains("Keyboard layout  US"));
            let status = latin5(&desk.status().row_text(0));
            assert!(status.contains("layout us"), "{status}");
            // Down, Right: speed 2; the pointer moves twice as far.
            desk.key(0x51, true, facts, &mut b.screen).unwrap();
            desk.key(0x4f, true, facts, &mut b.screen).unwrap();
            assert_eq!(desk.speed(), 2);
            assert!(set_row(&desk, 3).contains("Pointer speed    2x"));
            let (px, py) = desk.pointer_at();
            let mut held = 0;
            desk.pointer(5, -3, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.pointer_at(), (px + 10, py - 6));
            // The terminal types US now: the key at ';' is ';'.
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            desk.key(0x33, true, facts, &mut b.screen).unwrap();
            assert_eq!(row(&desk, 1), "wolf:~$ ;");
        }

        /// Every shown frame lies in the work area, the bar at the bottom and
        /// the status bar centred, and what was painted piece by piece is
        /// what a repaint in full gives.
        fn laid_out(desk: &mut Desk<'_>, screen: &mut Vec<u32>, width: u32, height: u32) {
            assert_eq!((desk.width, desk.height), (width, height));
            let bar = (height - taskbar::HEIGHT) as i32;
            assert_eq!(desk.window(TASKBAR_ID), Some((0, bar, width, taskbar::HEIGHT)));
            assert_eq!(desk.window(STATUS_ID), Some((0, 0, width, BELOW_STATUS)));
            let (x, y, w, h) = desk.window(LAUNCHER_ID).unwrap();
            assert!(x >= 0 && x as u32 + w <= width && y + h as i32 == bar);
            for app in APPS {
                let (x, y, w, h) = desk.window(app + FRAME).unwrap();
                assert!(x >= 0 && x as u32 + w <= width && y >= BELOW_STATUS as i32 && y + h as i32 <= bar, "{app}: {x},{y} {w}x{h}");
                let (cx, cy, _, _) = desk.window(app).unwrap();
                assert_eq!((cx - x, cy - y), OFFSET, "{app}");
            }
            let (px, py) = desk.pointer_at();
            assert!((0..width as i32).contains(&px) && (0..height as i32).contains(&py));
            let (canvas, height) = desk.canvas();
            let shown = (canvas * height) as usize;
            let before = screen[..shown].to_vec();
            desk.desktop.damage_all();
            desk.compose(screen).unwrap();
            assert!(before == screen[..shown], "stale pixels");
        }

        #[test]
        fn the_status_bar_shows_the_time_here_and_the_zone_is_kept() {
            let mut b = bufs();
            let mut desk = open!(1280, 720, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let bar = |desk: &Desk<'_>| (0..COLS).map(|x| desk.status().cell(0, x).ch()).collect::<String>();
            assert!(!bar(&desk).contains(':'), "no clock, no time");
            desk.tell_time(Some(1_798_398_309)).unwrap();
            assert!(bar(&desk).contains("  19:05 "), "{}", bar(&desk));
            // Nothing is drawn again until the minute is over.
            desk.compose(&mut b.screen).unwrap();
            desk.tell_time(Some(1_798_398_310)).unwrap();
            assert_eq!(desk.compose(&mut b.screen).unwrap(), None);
            desk.tell_time(Some(1_798_398_360)).unwrap();
            assert!(bar(&desk).contains("  19:06"));
            let mut out = None;
            for &c in b"layout us\rdate zone +03:00\r" {
                let (shift, key) = match c {
                    b'+' => (true, 0x2e),
                    b':' => (true, 0x33),
                    c => (false, usage(c)),
                };
                desk.key(SHIFT, shift, facts, &mut b.screen).unwrap();
                out = Some(desk.key(key, true, facts, &mut b.screen).unwrap());
                desk.key(key, false, facts, &mut b.screen).unwrap();
            }
            let out = out.unwrap();
            assert_eq!((out.action, desk.zone()), (Action::Zone(180), 180));
            desk.tell_time(Some(1_798_398_360)).unwrap();
            assert!(bar(&desk).contains("  22:06 "), "{}", bar(&desk));
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=us\nspeed=1\nvolume=100\nmuted=0\nzone=+03:00\nother=tr-q\n");
        }

        #[test]
        fn a_programs_window_fills_the_screen_if_there_is_memory_for_it() {
            let mut b = bufs();
            // Without it, what is always there: more is asked for than fits.
            let mut desk = open!(1920, 1080, b).unwrap();
            assert_eq!(desk.program_most(), (1024, 768));
            let window = desk.program_create(6, 1920, 1080, b"Large").unwrap();
            assert_eq!(desk.windows.size(0), Some((1024, 768)));
            let told: Vec<_> = core::iter::from_fn(|| desk.program_event(6, window).unwrap()).collect();
            assert!(told.iter().any(|event| event.bytes[..8] == app_windows::Event::resize(1024, 768).bytes[..8]), "{told:?}");
            desk.program_size(6, window, 1000, 1080).unwrap();
            assert_eq!(desk.windows.size(0), Some((1000, 768)));
            // Room for all the pixels of one that fills the work area.
            let mut b = bufs();
            for pixels in &mut b.programs {
                pixels.resize(4 * PROGRAM_PIXELS, 0);
            }
            b.program_depth.resize(4 * PROGRAM_PIXELS, 0);
            let mut desk = open!(1920, 1080, b).unwrap();
            let (width, height) = desk.program_most();
            assert!(width > 1900 && width < 1920 && height >= 970 && height < 1080, "{width}x{height}");
            let window = desk.program_create(6, 1920, 1080, b"Large").unwrap();
            assert_eq!(desk.windows.size(0), Some((width, height)));
            desk.program_size(6, window, 1920, 100).unwrap();
            assert_eq!(desk.windows.size(0), Some((width, 100)));
            assert_eq!(desk.program_size(6, window, 1921, 100), Err(ProgramError::Window(app_windows::Fail::Size)));
            desk.compose(&mut b.screen).unwrap();
        }

        #[test]
        fn the_interface_scale_changes_the_canvas_and_keeps_every_window_in_reach() {
            let mut b = bufs();
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_display(1920, 1080);
            desk.start(facts(), &mut b.screen).unwrap();
            let facts = || Facts { width: 1920, height: 1080, ..facts() };
            let run = |desk: &mut Desk<'_>, line: &[u8], screen: &mut dyn Output| {
                let mut out = None;
                for &c in line {
                    out = Some(desk.key(usage(c), true, facts, screen).unwrap());
                    desk.key(usage(c), false, facts, screen).unwrap();
                }
                out.unwrap()
            };
            assert_eq!(desk.view().unwrap().logical_size(), (1280, 720));
            let grid = desk.grid();
            let out = run(&mut desk, b"scale 100\r", &mut b.screen);
            assert_eq!((out.ran, out.action), (Some("scale"), Action::Scale(100)));
            assert_eq!(out.repaint, Some(Rect { x: 0, y: 0, width: 1920, height: 1080 }));
            assert_eq!((desk.view().unwrap().logical_size(), desk.grid()), ((1920, 1080), grid));
            assert_eq!(desk.pointer_at(), (960, 540), "the pointer is still at the centre");
            laid_out(&mut desk, &mut b.screen, 1920, 1080);
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=tr-q\nspeed=1\nvolume=100\nmuted=0\nscale=100\n");
            // Letters grow by themselves on so large a canvas; ask for small.
            assert_eq!(desk.term.cell(), super::super::cell(150));
            run(&mut desk, b"screens text 100\r", &mut b.screen);
            // Maximised, the terminal fills whatever canvas there is.
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            // So does a program's window, as far as there is memory for it.
            let window = desk.program_create(6, 100, 80, b"One").unwrap();
            desk.toggle_maximize(PROGRAM_IDS[0]).unwrap();
            assert_eq!(desk.windows.size(0), Some((app_windows::SURE_W, app_windows::SURE_H)));
            desk.focus_app(TERMINAL_ID).unwrap();
            assert_eq!(desk.grid(), (319, 97));
            desk.compose(&mut b.screen).unwrap();
            run(&mut desk, b"scale 200\r", &mut b.screen);
            assert_eq!(desk.grid(), desk.fit(TERMINAL_ID, 0));
            assert!(desk.grid().1 < grid.1 + 10);
            laid_out(&mut desk, &mut b.screen, 960, 540);
            run(&mut desk, b"scale 150\r", &mut b.screen);
            assert_eq!(desk.grid(), desk.fit(TERMINAL_ID, 0));
            laid_out(&mut desk, &mut b.screen, 1280, 720);
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            assert_eq!(desk.grid(), grid);
            desk.program_destroy(6, window).unwrap();
            // Too large a scale changes nothing.
            let out = run(&mut desk, b"scale 400\r", &mut b.screen);
            assert_eq!((out.action, desk.scale()), (Action::None, 150));
            laid_out(&mut desk, &mut b.screen, 1280, 720);
        }

        /// Two adapters' worth of screens; `stuck` ones refuse every change.
        struct TwoScreens {
            size: [Option<(u32, u32)>; 2],
            offered: [u16; 2],
            stuck: bool,
            sets: usize,
        }

        impl Screens for core::cell::RefCell<TwoScreens> {
            fn info(&self, screen: usize) -> Info {
                let own = self.borrow();
                Info { size: own.size[screen], offered: own.offered[screen], millimetres: None }
            }
            fn set(&mut self, screen: usize, size: Option<(u32, u32)>) -> bool {
                let own = self.get_mut();
                own.sets += 1;
                if !own.stuck {
                    own.size[screen] = size;
                }
                !own.stuck
            }
        }

        fn two(first: (u32, u32), second: Option<(u32, u32)>, offered: [u16; 2]) -> core::cell::RefCell<TwoScreens> {
            core::cell::RefCell::new(TwoScreens { size: [Some(first), second], offered, stuck: false, sets: 0 })
        }

        fn say(desk: &mut Desk<'_>, line: &[u8], screen: &mut dyn Output) {
            for &c in line {
                // The dotted i of the Turkish layout.
                let key = if c == b'i' { 0x34 } else { usage(c) };
                desk.key(key, true, facts, screen).unwrap();
                desk.key(key, false, facts, screen).unwrap();
            }
        }

        fn hint(desk: &Desk<'_>) -> String {
            (0..COLS).map(|x| desk.status().cell(1, x).ch()).collect()
        }

        #[test]
        fn a_desktop_that_no_installed_disk_started_confirms_no_kernel() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.confirm_start(), Ok(false));
        }

        const GUI: u16 = 0xe3;

        /// Hold `with` down while `usage` is pressed.
        fn chord(desk: &mut Desk<'_>, with: &[u16], usage: u16, screen: &mut dyn Output) {
            for &key in with {
                desk.key(key, true, facts, screen).unwrap();
            }
            press(desk, usage, screen);
            for &key in with {
                desk.key(key, false, facts, screen).unwrap();
            }
        }

        fn caption<'d>(desk: &'d Desk<'_>) -> &'d str {
            desk.helper.narrator.text()
        }

        #[test]
        fn the_magnifier_follows_the_keyboard_and_the_pointer_and_moves_nothing() {
            let mut b = bufs();
            let mut screens = two((1280, 800), None, [screen_modes::fitting(16 << 20), 0]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let plain = desk.screen_view(0).unwrap();
            assert_eq!(desk.seen_view(0), Some(plain));
            let windows = APPS.map(|app| desk.window(app));
            let mut zooms = Vec::new();
            for _ in 0..7 {
                chord(&mut desk, &[GUI], 0x2e, &mut b.screen);
                assert!(!desk.launcher_open());
                zooms.push(desk.setup.ease.zoom);
                // The prompt is in what is shown, and that is on the canvas.
                let seen = desk.seen_view(0).unwrap();
                let (w, h) = seen.view.logical_size();
                let spot = desk.spot().unwrap();
                assert!(seen.left >= 0 && seen.top >= 0 && seen.left as u32 + w <= 1280 && seen.top as u32 + h <= 800);
                assert!(spot.x as i32 >= seen.left && spot.x + spot.width <= seen.left as u32 + w, "{seen:?} {spot:?}");
                assert!(spot.y as i32 >= seen.top && spot.y + spot.height <= seen.top as u32 + h, "{seen:?} {spot:?}");
            }
            assert_eq!(zooms, [150, 200, 300, 400, 600, 800, 800]);
            assert_eq!(APPS.map(|app| desk.window(app)), windows, "only what is seen changes");
            assert_eq!(desk.screen_view(0), Some(plain));
            // The pointer goes everywhere, seen all the way.
            let mut held = 0;
            for (dx, dy) in [(-30_000, -30_000), (30_000, 0), (0, 30_000), (-30_000, 0)] {
                desk.pointer(dx, dy, 0, &mut held, &mut b.screen).unwrap();
                let (seen, (px, py)) = (desk.seen_view(0).unwrap(), desk.pointer_at());
                let (w, h) = seen.view.logical_size();
                assert!((seen.left..seen.left + w as i32).contains(&px) && (seen.top..seen.top + h as i32).contains(&py), "{seen:?} {px},{py}");
            }
            assert_eq!(desk.pointer_at(), (0, 799));
            // Slow moves add up under the glass.
            for _ in 0..16 {
                desk.pointer(1, 0, 0, &mut held, &mut b.screen).unwrap();
            }
            assert_eq!(desk.pointer_at(), (2, 799));
            // Another size stays with the pointer.
            for key in [0x2d, 0x2e] {
                chord(&mut desk, &[GUI], key, &mut b.screen);
                let seen = desk.seen_view(0).unwrap();
                assert!(seen.left <= 2 && seen.top + seen.view.logical_size().1 as i32 == 800, "{seen:?}");
            }
            // Typing brings the view back to the line.
            press(&mut desk, usage(b'x'), &mut b.screen);
            let (seen, spot) = (desk.seen_view(0).unwrap(), desk.spot().unwrap());
            assert!(seen.top <= spot.y as i32 && seen.left <= spot.x as i32);
            for _ in 0..7 {
                chord(&mut desk, &[GUI], 0x2d, &mut b.screen);
            }
            assert_eq!((desk.setup.ease.zoom, desk.seen_view(0)), (100, Some(plain)));
            // It is kept.
            chord(&mut desk, &[GUI], 0x57, &mut b.screen);
            assert!(read(&mut desk, "settings.conf").ends_with(b"magnify=150\n"));
        }

        #[test]
        fn the_glass_goes_along_and_clicks_land_where_they_look_to() {
            // Two screens of their own scale and turn beside each other.
            let mut b = bufs();
            let mut screens = two((1920, 1200), Some((1280, 800)), [screen_modes::fitting(64 << 20); 2]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let setup = Setup { scales: [150, 100], turns: [Turn::None, Turn::Half], ease: Ease { zoom: 300, look: Look::Glass, ..Ease::PLAIN }, ..desk.setup };
            desk.change_setup(setup).unwrap();
            if desk.trying().is_some() {
                desk.keep_screen().unwrap();
            }
            desk.after().unwrap();
            let screens = [0, 1].map(|n| desk.outputs.area(n));
            let mut held = 0;
            for look in [Look::Glass, Look::Strip] {
                desk.change_setup(Setup { ease: Ease { look, ..desk.setup.ease }, ..desk.setup }).unwrap();
                for (dx, dy) in [(-9000, -9000), (333, 251), (400, 300), (900, 10), (0, 500), (9000, 9000), (-9000, 0)] {
                    desk.pointer(dx, dy, 0, &mut held, &mut b.screen).unwrap();
                    let (px, py) = desk.pointer_at();
                    let on = desk.outputs.locate(px, py).unwrap().connector as usize;
                    assert_eq!(desk.glass(1 - on), None, "only where the pointer is");
                    let (glass, plain) = (desk.glass(on).unwrap(), desk.screen_view(on).unwrap());
                    assert_eq!(desk.seen_view(on), Some(plain), "the rest is as ever");
                    // What is under the pointer is what the glass has at it.
                    let seen = (glass.view.pixel(px - glass.left), glass.view.pixel(py - glass.top));
                    assert!(seen.0 >= 0 && seen.1 >= 0 && seen.0 < glass.area.width as i32 && seen.1 < glass.area.height as i32, "{glass:?} {px},{py}");
                    assert_eq!((glass.view.unit(seen.0) + glass.left, glass.view.unit(seen.1) + glass.top), (px, py));
                    let area = screens[on].unwrap();
                    assert!(glass.left >= area.x && glass.top >= area.y);
                }
            }
            // Its rim stands out, and is as far as can be from the rest where contrast is asked for.
            let rims = [false, true].map(|contrast| {
                desk.change_setup(Setup { ease: Ease { contrast, ..desk.setup.ease }, ..desk.setup }).unwrap();
                desk.rim_colour()
            });
            assert_eq!(rims, [Style::default().accent(), 0xffff_ff00]);
            desk.change_setup(Setup { ease: Ease { contrast: false, ..desk.setup.ease }, ..desk.setup }).unwrap();
            // The keyboard's place, once a key is pressed.
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            press(&mut desk, usage(b'x'), &mut b.screen);
            let (spot, on) = (desk.spot().unwrap(), desk.home(TERMINAL_ID).unwrap() as usize);
            let glass = desk.glass(on).unwrap();
            let (w, h) = glass.view.logical_size();
            assert!(spot.x as i32 >= glass.left && spot.y as i32 >= glass.top && spot.x + spot.width <= glass.left as u32 + w && spot.y + spot.height <= glass.top as u32 + h);
            // Typing under it shows it anew, and off is off.
            assert!(!core::mem::take(&mut desk.helper.turned));
            chord(&mut desk, &[GUI], 0x51, &mut b.screen);
            desk.change_setup(Setup { ease: Ease { zoom: 100, ..desk.setup.ease }, ..desk.setup }).unwrap();
            desk.after().unwrap();
            assert_eq!([desk.glass(0), desk.glass(1)], [None; 2]);
        }

        #[test]
        fn the_screen_reader_says_what_the_keyboard_is_on() {
            let mut b = bufs();
            let mut screens = two((1280, 800), None, [screen_modes::fitting(16 << 20), 0]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(!desk.desktop.shown().any(|(id, ..)| id == CAPTION_ID));
            say(&mut desk, b"access reader on\r", &mut b.screen);
            let (_, cx, cy, cw, ch) = desk.desktop.shown().find(|&(id, ..)| id == CAPTION_ID).unwrap();
            assert_eq!((cx, cy + ch as i32, cw), (0, 800 - taskbar::HEIGHT as i32, 1280));
            // Letters as they are typed and erased.
            press(&mut desk, usage(b'x'), &mut b.screen);
            assert_eq!(caption(&desk), "x");
            press(&mut desk, 0x2a, &mut b.screen);
            assert_eq!(caption(&desk), "x deleted");
            // What a command answers.
            say(&mut desk, b"pwd\r", &mut b.screen);
            assert!(caption(&desk).starts_with('/'), "{}", caption(&desk));
            // The menu, WolfSettings and WolfFiles by their entries.
            press(&mut desk, GUI, &mut b.screen);
            assert!(caption(&desk).contains("Wolf, menu. WolfTerminal"), "{}", caption(&desk));
            press(&mut desk, DOWN_KEY, &mut b.screen);
            assert_eq!(caption(&desk), "WolfMonitor");
            press(&mut desk, 0x29, &mut b.screen);
            chord(&mut desk, &[GUI], 0x20, &mut b.screen);
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            assert!(caption(&desk).contains("WolfSettings, list. Keyboard layout Turkish Q"), "{}", caption(&desk));
            press(&mut desk, DOWN_KEY, &mut b.screen);
            assert!(caption(&desk).starts_with("Pointer speed 1x How far"), "{}", caption(&desk));
            chord(&mut desk, &[GUI], 0x21, &mut b.screen);
            assert!(caption(&desk).contains("docs/") && caption(&desk).contains("folder"), "{}", caption(&desk));
            // Tab goes along a list, and Shift+Tab back, in each of them.
            for (open, own) in [(0x20, SETTINGS_ID), (0x21, FILES_ID), (GUI, LAUNCHER_ID)] {
                if open == GUI { press(&mut desk, GUI, &mut b.screen); } else { chord(&mut desk, &[GUI], open, &mut b.screen) }
                assert_eq!(desk.focused(), Some(own));
                press(&mut desk, 0x2b, &mut b.screen);
                let one = caption(&desk).to_string();
                press(&mut desk, 0x2b, &mut b.screen);
                assert_ne!(caption(&desk), one);
                chord(&mut desk, &[SHIFT], 0x2b, &mut b.screen);
                assert_eq!(caption(&desk), one, "{own}");
                // What is marked is said; Tab with Shift marks nothing.
                if own == FILES_ID {
                    chord(&mut desk, &[SHIFT], 0x52, &mut b.screen);
                    let said = caption(&desk).to_string();
                    assert!(said.starts_with("docs/") && said.ends_with("marked"), "{said}");
                    press(&mut desk, 0x29, &mut b.screen);
                    assert!(!caption(&desk).contains("marked"), "{}", caption(&desk));
                    press(&mut desk, DOWN_KEY, &mut b.screen);
                }
            }
            press(&mut desk, 0x29, &mut b.screen);
            // The taskbar.
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            assert!(caption(&desk).contains("Taskbar, buttons. WolfTerminal, open"), "{}", caption(&desk));
            press(&mut desk, 0x29, &mut b.screen);
            // All of a window, a page at a time.
            chord(&mut desk, &[GUI], 0x20, &mut b.screen);
            chord(&mut desk, &[GUI], 0x15, &mut b.screen);
            let all = caption(&desk).to_string();
            assert!(all.contains("Keyboard layout") && all.contains("Mouse keys"), "{all}");
            let page = |desk: &Desk<'_>| written(desk.helper.caption.terminal(), 0);
            let first = page(&desk);
            chord(&mut desk, &[GUI], 0x4e, &mut b.screen);
            assert_ne!(page(&desk), first);
            chord(&mut desk, &[GUI], 0x4b, &mut b.screen);
            assert_eq!(page(&desk), first);
            // Nothing covers it: the largest window ends above it.
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            let (_, y, _, h) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert!(y + h as i32 <= cy);
            say(&mut desk, b"access reader off\r", &mut b.screen);
            assert!(!desk.desktop.shown().any(|(id, ..)| id == CAPTION_ID));
        }

        #[test]
        fn windows_change_their_size_by_keys() {
            const ALT: u16 = 0xe2;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let keys = [GUI, ALT, SHIFT];
            let (cols, rows) = desk.term.grid();
            chord(&mut desk, &keys, 0x4f, &mut b.screen);
            chord(&mut desk, &keys, 0x51, &mut b.screen);
            assert!(desk.term.grid().0 > cols && desk.term.grid().1 > rows);
            chord(&mut desk, &keys, 0x50, &mut b.screen);
            chord(&mut desk, &keys, 0x52, &mut b.screen);
            assert_eq!(desk.term.grid(), (cols, rows));
            // WolfFiles too, no smaller than it can be, and whole on the
            // screen however large it gets.
            chord(&mut desk, &[GUI], 0x21, &mut b.screen);
            assert_eq!(desk.focused(), Some(FILES_ID));
            for (key, count) in [(0x50, 40), (0x52, 40), (0x4f, 90), (0x51, 90)] {
                (0..count).for_each(|_| chord(&mut desk, &keys, key, &mut b.screen));
                let (x, y, w, h) = desk.window(FILES_ID + FRAME).unwrap();
                assert!(x >= 0 && y >= 0 && x + w as i32 <= 1280 && y + h as i32 <= 800, "{x},{y} {w}x{h}");
                let (cols, rows) = desk.files_window.grid();
                assert!(cols >= MIN_COLS && rows >= MIN_ROWS);
                assert_eq!(desk.files.grid, (cols, rows));
            }
            // Closed and opened again it is as it was at first.
            desk.close(FILES_ID).unwrap();
            chord(&mut desk, &[GUI], 0x21, &mut b.screen);
            assert_eq!(desk.files_window.grid(), (FILES_COLS, FILES_ROWS));
            let handle = desk.program_create(7, 300, 200, b"Own").unwrap();
            chord(&mut desk, &keys, 0x4f, &mut b.screen);
            chord(&mut desk, &keys, 0x52, &mut b.screen);
            assert_eq!(desk.windows.size(0), Some((316, 184)));
            desk.program_destroy(7, handle).unwrap();
        }

        #[test]
        fn a_program_says_what_its_window_is_made_of() {
            use super::super::sdk_access::{self as sdk, Access};
            const ALT: u16 = 0xe2;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            say(&mut desk, b"access reader on\r", &mut b.screen);
            let handle = desk.program_create(7, 300, 200, b"Sign in").unwrap();
            let mut access = Access::new();
            let mut send = |desk: &mut Desk<'_>, on: usize, name: &str, sum: &str, checked: bool| {
                access.reset();
                access.add(sdk::Role::Edit, "Name", name, (10, 10, 200, 20));
                access.add(sdk::Role::Password, "Password", "not to be known", (10, 40, 200, 20));
                access.add(sdk::Role::Check, "Stay", "", (10, 70, 100, 20));
                access.add(sdk::Role::Button, "OK", "", (250, 190, 100, 20));
                access.add(sdk::Role::Label, "Said", sum, (0, 0, 9, 9));
                access.state(2, if checked { sdk::CHECKED } else { 0 }).state(4, sdk::LIVE);
                desk.program_access(7, handle, access.list(Some(on))).unwrap();
                access.listed();
                desk.narrate().unwrap();
            };
            let key = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                press(desk, 0x2b, screen);
                events(desk, 7, handle);
            };
            key(&mut desk, &mut b.screen);
            send(&mut desk, 0, "Ay", "", false);
            assert_eq!(caption(&desk), "Name, edit. Ay");
            send(&mut desk, 0, "Ayş", "", false);
            assert_eq!(caption(&desk), "ş");
            send(&mut desk, 1, "Ayş", "", false);
            assert_eq!(caption(&desk), "Password, password.");
            send(&mut desk, 2, "Ayş", "", false);
            assert_eq!(caption(&desk), "Stay, check box. off");
            send(&mut desk, 2, "Ayş", "", true);
            assert_eq!(caption(&desk), "on");
            send(&mut desk, 3, "Ayş", "", true);
            assert_eq!(caption(&desk), "OK, button.");
            // The magnifier goes there, to as much as the window shows.
            let (x, y, _, _) = desk.window(PROGRAM_IDS[0]).unwrap();
            assert_eq!(desk.spot(), Some(Rect { x: x as u32 + 250, y: y as u32 + 190, width: 50, height: 10 }));
            // What is to be heard is, after a key; by itself it is not.
            send(&mut desk, 3, "Ayş", "wrong password", true);
            assert_eq!(caption(&desk), "wrong password");
            desk.now += LISTEN_TICKS + 1;
            send(&mut desk, 3, "Ayş", "42 more", true);
            assert_eq!(caption(&desk), "wrong password");
            // All of it at once, and in the terminal.
            chord(&mut desk, &[GUI], 0x15, &mut b.screen);
            assert!(caption(&desk).contains("Name, edit. Ayş Password, password. Stay, check box. on OK, button. Said, label. 42 more"), "{}", caption(&desk));
            // Coming back names the window too.
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            say(&mut desk, b"access tree\r", &mut b.screen);
            let rows: Vec<String> = (0..desk.term.grid().1).map(|row| written(desk.term.terminal(), row).trim_end().to_string()).collect();
            for want in ["* WolfTerminal, window 600x400", "  Sign in, window 300x200", "    edit Name: Ayş", "    password Password", "    check box Stay: on", "    * button OK", "    label Said: 42 more", "    button Sign in, open", "    button Wolf menu"] {
                assert_eq!(rows.iter().filter(|row| *row == want).count(), 1, "{want}: {rows:#?}");
            }
            assert!(!rows.iter().any(|row| row.contains("not to be known")));
            chord(&mut desk, &[ALT], 0x2b, &mut b.screen);
            chord(&mut desk, &[ALT], 0x2b, &mut b.screen);
            assert_eq!(caption(&desk), "Sign in, OK, button.");
            // And back, and around.
            chord(&mut desk, &[ALT, SHIFT], 0x2b, &mut b.screen);
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            chord(&mut desk, &[ALT, SHIFT], 0x2b, &mut b.screen);
            chord(&mut desk, &[ALT, SHIFT], 0x2b, &mut b.screen);
            assert_eq!(caption(&desk), "Sign in, OK, button.");
            // Another process, a list that is none; the last one stays.
            assert!(matches!(desk.program_access(8, handle, b""), Err(ProgramError::Window(_))));
            assert!(matches!(desk.program_access(7, handle, &[1, 0, 0, 0]), Err(ProgramError::Access)));
            assert!(desk.helper.trees[0].tree().is_some());
            // The next window in its place says nothing of it.
            desk.program_destroy(7, handle).unwrap();
            desk.program_create(9, 300, 200, b"Next").unwrap();
            assert!(desk.helper.trees[0].tree().is_none());
        }

        /// Hear what there is to say, and where in the words the voice was.
        fn hear(speaker: &RefCell<Speaker>) -> (usize, usize) {
            let mut out = [0; wolfos_model::speech_voice::OUT_FRAME];
            let (mut frames, mut at) = (0, 0);
            while speaker.borrow_mut().frame(&mut out) {
                (frames, at) = (frames + 1, at.max(speaker.borrow().at()));
            }
            (frames, at)
        }

        #[test]
        fn what_the_reader_shows_is_said_and_can_be_held_and_hushed() {
            let mut b = bufs();
            let mut screens = two((1280, 800), None, [screen_modes::fitting(16 << 20), 0]);
            let speaker = RefCell::new(Speaker::new());
            b.speaker = RefCell::new(Speaker::new());
            let mut desk = open!(800, 600, b).unwrap();
            desk.speaker = &speaker;
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            press(&mut desk, usage(b'x'), &mut b.screen);
            assert!(!speaker.borrow().speaking(), "nobody asked");
            press(&mut desk, 0x28, &mut b.screen);
            say(&mut desk, b"access reader on\r", &mut b.screen);
            hear(&speaker);
            // A letter takes the place of the one before.
            press(&mut desk, usage(b'x'), &mut b.screen);
            press(&mut desk, usage(b'y'), &mut b.screen);
            assert!(speaker.borrow_mut().take_cut());
            let (letter, _) = hear(&speaker);
            assert!((20..200).contains(&letter), "{letter}");
            press(&mut desk, 0x28, &mut b.screen);
            // All of WolfSettings: held, gone on with, and the line below
            // goes along.
            chord(&mut desk, &[GUI], 0x20, &mut b.screen);
            chord(&mut desk, &[GUI], 0x15, &mut b.screen);
            chord(&mut desk, &[GUI], usage(b'p'), &mut b.screen);
            assert!(speaker.borrow().paused);
            let mut out = [1; wolfos_model::speech_voice::OUT_FRAME];
            assert!(!speaker.borrow_mut().frame(&mut out) && speaker.borrow().speaking());
            chord(&mut desk, &[GUI], usage(b'p'), &mut b.screen);
            assert!(!speaker.borrow().paused);
            let mut pages = vec![desk.helper.shown.1];
            while speaker.borrow_mut().frame(&mut out) {
                if desk.now % 10 == 0 {
                    desk.after_processes(desk.now, &mut b.screen).unwrap();
                }
                desk.now += 1;
                if pages.last() != Some(&desk.helper.shown.1) {
                    pages.push(desk.helper.shown.1);
                }
            }
            let (cols, rows) = desk.helper.caption.grid();
            let all = lines(desk.helper.narrator.text(), cols, rows).count().div_ceil(rows);
            assert!(all > 2 && pages == Vec::from_iter(0..all), "{pages:?} of {all}");
            // On the taskbar too, which stays where the keyboard is.
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            let bar = caption(&desk).to_string();
            for paused in [true, false] {
                chord(&mut desk, &[GUI], usage(b'p'), &mut b.screen);
                assert_eq!((speaker.borrow().paused, caption(&desk), desk.helper.bar.is_some()), (paused, &bar[..], true));
            }
            press(&mut desk, 0x2b, &mut b.screen);
            let next = caption(&desk).to_string();
            chord(&mut desk, &[SHIFT], 0x2b, &mut b.screen);
            chord(&mut desk, &[SHIFT], 0x2b, &mut b.screen);
            press(&mut desk, 0x2b, &mut b.screen);
            press(&mut desk, 0x2b, &mut b.screen);
            assert_eq!(caption(&desk), next, "Shift+Tab goes back");
            press(&mut desk, 0x29, &mut b.screen);
            // Ctrl ends it, and so does the reader's own end.
            chord(&mut desk, &[GUI], 0x15, &mut b.screen);
            assert!(speaker.borrow().speaking());
            press(&mut desk, 0xe0, &mut b.screen);
            assert!(!speaker.borrow().speaking() && speaker.borrow_mut().take_cut());
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            // In Turkish, faster and more quietly.
            let menu = |desk: &mut Desk<'_>, screen: &mut dyn Output| {
                press(desk, GUI, screen);
                let said = caption(desk).to_string();
                press(desk, 0x29, screen);
                said
            };
            assert!(menu(&mut desk, &mut b.screen).contains("Wolf, menu."));
            for line in [&b"access voice tr\r"[..], b"access speed 300\r", b"access volume 40\r"] {
                say(&mut desk, line, &mut b.screen);
            }
            {
                let speaker = speaker.borrow();
                assert_eq!((speaker.language.code(), speaker.rate, speaker.loud), ("tr", 300, 40));
            }
            // What is only heard differently is not a reason to paint it all.
            desk.desktop.take_changes();
            let setup = desk.setup;
            let painted = |desk: &mut Desk<'_>| desk.desktop.take_changes().iter().map(|area| area.width * area.height).max().unwrap_or(0);
            desk.change_setup(Setup { ease: Ease { loud: 50, ..setup.ease }, ..setup }).unwrap();
            assert!(painted(&mut desk) < desk.width * desk.height / 2);
            desk.change_setup(Setup { ease: Ease { light: true, ..setup.ease }, ..setup }).unwrap();
            assert_eq!(painted(&mut desk), desk.width * desk.height);
            desk.change_setup(setup).unwrap();
            let said = menu(&mut desk, &mut b.screen);
            assert!(said.contains("Wolf, menü."), "{said}");
            // A secret on the line is neither shown nor said.
            say(&mut desk, b"echo password", &mut b.screen);
            chord(&mut desk, &[SHIFT], usage(b'0'), &mut b.screen);
            assert_eq!(caption(&desk), "eşittir");
            press(&mut desk, usage(b's'), &mut b.screen);
            assert_eq!(caption(&desk), "gizli");
            say(&mut desk, b"wordfsh\r", &mut b.screen);
            assert!(!caption(&desk).contains("swordf") && caption(&desk).contains("gizli"), "{}", caption(&desk));
            assert!(read(&mut desk, "settings.conf").ends_with(b"voicespeed=300\nvoicevolume=040\nvoice=tr\nlanguage=en\n"));
            chord(&mut desk, &[GUI], 0x20, &mut b.screen);
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            say(&mut desk, b"access reader off\r", &mut b.screen);
            assert!(!speaker.borrow().speaking());
        }

        #[test]
        fn the_number_pad_stands_for_the_mouse_where_asked() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let at = desk.pointer_at();
            press(&mut desk, 0x5e, &mut b.screen);
            assert_eq!((desk.pointer_at(), desk.pointer_by_keys()), (at, false));
            press(&mut desk, 0x28, &mut b.screen);
            say(&mut desk, b"access keys on\r", &mut b.screen);
            assert!(desk.pointer_by_keys());
            let at = desk.pointer_at();
            for (key, dx, dy) in [(0x5e, 2, 0), (0x5c, -2, 0), (0x60, 0, -2), (0x5a, 0, 2), (0x5f, -2, -2), (0x5b, 2, 2)] {
                press(&mut desk, key, &mut b.screen);
                let now = desk.pointer_at();
                press(&mut desk, match key { 0x5e => 0x5c, 0x5c => 0x5e, 0x60 => 0x5a, 0x5a => 0x60, 0x5f => 0x5b, _ => 0x5f }, &mut b.screen);
                assert_eq!((now.0 - at.0, now.1 - at.1), (dx, dy), "{key:x}");
                assert_eq!(desk.pointer_at(), at);
            }
            // Held, it goes faster.
            let from = desk.pointer_at().0;
            for _ in 0..12 {
                desk.key(0x5e, true, facts, &mut b.screen).unwrap();
            }
            desk.key(0x5e, false, facts, &mut b.screen).unwrap();
            assert!(desk.pointer_at().0 - from > 40);
            // 5 clicks: the taskbar opens WolfSettings.
            let mut held = 0;
            to(&mut desk, 236 + 20, 590, &mut held, &mut b.screen);
            press(&mut desk, 0x5d, &mut b.screen);
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            // 0 holds the button: the window goes along until it is let go.
            let (x, y, _, _) = desk.window(SETTINGS_ID + FRAME).unwrap();
            to(&mut desk, x + 60, y + 6, &mut held, &mut b.screen);
            press(&mut desk, 0x62, &mut b.screen);
            for _ in 0..8 {
                press(&mut desk, 0x5a, &mut b.screen);
            }
            press(&mut desk, 0x62, &mut b.screen);
            press(&mut desk, 0x5a, &mut b.screen);
            assert_eq!(desk.window(SETTINGS_ID + FRAME).unwrap().1, y + 16);
        }

        #[test]
        fn windows_are_placed_by_keys_and_stay_in_reach() {
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((1920, 1080)), [0b11, 0b11]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let frame = |desk: &Desk<'_>| desk.window(TERMINAL_ID + FRAME).unwrap();
            let (left, top, w, h) = desk.work(0);
            // Half the screen each.
            chord(&mut desk, &[GUI], 0x50, &mut b.screen);
            let (x, y, fw, fh) = frame(&desk);
            assert!((x, y) == (left, top) && fw <= w / 2 && fw + 6 > w / 2 && fh <= h && fh + 10 > h, "{fw}x{fh} of {w}x{h}");
            chord(&mut desk, &[GUI], 0x4f, &mut b.screen);
            assert_eq!(frame(&desk).0 + frame(&desk).2 as i32, left + w as i32);
            // A little at a time, never out of reach.
            let before = frame(&desk);
            chord(&mut desk, &[GUI, LEFT_ALT], 0x50, &mut b.screen);
            assert_eq!(frame(&desk).0, before.0 - NUDGE);
            for _ in 0..200 {
                chord(&mut desk, &[GUI, LEFT_ALT], 0x51, &mut b.screen);
            }
            let (_, y, _, _) = frame(&desk);
            assert!(y + window_frame::TITLE_H as i32 <= top + h as i32 && y > top);
            // To the other screen and back, whole on each, its text's size
            // and the scale those of the screen.
            for to in [1u8, 0] {
                chord(&mut desk, &[GUI, SHIFT], 0x4f, &mut b.screen);
                assert_eq!(desk.home(TERMINAL_ID).unwrap(), to);
                let ((l, t, w, h), (x, y, fw, fh)) = (desk.work(to), frame(&desk));
                assert!(x >= l && y >= t && x + fw as i32 <= l + w as i32 && y + fh as i32 <= t + h as i32, "{to}");
                assert_terminal_framed(&desk);
            }
            // Dropped below the screen by the pointer, it comes back up.
            let (x, y, _, _) = frame(&desk);
            let mut held = 0;
            to(&mut desk, x + 60, y + 6, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 5000, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            let (_, y, _, _) = frame(&desk);
            assert!(y + window_frame::TITLE_H as i32 <= top + h as i32);
        }

        /// Take hold of a window's title bar and move it to a place.
        fn carry(desk: &mut Desk<'_>, app: u32, (x, y): (i32, i32), held: &mut u8, screen: &mut dyn Output) {
            let (fx, fy, fw, _) = desk.window(app + FRAME).unwrap();
            to(desk, fx + fw as i32 / 3, fy + 6, held, screen);
            desk.pointer(0, 0, 1, held, screen).unwrap();
            to(desk, x, y, held, screen);
        }

        #[test]
        fn windows_fill_halves_and_quarters() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let work = desk.work(0);
            let (left, top) = (work.0, work.1);
            let (right, bottom) = (left + work.2 as i32, top + work.3 as i32);
            let first = desk.window(TERMINAL_ID + FRAME).unwrap();
            // In the part, at its outer corner, and as large as whole cells get.
            let fills = |desk: &Desk<'_>, app: u32, zone: Zone| {
                let (x, y, w, h) = desk.window(app + FRAME).unwrap();
                let (zx, zy, zw, zh) = zone.of(work);
                let (to_right, to_bottom) = zone.ends();
                assert!(w <= zw && zw - w < 20 && h <= zh && zh - h < 24, "{zone:?} {w}x{h} of {zw}x{zh}");
                assert_eq!(if to_right { x + w as i32 } else { x }, if to_right { zx + zw as i32 } else { zx }, "{zone:?}");
                assert_eq!(if to_bottom { y + h as i32 } else { y }, if to_bottom { zy + zh as i32 } else { zy }, "{zone:?}");
                assert_eq!(desk.snapped(app).map(|snapped| snapped.0), Some(zone));
            };
            // By keys through every part, and back to how it was.
            for (key, zone) in [
                (0x50, Zone::Left), (0x52, Zone::TopLeft), (0x4f, Zone::TopRight), (0x51, Zone::Right), (0x51, Zone::BottomRight),
                (0x50, Zone::BottomLeft), (0x52, Zone::Left), (0x52, Zone::TopLeft), (0x52, Zone::Whole), (0x4f, Zone::Right), (0x51, Zone::BottomRight),
            ] {
                chord(&mut desk, &[GUI], key, &mut b.screen);
                fills(&desk, TERMINAL_ID, zone);
                assert_eq!(desk.maximized(), zone == Zone::Whole);
                assert_terminal_framed(&desk);
            }
            chord(&mut desk, &[GUI], 0x51, &mut b.screen);
            assert_eq!((desk.window(TERMINAL_ID + FRAME).unwrap(), desk.focused()), (first, Some(TERMINAL_ID)));
            // Nothing is left to go back to: Down puts it aside.
            chord(&mut desk, &[GUI], 0x51, &mut b.screen);
            assert!(desk.desktop.hidden(TERMINAL_ID).unwrap());
            taskbar_button(&mut desk, 0, &mut b.screen);
            // By the pointer: an outline first, and the part once let go.
            let mut held = 0;
            let outline = |desk: &Desk<'_>| SNAP_IDS.iter().filter(|&&id| !desk.desktop.hidden(id).unwrap()).count();
            for (at, zone) in [((0, 400), Zone::Left), ((1279, 700), Zone::BottomRight), ((640, 0), Zone::Whole), ((0, 0), Zone::TopLeft), ((1279, 300), Zone::Right)] {
                carry(&mut desk, TERMINAL_ID, at, &mut held, &mut b.screen);
                assert_eq!((outline(&desk), desk.helper.snap_to), (4, Some((0, zone))));
                let (x, y, _, h) = desk.window(SNAP_IDS[2]).unwrap();
                assert_eq!((x, y, h), (zone.of(work).0, zone.of(work).1, zone.of(work).3));
                // While it is carried it has its own size.
                assert_eq!((desk.window(TERMINAL_ID + FRAME).unwrap().2, desk.window(TERMINAL_ID + FRAME).unwrap().3), (first.2, first.3));
                desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
                fills(&desk, TERMINAL_ID, zone);
                assert_eq!(outline(&desk), 0);
                // It goes back to before all of that, not to where it was let go.
                assert_eq!(desk.snapped(TERMINAL_ID).unwrap().1.0, first.0);
                assert_eq!(desk.snapped(TERMINAL_ID).unwrap().1.1, first.1);
            }
            // Taken from the pointer meanwhile, nothing of it stays.
            carry(&mut desk, TERMINAL_ID, (0, 400), &mut held, &mut b.screen);
            assert_eq!(outline(&desk), 4);
            for usage in [GUI, LEFT_CTRL] {
                desk.key(usage, true, facts, &mut b.screen).unwrap();
            }
            press(&mut desk, 0x1f, &mut b.screen);
            assert_eq!((outline(&desk), desk.helper.snap_to), (0, None));
            press(&mut desk, 0x1e, &mut b.screen);
            for usage in [LEFT_CTRL, GUI] {
                desk.key(usage, false, facts, &mut b.screen).unwrap();
            }
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            // Away from the edge again there is none, and it is just moved.
            carry(&mut desk, TERMINAL_ID, (0, 400), &mut held, &mut b.screen);
            to(&mut desk, 500, 400, &mut held, &mut b.screen);
            assert_eq!(outline(&desk), 0);
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            let (x, y, w, h) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert_eq!((w, h, desk.snapped(TERMINAL_ID)), (first.2, first.3, None));
            assert!(x < 500 && x + w as i32 > 500 && y < 400 && y + 16 > 400);
            // Pressed on its title, or shaken a little, it stays in its part.
            chord(&mut desk, &[GUI], 0x50, &mut b.screen);
            let half = desk.window(TERMINAL_ID + FRAME).unwrap();
            click(&mut desk, half.0 + 90, half.1 + 6, &mut b.screen);
            carry(&mut desk, TERMINAL_ID, (half.0 + half.2 as i32 / 3 + 5, half.1 + 9), &mut held, &mut b.screen);
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap(), half);
            // By its button what shares the screen with it comes along, over what covered it.
            let monitor = |desk: &Desk<'_>| desk.desktop.order().position(|id| id == MONITOR_ID).unwrap();
            let terminal = |desk: &Desk<'_>| desk.desktop.order().position(|id| id == TERMINAL_ID).unwrap();
            taskbar_button(&mut desk, 1, &mut b.screen);
            chord(&mut desk, &[GUI], 0x4f, &mut b.screen);
            taskbar_button(&mut desk, 2, &mut b.screen);
            let settings = |desk: &Desk<'_>| desk.desktop.order().position(|id| id == SETTINGS_ID).unwrap();
            assert!(settings(&desk) > monitor(&desk).max(terminal(&desk)));
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            assert!(terminal(&desk) > monitor(&desk) && monitor(&desk) > settings(&desk));
            // Resized it fills no part, and has nothing to go back to.
            chord(&mut desk, &[GUI, LEFT_ALT, SHIFT], 0x50, &mut b.screen);
            assert_eq!(desk.snapped(TERMINAL_ID), None);
            // A window of one size stands in the corner, and is never whole.
            taskbar_button(&mut desk, 2, &mut b.screen);
            let own = desk.window(SETTINGS_ID + FRAME).unwrap();
            carry(&mut desk, SETTINGS_ID, (640, 0), &mut held, &mut b.screen);
            assert_eq!(outline(&desk), 0);
            to(&mut desk, 1279, 799, &mut held, &mut b.screen);
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            let (x, y, w, h) = desk.window(SETTINGS_ID + FRAME).unwrap();
            assert_eq!((w, h, x + w as i32), (own.2, own.3, right));
            assert!(y >= top && (y + h as i32 == bottom || y == top));
            // On every canvas each part holds what it is given.
            for (w, h) in [(640, 480), (800, 600), (1920, 1080), (MAX_WIDTH, MAX_HEIGHT)] {
                let mut b = bufs();
                let mut desk = open!(w, h, b).unwrap();
                desk.start(facts(), &mut b.screen).unwrap();
                for app in [TERMINAL_ID, FILES_ID, EDITOR_ID, SETTINGS_ID] {
                    desk.launch(app).unwrap();
                    for zone in Zone::ALL {
                        desk.snap(app, 0, zone, (0, 0)).unwrap();
                        let ((x, y, fw, _), (left, top, ww, _)) = (desk.window(app + FRAME).unwrap(), desk.work(0));
                        assert!(x >= left && y >= top && x + fw as i32 <= left + ww as i32, "{w}x{h} {app} {zone:?}");
                    }
                    desk.compose(&mut b.screen).unwrap();
                }
            }
        }

        #[test]
        fn the_taskbar_is_used_by_keys() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            for _ in 0..2 {
                press(&mut desk, 0x4f, &mut b.screen);
            }
            assert_eq!(desk.helper.bar, Some(2));
            press(&mut desk, 0x28, &mut b.screen);
            assert_eq!((desk.helper.bar, desk.focused()), (None, Some(SETTINGS_ID)));
            // Left of the first is the Wolf button.
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            press(&mut desk, 0x50, &mut b.screen);
            press(&mut desk, 0x28, &mut b.screen);
            assert!(desk.launcher_open());
            press(&mut desk, 0x29, &mut b.screen);
            // Escape leaves, and any other key is the window's again.
            chord(&mut desk, &[GUI], 0x1e, &mut b.screen);
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            press(&mut desk, 0x29, &mut b.screen);
            assert_eq!(desk.helper.bar, None);
            chord(&mut desk, &[GUI], 0x17, &mut b.screen);
            press(&mut desk, usage(b'x'), &mut b.screen);
            assert_eq!((desk.helper.bar, row(&desk, 1).as_str()), (None, "wolf:~$ x"));
        }

        #[test]
        fn the_terminals_letters_have_a_size_of_their_own() {
            let mut b = bufs();
            let mut screens = two((1280, 800), None, [1, 0]);
            let mut desk = open!(1280, 800, b).unwrap();
            desk.set_screens(&mut screens);
            desk.even = true;
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!((desk.term.cell(), desk.editor_window.cell()), ((8, 16), (8, 16)));
            let other = desk.settings_window.cell();
            say(&mut desk, b"echo alinethatisalotlongerthananarrowwindowiswide\r", &mut b.screen);
            // Ctrl with plus, minus and 0, in the window that has the keyboard.
            ctrl(&mut desk, PLUS[0], &mut b.screen);
            assert_eq!((desk.setup.typed, desk.term.cell()), (125, (10, 20)));
            ctrl(&mut desk, MINUS[0], &mut b.screen);
            ctrl(&mut desk, MINUS[0], &mut b.screen);
            ctrl(&mut desk, MINUS[0], &mut b.screen);
            assert_eq!((desk.setup.typed, desk.term.cell()), (75, (6, 12)), "there is none smaller");
            for _ in 0..TYPE.len() {
                ctrl(&mut desk, PLUS[0], &mut b.screen);
            }
            assert_eq!((desk.setup.typed, desk.term.cell()), (250, (20, 40)));
            // The window stays on the canvas, and its lines whole.
            let (x, y, w, h) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert!(x >= 0 && y >= 0 && x as u32 + w <= 1280 && y as u32 + h <= 800, "{x} {y} {w} {h}");
            ctrl(&mut desk, ZERO, &mut b.screen);
            assert_eq!((desk.setup.typed, desk.term.cell()), (0, (8, 16)));
            assert_eq!(desk.settings_window.cell(), other, "the rest is as it was");
            let _ = desk.resize_app(TERMINAL_ID, 0, 30, 20).unwrap();
            let shown: String = (0..20).map(|n| latin5(&desk.term.terminal().row_text(n))).collect();
            assert!(shown.contains("alinethatisalotlongerthananarrowwindowiswide"), "{shown}");
            // The same by a command and in the settings.
            say(&mut desk, b"screens type 150\r", &mut b.screen);
            assert_eq!((desk.setup.typed, desk.term.cell()), (150, (12, 24)));
            desk.settings_change(Change::Type(1)).unwrap();
            assert_eq!(desk.setup.typed, 175);
            // Without the font they are as large as all text.
            (desk.even, desk.dressed) = (false, false);
            desk.lay_out().unwrap();
            assert_eq!(desk.term.cell(), (6, 10));
        }

        #[test]
        fn at_every_scale_windows_menus_and_choices_are_on_the_screen() {
            let typed_ni = letters("ni");
            for size in [(640, 480), (800, 600), (1366, 768), (1920, 1080), (3840, 2160)] {
                for scale in display_viewport::SCALES {
                    for letters in LETTERS {
                        let mut b = bufs();
                        let mut screens = two(size, None, [1, 0]);
                        let mut desk = open!(800, 600, b).unwrap();
                        desk.input.words = Words::find(WORDS).unwrap();
                        desk.set_screens(&mut screens);
                        if desk.shown_as(0, (size.0.into(), size.1.into()), scale).is_none() {
                            continue;
                        }
                        desk.setup = Setup { scales: [scale, 0], letters, ..Setup::PLAIN };
                        desk.even = letters != 100;
                        desk.start(facts(), &mut b.screen).unwrap();
                        let (w, h) = desk.canvas();
                        for app in APPS.into_iter().take(5) {
                            desk.launch(app).unwrap();
                        }
                        desk.compose(&mut b.screen).unwrap();
                        laid_out(&mut desk, &mut b.screen, w, h);
                        // An input method's choices, from a line anywhere.
                        choose_layout(&mut desk, "zh");
                        for app in [TERMINAL_ID, EDITOR_ID] {
                            desk.focus_app(app).unwrap();
                            for _ in 0..3 {
                                press_all(&mut desk, &typed_ni, &mut b.screen);
                                let (_, x, y, iw, ih) = desk.desktop.shown().find(|&(id, ..)| id == INPUT_ID).unwrap();
                                assert!(x >= 0 && y >= 0 && x as u32 + iw <= w && y as u32 + ih <= h, "{size:?} {scale} {letters}: {x},{y} {iw}x{ih}");
                                press(&mut desk, 0x29, &mut b.screen);
                                for _ in 0..20 {
                                    press(&mut desk, 0x28, &mut b.screen);
                                }
                            }
                        }
                    }
                }
            }
        }

        #[test]
        fn a_new_screen_size_is_kept_by_enter_and_goes_back_without_it() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [screen_modes::fitting(16 << 20), 0]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.canvas(), (1024, 768));
            // Busy with input since tick 400: the time to answer still
            // starts at the request.
            desk.after_processes(400, &mut b.screen).unwrap();
            desk.tell_ticks(1000);
            say(&mut desk, b"resolution 1920x1080", &mut b.screen);
            // The Enter that asks for it, held, does not also confirm it.
            for _ in 0..3 {
                desk.key(0x28, true, facts, &mut b.screen).unwrap();
            }
            assert_eq!(desk.trying(), Some((0, (1920, 1080))));
            desk.key(0x28, false, facts, &mut b.screen).unwrap();
            assert_eq!(desk.view().unwrap().physical().width, 1920);
            laid_out(&mut desk, &mut b.screen, 1280, 720);
            assert!(hint(&desk).contains("Screen 1  1920x1080: Enter keeps it, Esc goes back. Back by itself in 15 s"), "{}", hint(&desk));
            // Nothing typed meanwhile reaches a window or is saved.
            say(&mut desk, b"halt", &mut b.screen);
            desk.after_processes(2400, &mut b.screen).unwrap();
            assert!(hint(&desk).contains("in 1 s"), "{}", hint(&desk));
            assert!(!desk.files.exists(wolf_settings::FILE));
            let all = desk.after_processes(2500, &mut b.screen).unwrap().unwrap();
            assert_eq!((all.x, all.y, all.width, all.height), (0, 0, 1024, 768));
            assert_eq!((desk.trying(), desk.canvas()), (None, (1024, 768)));
            assert!(hint(&desk).contains("its size from before"));
            laid_out(&mut desk, &mut b.screen, 1024, 768);
            // Esc takes it back at once, with the scale it had to give up.
            assert!(desk.set_scale(125).unwrap());
            say(&mut desk, b"resolution 640x480\r", &mut b.screen);
            assert_eq!((desk.scale(), desk.canvas()), (0, (640, 480)));
            laid_out(&mut desk, &mut b.screen, 640, 480);
            desk.key(0x29, true, facts, &mut b.screen).unwrap();
            assert_eq!((desk.trying(), desk.scale(), desk.canvas()), (None, 125, (819, 614)));
            // Kept, it is what the next start uses.
            say(&mut desk, b"resolution 1920x1080\r", &mut b.screen);
            desk.key(0x28, true, facts, &mut b.screen).unwrap();
            assert_eq!(desk.trying(), None);
            let file = read(&mut desk, "settings.conf");
            assert_eq!(file, b"layout=tr-q\nspeed=1\nvolume=100\nmuted=0\nscale=125\nscreen=1920x1080\n");
            desk.after_processes(9000, &mut b.screen).unwrap();
            assert_eq!(desk.canvas(), (1536, 864));

            for (offered, size) in [(screen_modes::fitting(16 << 20), (1536, 864)), (0x0f, (819, 614))] {
                let mut b = bufs();
                b.wolf_files.write_file(wolf_settings::FILE, &file).unwrap();
                let mut screens = two((1024, 768), None, [offered, 0]);
                let mut desk = open!(800, 600, b).unwrap();
                desk.set_screens(&mut screens);
                let all = desk.start(facts(), &mut b.screen).unwrap().unwrap();
                assert_eq!((all.width, all.height), size);
                assert_eq!(desk.trying(), None);
                // A choice this screen can't follow is not forgotten.
                desk.store_settings().unwrap();
                assert_eq!(read(&mut desk, "settings.conf"), file);
            }
        }

        #[test]
        fn a_refused_size_changes_nothing() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [0x7f, 0]);
            screens.get_mut().stuck = true;
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            say(&mut desk, b"resolution 640x480\r", &mut b.screen);
            assert_eq!((desk.trying(), desk.canvas()), (None, (1024, 768)));
            assert!(hint(&desk).contains("did not take that size"));
            // Not offered, never asked for; the one shown is no change.
            say(&mut desk, b"resolution 3840x2160\rresolution 1024x768\rresolution 2 off\r", &mut b.screen);
            drop(desk);
            assert_eq!(screens.get_mut().sets, 1);
        }

        #[test]
        fn a_second_screen_shows_more_desktop() {
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((800, 600)), [screen_modes::fitting(16 << 20); 2]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            let all = desk.start(facts(), &mut b.screen).unwrap().unwrap();
            assert_eq!((all.width, all.height), (2080, 720));
            assert_eq!(desk.screen_view(1).map(|on| (on.view.logical_size(), on.left)), Some(((800, 600), 1280)));
            // The bars stay on the first screen.
            assert_eq!(desk.window(TASKBAR_ID), Some((0, 680, 1280, taskbar::HEIGHT)));
            // The pointer crosses, and stops at the shorter screen's edge.
            let mut held = 0;
            let mut go = |desk: &mut Desk<'_>, dx, dy, buttons, screen: &mut dyn Output| {
                desk.pointer(dx, dy, buttons, &mut held, screen).unwrap();
                desk.pointer_at()
            };
            assert_eq!(go(&mut desk, 1000, 0, 0, &mut b.screen), (1640, 360));
            assert_eq!(go(&mut desk, 0, 500, 0, &mut b.screen), (1640, 599));
            assert_eq!(go(&mut desk, 5000, 0, 0, &mut b.screen), (2079, 599));
            // From below its bottom edge there is no way across.
            assert_eq!(go(&mut desk, -1000, 0, 0, &mut b.screen), (1079, 599));
            assert_eq!(go(&mut desk, 0, 90, 0, &mut b.screen), (1079, 689));
            assert_eq!(go(&mut desk, 400, 0, 0, &mut b.screen), (1279, 689));
            // A window dragged over is drawn there and fills it when maximised.
            let grid = desk.grid();
            desk.place(TERMINAL_ID, 1400, 50).unwrap();
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            assert_eq!(desk.grid(), desk.fit(TERMINAL_ID, 1));
            assert_eq!(desk.window(TERMINAL_ID + FRAME).map(|(x, y, _, _)| (x, y)), Some((1280, 0)));
            desk.compose(&mut b.screen).unwrap();
            assert_ne!(b.screen[2080 * 5 + 1300], BACKGROUND);
            // Another scale keeps it there.
            assert!(desk.set_scale(150).unwrap());
            assert_eq!(desk.canvas().0, 853 + 800, "the second falls back to its own scale");
            assert_eq!(desk.window(TERMINAL_ID + FRAME).map(|(x, y, _, _)| (x, y)), Some((853, 0)));
            assert!(desk.set_scale(0).unwrap());
            // Switched off, everything comes back to the first, for good.
            desk.focus_app(TERMINAL_ID).unwrap();
            say(&mut desk, b"resolution 2 off\r", &mut b.screen);
            assert_eq!((desk.canvas(), desk.trying(), desk.screen_view(1).is_none()), ((1280, 720), None, true));
            assert_eq!(desk.grid(), desk.fit(TERMINAL_ID, 0));
            laid_out(&mut desk, &mut b.screen, 1280, 720);
            assert!(String::from_utf8(read(&mut desk, "settings.conf")).unwrap().ends_with("screen2=off\n"));
            // Restored, it does not go to where only the second screen was.
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            assert_eq!(desk.grid(), grid);
            desk.compose(&mut b.screen).unwrap();
            laid_out(&mut desk, &mut b.screen, 1280, 720);
            // On again is tried like any size.
            say(&mut desk, b"resolution 2 1920x1080\r", &mut b.screen);
            assert_eq!((desk.canvas(), desk.trying()), ((2560, 720), Some((1, (1920, 1080)))));
            desk.key(0x29, true, facts, &mut b.screen).unwrap();
            assert_eq!((desk.canvas(), desk.infos()[1].size), ((1280, 720), None));
        }

        #[test]
        fn the_screens_stand_as_asked_and_go_back_by_themselves() {
            use wolfos_model::screen_setup::Place;
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((800, 600)), [screen_modes::fitting(16 << 20); 2]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let bars = |desk: &Desk<'_>| (desk.window(STATUS_ID).unwrap(), desk.window(TASKBAR_ID).unwrap());
            let answer = |desk: &mut Desk<'_>, key, screen: &mut dyn Output| {
                desk.key(key, true, facts, screen).unwrap();
                desk.key(key, false, facts, screen).unwrap();
            };
            let (tx, ty, _, _) = desk.window(TERMINAL_ID + FRAME).unwrap();
            // The second screen at the left: everything of the first moves
            // over with it.
            say(&mut desk, b"screens second left\r", &mut b.screen);
            assert!(hint(&desk).contains("Screens  as asked: Enter keeps it"), "{}", hint(&desk));
            assert_eq!(bars(&desk), ((800, 0, 1280, BELOW_STATUS), (800, 680, 1280, taskbar::HEIGHT)));
            assert_eq!(desk.window(TERMINAL_ID + FRAME).map(|(x, y, ..)| (x, y)), Some((tx + 800, ty)));
            assert_eq!(desk.screen_view(1).map(|on| (on.left, on.top)), Some((0, 0)));
            let mut held = 0;
            desk.pointer(-1000, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.pointer_at(), (440, 360), "the pointer crosses to the left");
            // Without an answer they stand as before, and nothing is kept.
            desk.after_processes(5000, &mut b.screen).unwrap();
            assert_eq!((desk.setup, desk.trying()), (Setup::PLAIN, None));
            assert_eq!(bars(&desk).1, (0, 680, 1280, taskbar::HEIGHT));
            assert!(!desk.files.exists(wolf_settings::FILE));
            // Above, kept.
            say(&mut desk, b"screens second above\r", &mut b.screen);
            answer(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!((desk.canvas(), bars(&desk).1), ((1280, 1320), (0, 1280, 1280, taskbar::HEIGHT)));
            assert_eq!(desk.window(TERMINAL_ID + FRAME).map(|(x, y, ..)| (x, y)), Some((tx, ty + 600)));
            assert!(read(&mut desk, "settings.conf").ends_with(b"muted=0\nsecond=above\n"));
            // The bars on the second screen, and windows can fill the first.
            say(&mut desk, b"screens primary 2\r", &mut b.screen);
            answer(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(bars(&desk), ((0, 0, 800, BELOW_STATUS), (0, 560, 800, taskbar::HEIGHT)));
            assert_eq!(desk.work(0), (0, 600, 1280, 720));
            let window = desk.program_create(6, 100, 80, b"One").unwrap();
            assert_eq!(desk.home(PROGRAM_IDS[0]).ok(), Some(1));
            desk.program_destroy(6, window).unwrap();
            // Turned, the first is as tall as it was wide.
            desk.focus_app(TERMINAL_ID).unwrap();
            say(&mut desk, b"screens turn 1 90\r", &mut b.screen);
            answer(&mut desk, ENTER_KEY, &mut b.screen);
            let on = desk.screen_view(0).unwrap();
            assert_eq!((on.view.logical_size(), on.turn, on.top), ((720, 1280), Turn::Quarter, 600));
            // A tablet's places are the glass's, however it is turned.
            for (at, wanted) in [((0, 0), (0, 1879)), ((32767, 0), (0, 600)), ((0, 32767), (719, 1879)), ((16384, 16384), (360, 1239))] {
                desk.pointer_at_glass(at, 0, &mut held, &mut b.screen).unwrap();
                assert_eq!(desk.pointer_at(), wanted, "{at:?}");
            }
            assert_eq!(desk.pointer_at_glass((16384, 16384), 0, &mut held, &mut b.screen).unwrap(), None, "it is there already");
            // Both show the same: the primary's desktop, whole, on the other.
            say(&mut desk, b"screens second mirror\r", &mut b.screen);
            answer(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.canvas(), (800, 600));
            let on = desk.screen_view(0).unwrap();
            assert_eq!((on.view.percent(), on.view.physical().width, on.view.physical().height, on.inset), (90, 720, 540, (0, 370)));
            for app in [TERMINAL_ID, MONITOR_ID] {
                let (x, y, ..) = desk.window(app + FRAME).unwrap();
                assert!(x < 800 && (BELOW_STATUS as i32..600).contains(&y), "{app}: {x},{y}");
            }
            // The next start stands the same way.
            let (file, setup) = (read(&mut desk, "settings.conf"), desk.setup);
            assert_eq!(setup, Setup { turns: [Turn::Quarter, Turn::None], place: Place::Mirror, primary: 1, ..Setup::PLAIN });
            let mut b = bufs();
            b.wolf_files.write_file(wolf_settings::FILE, &file).unwrap();
            let mut screens = two((1280, 720), Some((800, 600)), [0x7f, 0x7f]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!((desk.setup, desk.canvas(), desk.main), (setup, (800, 600), 1));
            // With the second gone the first has the bars, turned as chosen.
            say(&mut desk, b"resolution 2 off\r", &mut b.screen);
            assert_eq!((desk.main, desk.canvas()), (0, (720, 1280)));
            laid_out(&mut desk, &mut b.screen, 720, 1280);
        }

        #[test]
        fn larger_text_keeps_every_window_whole_and_on_the_screen() {
            for (w, h) in [(640, 480), (800, 600), (1280, 720), (1920, 1080), (3840, 2160)] {
                let mut b = bufs();
                let mut screens = two((w as u32, h as u32), None, [0; 2]);
                let mut desk = open!(w, h, b).unwrap();
                desk.set_screens(&mut screens);
                desk.start(facts(), &mut b.screen).unwrap();
                desk.set_scale(100).unwrap();
                for app in [FILES_ID, EDITOR_ID, SETTINGS_ID, MONITOR_ID, TERMINAL_ID] {
                    desk.show(app).unwrap();
                    desk.focus_app(app).unwrap();
                }
                for line in [&b"screens text 200\r"[..], b"screens text 150\r", b"screens text 100\r"] {
                    say(&mut desk, line, &mut b.screen);
                    assert_eq!(desk.trying(), None, "a text size needs no answer");
                    let letters = desk.setup.letters;
                    laid_out(&mut desk, &mut b.screen, w as u32, h as u32);
                    for (app, zoom) in [
                        (TERMINAL_ID, desk.term.zoom), (EDITOR_ID, desk.editor_window.zoom), (FILES_ID, desk.files_window.zoom),
                        (SETTINGS_ID, desk.settings_window.zoom), (MONITOR_ID, desk.monitor.zoom),
                    ] {
                        let (x, y, fw, fh) = desk.window(app + FRAME).unwrap();
                        let (_, _, cw, ch) = desk.window(app).unwrap();
                        let outer = if resizable(app) { window_frame::outer_resizable } else { window_frame::outer };
                        assert_eq!((fw, fh), outer(cw, ch), "{app} {w}x{h} {letters}");
                        let (left, top, ww, wh) = desk.work(0);
                        assert!(x >= left && y >= top && x + fw as i32 <= left + ww as i32 && y + fh as i32 <= top + wh as i32, "{app} {w}x{h} {letters}");
                        assert!(zoom <= letters && (zoom == letters || w < 1920), "{app} {w}x{h} {letters}: {zoom}");
                    }
                }
                assert_eq!(desk.term.cell(), (6, 10));
            }
            // A click and a drag count in the larger cells.
            let mut b = bufs();
            let mut screens = two((1920, 1080), None, [0; 2]);
            let mut desk = open!(1920, 1080, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_scale(100).unwrap();
            say(&mut desk, b"screens text 200\r", &mut b.screen);
            let (cols, rows) = desk.grid();
            let (x, y, w, h) = desk.window(TERMINAL_ID + FRAME).unwrap();
            let mut held = 0;
            to(&mut desk, x + w as i32 - 2, y + h as i32 - 2, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(-60, -40, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.grid(), (cols - 5, rows - 2));
            assert!(read(&mut desk, "settings.conf").ends_with(b"text=200\n"));
        }

        /// Down and Up to a setting of the open window.
        fn go(desk: &mut Desk<'_>, row: wolf_settings::Row, screen: &mut Vec<u32>) {
            for key in wolf_settings::go(&desk.settings, row).collect::<Vec<_>>() {
                press(desk, key, screen);
            }
            assert_eq!(desk.settings.selected(), row);
        }

        /// The chosen setting as it is shown.
        fn chosen_set(desk: &Desk<'_>) -> String {
            set_row(desk, desk.settings.at())
        }

        #[test]
        fn each_screen_has_a_scale_of_its_own() {
            let mut b = bufs();
            let mut screens = two((1920, 1080), Some((1280, 720)), [screen_modes::fitting(16 << 20); 2]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            say(&mut desk, b"scale 1 100\rscale 2 75\r", &mut b.screen);
            assert_eq!(desk.trying(), None, "a scale that fits needs no answer");
            assert_eq!(desk.canvas(), (1920 + 1706, 1080));
            assert!(read(&mut desk, "settings.conf").ends_with(b"scale=100\nscale2=075\n"));
            // A window moved over is shown at the other's scale.
            assert_eq!([0, 1].map(|n| desk.screen_view(n).unwrap().view.percent()), [100, 75]);
            // WolfSettings steps each alone.
            taskbar_button(&mut desk, 2, &mut b.screen);
            go(&mut desk, wolf_settings::Row::SecondScale, &mut b.screen);
            press(&mut desk, 0x4f, &mut b.screen);
            assert_eq!(desk.setup.scales, [100, 100]);
            assert!(chosen_set(&desk).contains("> Second scale     100%"), "{}", chosen_set(&desk));
        }

        #[test]
        fn wolfsettings_steps_the_screens() {
            let mut b = bufs();
            let mut screens = two((1280, 720), None, [screen_modes::fitting(16 << 20); 2]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 2, &mut b.screen);
            go(&mut desk, wolf_settings::Row::Screen, &mut b.screen);
            assert!(chosen_set(&desk).contains("> Screen size      1280x720"), "{}", chosen_set(&desk));
            press(&mut desk, 0x4f, &mut b.screen);
            assert_eq!(desk.trying(), Some((0, (1280, 800))));
            assert!(chosen_set(&desk).contains("1280x800"));
            press(&mut desk, 0x28, &mut b.screen);
            assert_eq!(desk.trying(), None);
            go(&mut desk, wolf_settings::Row::Second, &mut b.screen);
            assert!(chosen_set(&desk).contains("> Second screen    Off"));
            // Left from off is the largest it offers.
            press(&mut desk, 0x50, &mut b.screen);
            assert_eq!(desk.trying(), Some((1, (2560, 1440))));
            press(&mut desk, 0x28, &mut b.screen);
            assert!(set_row(&desk, SETTINGS_ROWS - 1).contains("Saved to WolfFS"));
            assert!(String::from_utf8(read(&mut desk, "settings.conf")).unwrap().ends_with("screen=1280x800\nscreen2=2560x1440\n"));
        }

        #[test]
        fn wolfsettings_steps_through_the_scales_and_a_kept_one_must_fit() {
            let mut b = bufs();
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_display(1920, 1080);
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 2, &mut b.screen);
            go(&mut desk, wolf_settings::Row::Scale, &mut b.screen);
            for want in [75, 100, 125, 150, 175, 200, 0, 75] {
                press(&mut desk, 0x4f, &mut b.screen);
                assert_eq!(desk.scale(), want);
            }
            assert!(chosen_set(&desk).contains("Interface scale  75%"));
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            laid_out(&mut desk, &mut b.screen, 2559, 1439);

            // The next start uses it, unless the screen has changed.
            for (screen, open, scale, canvas) in [((3840, 2160), (1280, 720), 200, (1920, 1080)), ((800, 600), (800, 600), 0, (800, 600))] {
                let mut b = bufs();
                b.wolf_files.write_file(wolf_settings::FILE, b"scale=200\n").unwrap();
                let mut desk = open!(open.0, open.1, b).unwrap();
                desk.set_display(screen.0, screen.1);
                let area = desk.start(facts(), &mut b.screen).unwrap().unwrap();
                assert_eq!((desk.scale(), area.width, area.height), (scale, canvas.0, canvas.1));
                laid_out(&mut desk, &mut b.screen, canvas.0, canvas.1);
            }
        }

        #[test]
        fn the_network_switch_rules_and_access_are_kept_and_shown() {
            #[derive(Default)]
            struct Ruled { policy: Policy, network: Option<super::super::desktop_shell::NetInfo> }
            impl Processes for Ruled {
                fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
                fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn super::super::desktop_shell::Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
                fn image(&self, name: &str) -> Option<&'static [u8]> { wolf_settings::NET_APPS.contains(&name).then_some(b"") }
                fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
                fn set_priority(&mut self, _: u64, _: super::super::desktop_shell::Priority) -> Result<(), &'static str> { Err("no") }
                fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
                fn network(&mut self, _: &mut dyn FnMut(&super::super::desktop_shell::NetConnection)) -> Option<super::super::desktop_shell::NetInfo> { self.network }
                fn net_policy(&mut self, change: &mut dyn FnMut(&mut Policy) -> bool) {
                    let mut policy = self.policy;
                    if change(&mut policy) { self.policy = policy; }
                }
            }
            let online = super::super::desktop_shell::NetInfo { link: true, address: Some([10, 0, 2, 15]), gateway: None, dns: None, address6: None, gateway6: None, dns6: None, moved: (0, 0) };
            let decided = |desk: &mut Desk<'_>| {
                let mut seen = Policy::new();
                desk.procs.as_deref_mut().unwrap().net_policy(&mut |policy| { seen = *policy; false });
                seen
            };
            let mut b = bufs();
            let mut procs = Ruled { network: Some(online), ..Ruled::default() };
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_programs(&[], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(!desk.files.exists(net_policy::FILE), "nothing decided, nothing written");
            choose_layout(&mut desk, "us");
            type_line(&mut desk, b"net rule block out any 25\r", &mut b.screen);
            type_line(&mut desk, b"net app ask serve\r", &mut b.screen);
            assert_eq!(read(&mut desk, net_policy::FILE), b"app ask serve\nrule block out any 25\n");
            taskbar_button(&mut desk, 2, &mut b.screen);
            for _ in 0..wolf_settings::above(wolf_settings::Row::Network) { press(&mut desk, DOWN_KEY, &mut b.screen); }
            press(&mut desk, 0x4f, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, 0x4f, &mut b.screen);
            let kept = b"network off\napp ask serve\napp fetch allow\nrule block out any 25\n";
            assert_eq!(read(&mut desk, net_policy::FILE), kept);
            for _ in 0..4 { press(&mut desk, DOWN_KEY, &mut b.screen); }
            let shown = (0..SETTINGS_ROWS).map(|n| set_row(&desk, n) + "\n").collect::<String>();
            for row in ["Network          Off", "  fetch          Allowed", "  ask            Serves network", "Firewall rules   1"] {
                assert!(shown.contains(row), "{row}: {shown}");
            }
            assert!(shown.contains("Saved to WolfFS: network.conf"));
            // The next start has them, and the window follows the network.
            let mut b = bufs();
            b.wolf_files.write_file(net_policy::FILE, kept).unwrap();
            let mut procs = Ruled { network: Some(online), ..Ruled::default() };
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_programs(&[], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(decided(&mut desk), Policy::load(kept));
            assert!(decided(&mut desk).off);
            // One that cannot be read keeps the network off, and is not
            // written over by a change of a detail.
            let mut b = bufs();
            b.wolf_files.write_file(net_policy::FILE, b"network on\nrule perhaps\n").unwrap();
            let mut procs = Ruled::default();
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_programs(&[], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(decided(&mut desk).off);
            choose_layout(&mut desk, "us");
            type_line(&mut desk, b"net app ask allow\r", &mut b.screen);
            assert_eq!(read(&mut desk, net_policy::FILE), b"network on\nrule perhaps\n");
            type_line(&mut desk, b"net on\r", &mut b.screen);
            assert_eq!(read(&mut desk, net_policy::FILE), b"");
            assert_eq!(decided(&mut desk), Policy::new());
        }

        #[test]
        fn wolfsettings_keeps_its_values_in_wolffs() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 2, &mut b.screen);
            assert!(set_row(&desk, SETTINGS_ROWS - 1).contains("Kept in WolfFS: settings.conf"), "{}", set_row(&desk, SETTINGS_ROWS - 1));
            assert!(!desk.files.exists(wolf_settings::FILE));
            // Each change is written at once, in one transaction.
            let before = desk.files_summary().unwrap();
            press(&mut desk, 0x4f, &mut b.screen);
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=us\nspeed=1\nvolume=100\nmuted=0\n");
            assert_eq!(desk.files_summary().unwrap().1, before.1 + 1);
            assert!(set_row(&desk, SETTINGS_ROWS - 1).contains("Saved to WolfFS: settings.conf"));
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, 0x4f, &mut b.screen);
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=us\nspeed=2\nvolume=100\nmuted=0\n");
            assert_eq!(desk.settings_saves(), 2);
            // Edited by hand in WolfEditor and saved, the file is used.
            // WolfFiles from the launcher (the pointer moves twice as far).
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..3 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.focused(), Some(FILES_ID));
            for _ in 0..3 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, KEY_E, &mut b.screen);
            assert_eq!(desk.editor_path(), "settings.conf");
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, 0x4d, &mut b.screen);
            press(&mut desk, 0x2a, &mut b.screen);
            press(&mut desk, 0x20, &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=us\nspeed=3\nvolume=100\nmuted=0\n");
            assert_eq!(desk.speed(), 3);
            assert!(set_row(&desk, 3).contains("Pointer speed    3x"));
            // Applying it wrote nothing back.
            assert_eq!(desk.settings_saves(), 2);
        }

        /// Press and let go of a key of the keyboard on the screen, and type
        /// what that makes as the session does.
        fn tap(desk: &mut Desk<'_>, usage: u16, screen: &mut Vec<u32>) {
            let (x, y, w, h) = desk.window(BOARD_ID).unwrap();
            let key = screen_keys::keys(w, h).find(|key| key.usage == usage).unwrap();
            click(desk, x + key.x + key.width as i32 / 2, y + key.y + key.height as i32 / 2, screen);
            while let Some((usage, down)) = desk.take_typed() {
                desk.board_key(usage, down, facts, screen).unwrap();
            }
        }

        #[test]
        fn the_keyboard_on_the_screen_types_and_makes_room_for_itself() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [0; 2]);
            let mut desk = open!(1024, 768, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_scale(100).unwrap();
            let shown = |desk: &Desk<'_>| desk.desktop.shown().any(|(id, ..)| id == BOARD_ID);
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            let full = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert!(!shown(&desk));
            say(&mut desk, b"access board on\r", &mut b.screen);
            assert!(shown(&desk));
            let (_, by, bw, bh) = desk.window(BOARD_ID).unwrap();
            assert_eq!((by + bh as i32, bw), (768 - taskbar::HEIGHT as i32, 1024));
            // A maximised window ends above it, and no window is on top of it.
            let (_, y, _, h) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert!(y + h as i32 <= by && h < full.3, "{y} {h} {by}");
            assert_eq!(desk.order().skip_while(|&id| id != BOARD_ID).collect::<Vec<_>>(), [BOARD_ID, TASKBAR_ID]);

            // It types into the window that has the keyboard, which keeps it.
            let line = |desk: &Desk<'_>| latin5(&desk.term.terminal().row_text(desk.term.terminal().cursor().0));
            for usage in [usage(b'a'), SHIFT, usage(b'b'), usage(b'c'), CAPS_LOCK, usage(b'd'), CAPS_LOCK, usage(b'e')] {
                tap(&mut desk, usage, &mut b.screen);
            }
            assert_eq!((desk.focused(), line(&desk).ends_with("$ aBcDe")), (Some(TERMINAL_ID), true), "{}", line(&desk));
            // Its keys show what they type now: Shift changes the picture and
            // a letter changes it back.
            let picture = |b: &[u32]| b[by as usize * 1024..(by as usize + bh as usize) * 1024].to_vec();
            let plain = picture(&b.screen);
            tap(&mut desk, SHIFT, &mut b.screen);
            assert_ne!(picture(&b.screen), plain);
            tap(&mut desk, usage(b'a'), &mut b.screen);
            // The pointer went to another key and back, and is not drawn.
            assert_eq!(picture(&b.screen), plain);
            // Backspace, and Enter runs what is there.
            for usage in core::iter::repeat_n(0x2a, 6).chain(b"mem".map(usage)) {
                tap(&mut desk, usage, &mut b.screen);
            }
            assert!(line(&desk).ends_with("$ mem"), "{}", line(&desk));
            // Slow and bounce keys are for real ones.
            let ease = desk.setup.ease;
            desk.change_setup(Setup { ease: Ease { slow: 900, bounce: 900, ..ease }, ..desk.setup }).unwrap();
            for usage in [SHIFT, usage(b'a'), usage(b'a'), 0x2a, 0x2a] {
                tap(&mut desk, usage, &mut b.screen);
            }
            assert!(line(&desk).ends_with("$ mem"), "{}", line(&desk));
            for usage in [SHIFT, usage(b'l'), usage(b'l')] {
                tap(&mut desk, usage, &mut b.screen);
            }
            assert!(line(&desk).ends_with("$ memLl"), "{}", line(&desk));
            desk.change_setup(Setup { ease, ..desk.setup }).unwrap();
            // Caps Lock is one for all windows.
            press(&mut desk, CAPS_LOCK, &mut b.screen);
            assert!(desk.caps && desk.files_window.keymap().caps_lock() && desk.term.keymap().caps_lock() && desk.program_keys.caps_lock());
            press(&mut desk, CAPS_LOCK, &mut b.screen);
            assert!(!desk.files_window.keymap().caps_lock() && !desk.term.keymap().caps_lock());

            // Hidden, it holds nothing and what it covered is given back.
            tap(&mut desk, SHIFT, &mut b.screen);
            tap(&mut desk, screen_keys::HIDE, &mut b.screen);
            assert!(!shown(&desk) && !desk.shift);
            assert_eq!(desk.window(TERMINAL_ID + FRAME), Some(full));
        }

        #[test]
        fn a_finger_where_text_is_written_brings_the_keyboard_and_a_real_one_sends_it_away() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [0; 2]);
            let mut desk = open!(1024, 768, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let shown = |desk: &Desk<'_>| desk.desktop.shown().any(|(id, ..)| id == BOARD_ID);
            let mut finger = |desk: &mut Desk<'_>, id: u32, now: u64| {
                desk.tell_ticks(now);
                desk.focus_app(id).unwrap();
                let (x, y, w, h) = desk.window(id).unwrap();
                click(desk, x + w as i32 / 2, y + h as i32 / 2, &mut b.screen);
                desk.finger(&mut b.screen).unwrap();
            };
            finger(&mut desk, MONITOR_ID, 1);
            assert!(!shown(&desk), "nothing is written there");
            finger(&mut desk, TERMINAL_ID, 2);
            assert!(shown(&desk));
            assert_eq!(desk.setup.ease.board, screen_keys::Show::Auto, "nothing is kept of it");
            desk.tell_ticks(100);
            desk.real_key().unwrap();
            assert!(!shown(&desk));
            finger(&mut desk, TERMINAL_ID, 200);
            assert!(!shown(&desk), "the keyboard was used just now");
            finger(&mut desk, TERMINAL_ID, 100_000);
            assert!(shown(&desk));
            let ease = Ease { board: screen_keys::Show::Off, ..desk.setup.ease };
            desk.change_setup(Setup { ease, ..desk.setup }).unwrap();
            finger(&mut desk, TERMINAL_ID, 200_000);
            assert!(!shown(&desk));
        }

        #[test]
        fn the_keyboard_on_the_screen_fits_every_screen_layout_and_scale() {
            for (w, h) in [(640, 480), (800, 600), (1280, 720), (720, 1280), (1920, 1080)] {
                let mut b = bufs();
                let mut screens = two((w, h), None, [0; 2]);
                let mut desk = open!(w as u32, h as u32, b).unwrap();
                desk.set_screens(&mut screens);
                desk.start(facts(), &mut b.screen).unwrap();
                let ease = Ease { board: screen_keys::Show::On, reader: true, ..Ease::PLAIN };
                desk.change_setup(Setup { ease, ..desk.setup }).unwrap();
                desk.compose(&mut b.screen).unwrap();
                let find = |id| desk.desktop.shown().find(|window| window.0 == id).unwrap();
                let ((_, _, cy, _, ch), (_, _, by, bw, bh)) = (find(CAPTION_ID), find(BOARD_ID));
                assert_eq!((cy + ch as i32, bw), (by, desk.width));
                assert_eq!(by + bh as i32, (desk.height - taskbar::HEIGHT) as i32);
                let (_, _, _, room) = desk.work(desk.main);
                assert!(room >= 120, "{w}x{h}: {room}");
                for layout in (0..KeyLayout::COUNT).map(KeyLayout::at) {
                    desk.set_layout(layout).unwrap();
                    desk.after().unwrap();
                    desk.compose(&mut b.screen).unwrap();
                }
            }
        }

        #[test]
        fn the_light_theme_is_light_everywhere_readable_and_kept() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [0; 2]);
            let mut desk = open!(1024, 768, b).unwrap();
            desk.set_screens(&mut screens);
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_scale(100).unwrap();
            desk.launch(FILES_ID).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            say(&mut desk, b"access theme light\r", &mut b.screen);
            let luminous = |colour: u32| wolfos_model::ease::contrast(colour, 0xff00_0000) > 100;
            let light = |screen: &[u32]| screen[..1024 * 768].iter().filter(|&&colour| luminous(colour)).count();
            assert!(light(&b.screen) > 1024 * 768 * 9 / 10, "{}", light(&b.screen));
            // What is written in the terminal, the prompt's colours too.
            let (x, y, w, h) = desk.window(TERMINAL_ID).unwrap();
            let paper = Theme::Light.tokens().sunk;
            let mut seen = std::collections::BTreeSet::new();
            // Its last rows are where the frame's corners are.
            for row in y as usize..y as usize + h as usize - 6 {
                seen.extend(&b.screen[row * 1024 + x as usize..][..w as usize]);
            }
            assert!(seen.len() > 3 && seen.contains(&paper), "{seen:x?}");
            assert!(seen.iter().all(|&colour| colour == paper || wolfos_model::ease::contrast(colour, paper) >= 45), "{seen:x?}");
            assert!(String::from_utf8(read(&mut desk, "settings.conf")).unwrap().contains("theme=light\n"));
            // The menu and the task view are light too, and high contrast
            // goes before it.
            task_view(&mut desk, &mut b.screen);
            assert!(light(&b.screen) > 1024 * 768 * 9 / 10);
            press(&mut desk, ESCAPE, &mut b.screen);
            say(&mut desk, b"access contrast on\r", &mut b.screen);
            assert!(light(&b.screen) < 1024 * 768 / 5);
            say(&mut desk, b"access contrast off\r", &mut b.screen);
            assert!(light(&b.screen) > 1024 * 768 * 9 / 10);
            say(&mut desk, b"access theme dark\r", &mut b.screen);
            assert!(b.screen[..1024 * 768].contains(&BACKGROUND) && light(&b.screen) < 1024 * 768 / 5);
        }

        #[test]
        fn sticky_keys_high_contrast_and_the_pointer_size_are_applied_shown_and_kept() {
            let mut b = bufs();
            let mut screens = two((1024, 768), None, [0; 2]);
            let mut desk = open!(1024, 768, b).unwrap();
            desk.set_screens(&mut screens);
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_scale(100).unwrap();
            say(&mut desk, b"access sticky on\r", &mut b.screen);
            // Shift, let go, is with the next letter and no other.
            press(&mut desk, SHIFT, &mut b.screen);
            let status = |desk: &Desk<'_>| latin5(&desk.status().row_text(0));
            assert!(status(&desk).contains(" [Shift]"), "{}", status(&desk));
            say(&mut desk, b"ab", &mut b.screen);
            assert!(!status(&desk).contains("Shift"), "{}", status(&desk));
            let (row, _) = desk.term.terminal().cursor();
            let line = |desk: &Desk<'_>| latin5(&desk.term.terminal().row_text(row));
            assert!(line(&desk).ends_with("Ab"), "{}", line(&desk));
            // Twice it stays.
            press(&mut desk, SHIFT, &mut b.screen);
            press(&mut desk, SHIFT, &mut b.screen);
            assert!(status(&desk).contains(" [Shift locked]"), "{}", status(&desk));
            say(&mut desk, b"ab", &mut b.screen);
            press(&mut desk, SHIFT, &mut b.screen);
            say(&mut desk, b"c", &mut b.screen);
            assert!(line(&desk).ends_with("AbABc"), "{}", line(&desk));
            // Ctrl and C one after the other, then Alt and Tab.
            press(&mut desk, 0xe0, &mut b.screen);
            say(&mut desk, b"c", &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            press(&mut desk, 0xe2, &mut b.screen);
            press(&mut desk, 0x2b, &mut b.screen);
            assert_ne!(desk.focused(), Some(TERMINAL_ID));
            desk.focus_app(TERMINAL_ID).unwrap();

            // Every text on the screen is far from its background, and the
            // desktop behind is black.
            assert!(b.screen[..1024 * 768].contains(&BACKGROUND));
            say(&mut desk, b"access contrast on\r", &mut b.screen);
            assert!(!b.screen[..1024 * 768].contains(&BACKGROUND));
            let (x, y, w, h) = desk.window(TERMINAL_ID).unwrap();
            let mut seen = std::collections::BTreeSet::new();
            for row in y as usize..y as usize + h as usize {
                seen.extend(&b.screen[row * 1024 + x as usize..][..w as usize]);
            }
            // The prompt's green and blue are still colours.
            assert!(seen.len() > 3, "{seen:x?}");
            assert!(seen.iter().all(|&colour| colour == 0xff00_0000 || wolfos_model::ease::contrast(colour, 0xff00_0000) >= 70), "{seen:x?}");

            say(&mut desk, b"access pointer 200\r", &mut b.screen);
            assert_eq!(desk.looks().0.0, 200);
            assert_eq!(desk.trying(), None, "none of these needs an answer");
            assert!(String::from_utf8(read(&mut desk, "settings.conf")).unwrap().ends_with("contrast=1\nsticky=1\neffects=0\npointer=200\n"));
            say(&mut desk, b"access sticky off\r", &mut b.screen);
            press(&mut desk, SHIFT, &mut b.screen);
            say(&mut desk, b"a", &mut b.screen);
            let (row, _) = desk.term.terminal().cursor();
            assert!(latin5(&desk.term.terminal().row_text(row)).ends_with("$ a"));
        }

        #[test]
        fn wolfsettings_audio_preferences_are_applied_and_persisted_without_a_device() {
            let mut b = bufs();
            b.wolf_files.write_file(wolf_settings::FILE, b"volume=40\nmuted=1\n").unwrap();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.audio_controls().volume(), 40);
            assert!(desk.audio_controls().muted());
            taskbar_button(&mut desk, 2, &mut b.screen);
            go(&mut desk, wolf_settings::Row::Volume, &mut b.screen);
            assert!(chosen_set(&desk).contains("Output volume    40%"));
            let row = desk.settings.at();
            assert!(set_row(&desk, row + 1).contains("Output mute      On"));
            assert!(set_row(&desk, row + 2).contains("Sound device     None"));
            assert!(set_row(&desk, wolf_settings::HELP).contains("No sound device WolfOS has a driver for"));
            press(&mut desk, 0x4f, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, 0x4f, &mut b.screen);
            assert_eq!(desk.audio_controls().volume(), 45);
            assert!(!desk.audio_controls().muted());
            let saved = read(&mut desk, "settings.conf");
            assert_eq!(wolf_settings::load(&saved).volume, Some(45));
            assert_eq!(wolf_settings::load(&saved).muted, Some(false));
            // Restart with the bytes persisted by WolfSettings.
            let mut next = bufs();
            next.wolf_files.write_file(wolf_settings::FILE, &saved).unwrap();
            let mut boot = open!(800, 600, next).unwrap();
            boot.start(facts(), &mut next.screen).unwrap();
            assert_eq!(boot.audio_controls(), desk.audio_controls());
        }

        #[test]
        fn print_screen_asks_for_a_picture_whatever_has_the_focus() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let asked = |outcome: Outcome| (outcome.ran, outcome.action);
            let mut key = |desk: &mut Desk<'_>, down| asked(desk.key(PRINT_SCREEN, down, facts, &mut b.screen).unwrap());
            let all = (Some("screenshot"), Action::Screenshot(Shot::png(What::All)));
            assert_eq!(key(&mut desk, true), all);
            assert_eq!(key(&mut desk, false), (None, Action::None));
            // A program's window doesn't hear the key.
            let window = desk.program_create(6, 100, 80, b"One").unwrap();
            desk.program_event(6, window).unwrap();
            assert_eq!(key(&mut desk, true), all);
            assert_eq!(desk.program_event(6, window), Ok(None));
            for (modifier, what) in [(LEFT_ALT, What::Window), (RIGHT_SHIFT, What::Screen(None))] {
                desk.key(modifier, true, facts, &mut b.screen).unwrap();
                let outcome = desk.key(PRINT_SCREEN, true, facts, &mut b.screen).unwrap();
                assert_eq!(outcome.action, Action::Screenshot(Shot::png(what)));
                desk.key(modifier, false, facts, &mut b.screen).unwrap();
            }
        }

        #[test]
        fn a_picture_has_the_pixels_of_what_it_shows() {
            let mut b = bufs();
            let mut screens = two((1920, 1080), None, [0; 2]);
            let mut desk = open!(1920, 1080, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let size = |(_, area): (Map, PixelArea)| (area.width, area.height);
            for percent in [100, 150, 200] {
                desk.set_scale(percent).unwrap();
                for what in [What::All, What::Screen(None), What::Screen(Some(0))] {
                    assert_eq!(desk.picture_of(what).map(size), Ok((1920, 1080)), "{percent} {what:?}");
                }
                let (map, area) = desk.picture_of(What::Window).unwrap();
                let (x, y, width, height) = desk.window(desk.focused().unwrap()).unwrap();
                assert_eq!(Some(area), map.area(x, y, width, height));
                assert!(area.width.abs_diff(width * u32::from(percent) / 100) <= 1, "{area:?}");
            }
            assert_eq!(desk.picture_of(What::Screen(Some(1))).map(size), Err("no such screen"));

            // Two screens, the second at twice the scale: each has its own
            // pixels, and together they are shown at the finer one's scale.
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((1920, 1080)), [0; 2]);
            let mut desk = open!(1280, 720, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            say(&mut desk, b"scale 1 100\r", &mut b.screen);
            say(&mut desk, b"scale 2 200\r", &mut b.screen);
            assert_eq!(desk.canvas(), (1280 + 960, 720));
            let shot = |desk: &Desk<'_>, what| desk.picture_of(what).map(size);
            assert_eq!(shot(&desk, What::Screen(Some(0))), Ok((1280, 720)));
            assert_eq!(shot(&desk, What::Screen(Some(1))), Ok((1920, 1080)));
            assert_eq!(shot(&desk, What::Screen(None)), Ok((1280, 720)), "the pointer's");
            assert_eq!(shot(&desk, What::All), Ok((2 * 2240, 2 * 720)));
        }

        #[test]
        fn wolffiles_shows_a_picture_with_the_program_for_it() {
            let mut b = bufs();
            b.wolf_files.write_file("a.bmp", b"BM").unwrap();
            let started = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            struct Viewer(std::rc::Rc<std::cell::RefCell<Vec<(String, Vec<u8>)>>>);
            impl Processes for Viewer {
                fn spawn(&mut self, name: &str, args: &[u8]) -> Result<u64, &'static str> {
                    self.0.borrow_mut().push((name.into(), args.to_vec()));
                    if self.0.borrow().len() == 1 { Ok(5) } else { Err("no process slot is free") }
                }
                fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn super::super::desktop_shell::Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
                fn image(&self, _: &str) -> Option<&'static [u8]> { None }
                fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
                fn set_priority(&mut self, _: u64, _: super::super::desktop_shell::Priority) -> Result<(), &'static str> { Err("no") }
                fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            }
            let mut procs = Viewer(started.clone());
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_programs(PROGS, &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            desk.show(FILES_ID).unwrap();
            // The folders come first; its name starts before every other file's.
            while desk.files.shown_path(&mut [0; wolf_files::PATH_BYTES]) != Some("a.bmp") {
                press(&mut desk, 0x51, &mut b.screen);
            }
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!(*started.borrow(), [("view".into(), b"/a.bmp\0".to_vec())]);
            assert!(desk.notice.as_ref().is_some_and(|(line, _)| line.bytes.starts_with(b"[5] view started")));
            press(&mut desk, ENTER, &mut b.screen);
            assert!(desk.notice.as_ref().is_some_and(|(line, _)| line.bytes.starts_with(b"view: no process slot is free")));
        }

        #[test]
        fn the_launcher_finds_and_starts_a_program_by_its_name() {
            let mut b = bufs();
            b.wolf_files.make_folder("apps").unwrap();
            b.wolf_files.write_file("apps/viewer2.elf", b"ELF").unwrap();
            b.wolf_files.write_file("apps/view.txt", b"no program").unwrap();
            let mut folder = String::new();
            for part in launcher::LINUX.split('/') {
                folder += part;
                b.wolf_files.make_folder(&folder).unwrap();
                folder += "/";
            }
            b.wolf_files.write_file(&(folder + "Poem Reader"), b"poem\n--read").unwrap();
            let started = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            struct Starter(std::rc::Rc<std::cell::RefCell<Vec<String>>>);
            impl Processes for Starter {
                fn spawn(&mut self, name: &str, args: &[u8]) -> Result<u64, &'static str> {
                    self.0.borrow_mut().push(name.to_string() + core::str::from_utf8(args).unwrap());
                    Ok(5)
                }
                fn spawn_file(&mut self, name: &str, path: &str, volume: &mut dyn super::super::desktop_shell::Volume, _: &[u8]) -> Result<u64, &'static str> {
                    let mut held = [0; 8];
                    assert_eq!(volume.read(path, &mut held).map_err(|_| "read")?, 3);
                    self.0.borrow_mut().push(format!("{name} {path}"));
                    Err("no process slot is free")
                }
                fn image(&self, _: &str) -> Option<&'static [u8]> { None }
                fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
                fn set_priority(&mut self, _: u64, _: super::super::desktop_shell::Priority) -> Result<(), &'static str> { Err("no") }
                fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            }
            let mut procs = Starter(started.clone());
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_programs(&[("hello", "greets"), ("view", "shows")], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            desk.close(TERMINAL_ID).unwrap();
            desk.after().unwrap();
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert!(launcher_row(&desk, 0).starts_with("   Wolf type to find"));
            press_all(&mut desk, &letters("view"), &mut b.screen);
            assert!(launcher_row(&desk, 0).starts_with(" > view"), "{}", launcher_row(&desk, 0));
            assert!(launcher_row(&desk, 1).ends_with(">   view") && launcher_row(&desk, 2).contains("viewer2") && launcher_row(&desk, 3).contains("view.txt") && launcher_row(&desk, 4).trim().is_empty(), "{:?}", [1, 2, 3].map(|n| launcher_row(&desk, n)));
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!((desk.launcher_open(), desk.focused()), (false, Some(TERMINAL_ID)));
            assert!(desk.notice.as_ref().is_some_and(|(line, _)| line.bytes.starts_with(b"[5] view started")));
            press(&mut desk, LEFT_GUI, &mut b.screen);
            press_all(&mut desk, &letters("view"), &mut b.screen);
            press(&mut desk, 0x51, &mut b.screen);
            press(&mut desk, ENTER, &mut b.screen);
            assert!(desk.notice.as_ref().is_some_and(|(line, _)| line.bytes.starts_with(b"viewer2: no process slot is free")));
            // WolfLinux says itself what is behind a name of its programs.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            press_all(&mut desk, &letters("poem"), &mut b.screen);
            assert!(launcher_row(&desk, 1).ends_with(">   Poem Reader"), "{}", launcher_row(&desk, 1));
            press(&mut desk, ENTER, &mut b.screen);
            assert!(desk.notice.as_ref().is_some_and(|(line, _)| line.bytes.starts_with(b"[5] Poem Reader started")));
            assert_eq!(*started.borrow(), ["view", "viewer2 apps/viewer2.elf", "linux--menu\0Poem Reader\0"]);
            // Escape takes back what was typed, then closes.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            press_all(&mut desk, &letters("zz"), &mut b.screen);
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.launcher_open() && launcher_row(&desk, 1).contains("WolfTerminal"));
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(!desk.launcher_open());
        }

        #[test]
        fn the_desktop_starts_with_the_settings_wolffs_holds() {
            let mut b = bufs();
            b.wolf_files.write_file(wolf_settings::FILE, b"layout=us\nspeed=3\n").unwrap();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!((desk.layout(), desk.speed()), (KeyLayout::Us, 3));
            assert_eq!(desk.settings_saves(), 0);
            // A file it can't read changes nothing.
            let mut b = bufs();
            b.wolf_files.write_file(wolf_settings::FILE, b"layout=qwertz\nspeed=7\n").unwrap();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!((desk.layout(), desk.speed()), (KeyLayout::TurkishQ, 1));
        }

        /// The words file the ISO brings behind the fonts.
        static WORDS: &[u8] = include_bytes!("../../boot/wolf-words.bin");

        fn press_all(desk: &mut Desk<'_>, usages: &[u16], screen: &mut dyn Output) {
            for &usage in usages {
                press(desk, usage, screen);
            }
        }

        fn letters(text: &str) -> Vec<u16> {
            text.bytes().map(usage).collect()
        }

        fn choose_layout(desk: &mut Desk<'_>, code: &str) {
            desk.set_layout(KeyLayout::find(code.as_bytes()).unwrap()).unwrap();
        }

        /// A row's characters, whatever their script.
        fn written<const C: usize, const R: usize, const N: usize>(term: &super::super::terminal::Terminal<C, R, N>, row: usize) -> String {
            let text: String = (0..C).map(|col| term.cell(row, col).ch()).filter(|&ch| ch != super::super::terminal::WIDE_TAIL).collect();
            text.trim_end().into()
        }

        fn input_row(desk: &Desk<'_>, row: usize) -> String {
            written(desk.input.window.terminal(), row)
        }

        #[test]
        fn chinese_japanese_and_korean_are_written_in_the_terminal() {
            let mut b = bufs();
            let mut desk = open!(1280, 720, b).unwrap();
            desk.input.words = Words::find(WORDS).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // Pinyin: the letters stay in the method's window, by the cursor.
            choose_layout(&mut desk, "zh");
            press_all(&mut desk, &letters("nihao"), &mut b.screen);
            assert_eq!(written(desk.terminal(), 1), "wolf:~$");
            let shown = |desk: &Desk<'_>| desk.desktop.shown().find(|&(id, ..)| id == INPUT_ID);
            let (_, x, y, w, h) = shown(&desk).unwrap();
            assert!(x >= 0 && y > BELOW_STATUS as i32 && x + w as i32 <= 1280 && y + h as i32 <= 720);
            assert!(input_row(&desk, 0).contains("nihao"), "{}", input_row(&desk, 0));
            assert!(input_row(&desk, 1).contains("你好"), "{}", input_row(&desk, 1));
            // Space takes the first choice; then the window goes away.
            press(&mut desk, SPACE, &mut b.screen);
            assert_eq!(written(desk.terminal(), 1), "wolf:~$ 你好");
            assert_eq!(shown(&desk), None);
            // The second choice, with the pointer; the terminal keeps the focus.
            press_all(&mut desk, &letters("ma"), &mut b.screen);
            let (_, x, y, ..) = shown(&desk).unwrap();
            let second = input_row(&desk, 2);
            let line = desk.input.window.cell().1 as i32;
            click(&mut desk, x + 20, y + INPUT_MARGIN + 2 * line + 4, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            let chosen: String = second.chars().filter(|ch| !ch.is_ascii()).collect();
            assert_eq!(written(desk.terminal(), 1), format!("wolf:~$ 你好{chosen}"));
            // Hangul stands in the method's window until its syllable is done.
            choose_layout(&mut desk, "ko");
            press_all(&mut desk, &letters("gksrmf"), &mut b.screen);
            press(&mut desk, SPACE, &mut b.screen);
            assert_eq!(written(desk.terminal(), 1), format!("wolf:~$ 你好{chosen}한글"));
            choose_layout(&mut desk, "ja");
            press_all(&mut desk, &letters("nihongo"), &mut b.screen);
            assert!(input_row(&desk, 0).contains("にほんご"), "{}", input_row(&desk, 0));
            press(&mut desk, SPACE, &mut b.screen);
            press(&mut desk, ENTER, &mut b.screen);
            assert!(written(desk.terminal(), 1).ends_with("日本語"), "{}", written(desk.terminal(), 1));
            // Without a layout that has a method, nothing is held back.
            choose_layout(&mut desk, "ru");
            press_all(&mut desk, &letters("ghbdtn"), &mut b.screen);
            assert!(written(desk.terminal(), 1).ends_with("привет"), "{}", written(desk.terminal(), 1));
            assert_eq!(shown(&desk), None);
        }

        #[test]
        fn text_being_written_stays_with_its_window() {
            let mut b = bufs();
            let mut desk = open!(1280, 720, b).unwrap();
            desk.input.words = Words::find(WORDS).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            choose_layout(&mut desk, "ko");
            // WolfFiles' list takes no text: its keys are its own.
            desk.show(FILES_ID).unwrap();
            press(&mut desk, usage(b'g'), &mut b.screen);
            assert!(!desk.input.method.writing());
            desk.show(TERMINAL_ID).unwrap();
            press_all(&mut desk, &letters("gk"), &mut b.screen);
            assert!(desk.input.method.writing());
            // Another window comes to the front: the syllable goes where it was written.
            desk.show(EDITOR_ID).unwrap();
            desk.after().unwrap();
            assert!(!desk.input.method.writing());
            assert_eq!(written(desk.terminal(), 1), "wolf:~$ 하");
            press_all(&mut desk, &letters("sk"), &mut b.screen);
            press(&mut desk, SPACE, &mut b.screen);
            assert!((0..EDITOR_ROWS).any(|row| written(desk.editor_window.terminal(), row).contains('나')));
            assert_eq!(written(desk.terminal(), 1), "wolf:~$ 하");
        }

        #[test]
        fn left_gui_and_space_change_between_two_layouts() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let swap = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                desk.key(MOVE_KEY as u16, true, facts, screen).unwrap();
                press(desk, SPACE, screen);
                desk.key(MOVE_KEY as u16, false, facts, screen).unwrap();
            };
            swap(&mut desk, &mut b.screen);
            assert_eq!((desk.layout(), desk.other), (KeyLayout::Us, KeyLayout::TurkishQ));
            assert!(!desk.launcher_open());
            // The shell's `layout` leaves the way back.
            type_line(&mut desk, b"layout gr\r", &mut b.screen);
            assert_eq!((desk.layout().code(), desk.other), ("gr", KeyLayout::Us));
            swap(&mut desk, &mut b.screen);
            assert_eq!((desk.layout(), desk.other.code()), (KeyLayout::Us, "gr"));
            // Both are there after a restart.
            let kept = read(&mut desk, wolf_settings::FILE);
            let mut b = bufs();
            b.wolf_files.write_file(wolf_settings::FILE, &kept).unwrap();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!((desk.layout(), desk.other.code()), (KeyLayout::Us, "gr"));
        }

        #[test]
        fn wolfsettings_steps_through_the_layouts_and_german_types_qwertz() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 2, &mut b.screen);
            // Right: Turkish Q, US, German and all the others, and round
            // again; Left goes back.
            let mut seen = Vec::new();
            for _ in 0..KeyLayout::COUNT {
                press(&mut desk, 0x4f, &mut b.screen);
                seen.push(desk.layout());
            }
            assert_eq!(seen[..2], [KeyLayout::Us, KeyLayout::German]);
            assert_eq!(seen.last(), Some(&KeyLayout::TurkishQ));
            for _ in 0..KeyLayout::COUNT - 2 {
                press(&mut desk, 0x50, &mut b.screen);
            }
            assert_eq!(desk.layout(), KeyLayout::German);
            assert!(set_row(&desk, 2).contains("Keyboard layout  German"));
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=de\nspeed=1\nvolume=100\nmuted=0\n");
            let status = latin5(&desk.status().row_text(0));
            assert!(status.contains("layout de"), "{status}");
            // The terminal types QWERTZ: Y's key gives z, and the dead
            // acute composes.
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            press(&mut desk, 0x1c, &mut b.screen);
            press(&mut desk, 0x2e, &mut b.screen);
            press(&mut desk, usage(b'e'), &mut b.screen);
            press(&mut desk, 0x33, &mut b.screen);
            assert_eq!(row(&desk, 1), "wolf:~$ zéö");
            // `layout tr` in the terminal switches back and is kept too.
            for _ in 0..3 {
                press(&mut desk, 0x2a, &mut b.screen);
            }
            // On QWERTZ the y of `layout` is Z's key.
            type_line(&mut desk, b"la", &mut b.screen);
            press(&mut desk, 0x1d, &mut b.screen);
            type_line(&mut desk, b"out tr\r", &mut b.screen);
            assert_eq!(desk.layout(), KeyLayout::TurkishQ);
            assert_eq!(read(&mut desk, "settings.conf"), b"layout=tr-q\nspeed=1\nvolume=100\nmuted=0\nother=de\n");
        }

        const MAXIMIZE: i32 = CLOSE + 22;
        const TERMINAL_MINIMIZE: i32 = CLOSE + 44;

        /// Press on WolfTerminal's grip strip and drag by (`dx`, `dy`).
        fn grip_drag(desk: &mut Desk<'_>, steps: &[(i32, i32)], screen: &mut dyn Output) {
            let (fx, fy, fw, fh) = desk.window(TERMINAL_ID + FRAME).unwrap();
            let mut held = 0;
            to(desk, fx + fw as i32 - 3, fy + fh as i32 - 2, &mut held, screen);
            desk.pointer(0, 0, 1, &mut held, screen).unwrap();
            for &(dx, dy) in steps {
                desk.pointer(dx, dy, 1, &mut held, screen).unwrap();
            }
            desk.pointer(0, 0, 0, &mut held, screen).unwrap();
        }

        /// Frame and content stay together and sized for the grid.
        fn assert_terminal_framed(desk: &Desk<'_>) {
            let (cols, rows) = desk.grid();
            let (cx, cy, cw, ch) = desk.window(TERMINAL_ID).unwrap();
            let (fx, fy, fw, fh) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert_eq!((cw, ch), ((cols * CELL_W) as u32, (rows * CELL_H) as u32));
            assert_eq!((fx + OFFSET.0, fy + OFFSET.1), (cx, cy));
            assert_eq!(window_frame::outer_resizable(cw, ch), (fw, fh));
            assert_eq!(desk.terminal().size(), (cols, rows));
        }

        #[test]
        fn the_desk_fits_comfortably_on_the_kernel_stack() {
            // The session keeps the desk on the 256 KiB boot stack.
            // WolfTerminal's window, tens of KiB at the largest grid, lives
            // in the caller's static instead (`Buffers::terminal_window`).
            let size = core::mem::size_of::<Desk<'static>>();
            assert!(core::mem::size_of::<Term>() > 24 * 1024);
            assert!(size <= 16 * 1024, "{size}");
        }

        #[test]
        fn maximise_fills_the_work_area_and_puts_the_terminal_back() {
            assert_eq!((MAX_COLS, MAX_ROWS), (1706, 565));
            for (w, h, fit) in [(800, 600, (133, 49)), (640, 480, (106, 37)), (1280, 720, (213, 61)), (1920, 1080, (319, 97)), (MAX_WIDTH, MAX_HEIGHT, (MAX_COLS, MAX_ROWS))] {
                let mut b = bufs();
                let mut desk = open!(w, h, b).unwrap();
                desk.start(facts(), &mut b.screen).unwrap();
                let before = desk.window(TERMINAL_ID + FRAME).unwrap();
                // Larger canvases open it larger.
                let first = match w { MAX_WIDTH => (132, 50), 1920 => (132, 40), 640 => (COLS, 37), _ => (COLS, ROWS) };
                assert_eq!((desk.grid(), desk.maximized()), (first, false));
                frame_button(&mut desk, TERMINAL_ID, MAXIMIZE, &mut b.screen);
                assert_eq!((desk.grid(), desk.maximized()), (fit, true));
                assert_terminal_framed(&desk);
                let (fx, fy, fw, fh) = desk.window(TERMINAL_ID + FRAME).unwrap();
                assert_eq!((fx, fy), (0, BELOW_STATUS as i32));
                assert!(fw <= w && fy as u32 + fh <= h - taskbar::HEIGHT, "{fw}x{fh}");
                assert_eq!(desk.focused(), Some(TERMINAL_ID));
                // The whole bigger window is on screen, drawn and in use.
                let (cx, cy, cw, ch) = desk.window(TERMINAL_ID).unwrap();
                let corner = (cy as u32 + ch - 4) * w + cx as u32 + cw - 4;
                assert_eq!(b.screen[corner as usize], Theme::Dark.tokens().sunk);
                for _ in 0..fit.1 {
                    type_line(&mut desk, b"\r", &mut b.screen);
                }
                assert_eq!(row(&desk, fit.1 - 1), "wolf:~$");
                // The taskbar stays on top of it.
                assert_eq!(desk.order().last(), Some(TASKBAR_ID));
                // Pressed again, it goes back where and as large as it was.
                frame_button(&mut desk, TERMINAL_ID, MAXIMIZE, &mut b.screen);
                assert_eq!((desk.grid(), desk.maximized()), (first, false));
                assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap(), before);
                assert_terminal_framed(&desk);
                assert_eq!(row(&desk, first.1 - 1), "wolf:~$");
                // Its minimise button sits left of maximise.
                frame_button(&mut desk, TERMINAL_ID, TERMINAL_MINIMIZE, &mut b.screen);
                assert_eq!(desk.state(TERMINAL_ID), State::Minimized);
            }
        }

        #[test]
        fn the_grip_resizes_in_whole_cells_within_the_screen() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            let (fx, fy, _, _) = desk.window(TERMINAL_ID + FRAME).unwrap();
            // 120 pixels narrower is 20 columns; 55 shorter is 6 rows (5.5).
            grip_drag(&mut desk, &[(-60, -30), (-60, -25)], &mut b.screen);
            assert_eq!(desk.grid(), (80, 34));
            assert_terminal_framed(&desk);
            assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap().0, fx);
            assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap().1, fy);
            // Where the terminal no longer reaches shows the desktop.
            let (cx, cy, _, _) = desk.window(TERMINAL_ID).unwrap();
            let gone = ((cy + 395) as u32 * 800 + (cx + 590) as u32) as usize;
            assert_eq!(b.screen[gone], BACKGROUND);
            // The shell keeps working in the new grid: at 30 columns a
            // line of 40 wraps after its 22nd letter.
            grip_drag(&mut desk, &[(-300, 0)], &mut b.screen);
            assert_eq!(desk.grid(), (30, 34));
            type_line(&mut desk, &[b'a'; 40], &mut b.screen);
            let prompt = (0..34).map(|r| row(&desk, r)).position(|r| r.starts_with("wolf:~$ aaa")).unwrap();
            assert_eq!(row(&desk, prompt), format!("wolf:~$ {}", "a".repeat(22)));
            assert_eq!(row(&desk, prompt + 1), "a".repeat(18));
            // Never smaller than the smallest grid, never larger than fits.
            grip_drag(&mut desk, &[(-700, -500)], &mut b.screen);
            assert_eq!(desk.grid(), (MIN_COLS, MIN_ROWS));
            grip_drag(&mut desk, &[(900, 900)], &mut b.screen);
            let (cols, rows) = desk.grid();
            assert!(cols <= MAX_COLS && rows <= MAX_ROWS);
            assert_terminal_framed(&desk);
            // After the release, motion resizes nothing.
            let grid = desk.grid();
            let mut held = 0;
            desk.pointer(-40, -40, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.grid(), grid);
            // A grip drag on a maximised terminal ends the maximised state.
            frame_button(&mut desk, TERMINAL_ID, MAXIMIZE, &mut b.screen);
            assert!(desk.maximized());
            grip_drag(&mut desk, &[(-60, -100)], &mut b.screen);
            assert!(!desk.maximized());
            assert_eq!(desk.grid(), (123, 39));
        }

        #[test]
        fn closing_the_terminal_brings_it_back_at_its_first_size() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let before = desk.window(TERMINAL_ID + FRAME).unwrap();
            frame_button(&mut desk, TERMINAL_ID, MAXIMIZE, &mut b.screen);
            frame_button(&mut desk, TERMINAL_ID, CLOSE, &mut b.screen);
            assert_eq!(desk.state(TERMINAL_ID), State::Closed);
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!((desk.grid(), desk.maximized()), ((COLS, ROWS), false));
            assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap(), before);
            assert_terminal_framed(&desk);
            assert!(row(&desk, 0).starts_with("WolfOS desktop terminal."));
            // The frames of fixed-size applications have no maximise button:
            // the same place on WolfMonitor's frame is its minimise button.
            frame_button(&mut desk, MONITOR_ID, MAXIMIZE, &mut b.screen);
            assert_eq!(desk.state(MONITOR_ID), State::Minimized);
        }

        const LEFT_GUI: u16 = 0xe3;
        const ESCAPE: u16 = 0x29;
        const DOWN_KEY: u16 = 0x51;
        const ENTER_KEY: u16 = 0x28;

        /// Press and release a key; what the press did.
        fn press(desk: &mut Desk<'_>, usage: u16, screen: &mut dyn Output) -> Outcome {
            let out = desk.key(usage, true, facts, screen).unwrap();
            let release = desk.key(usage, false, facts, screen).unwrap();
            assert_eq!((release.ran, release.action), (None, Action::None));
            out
        }

        fn launcher_row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.helper.launcher_window.terminal().row_text(row))
        }

        fn wolf_button(desk: &mut Desk<'_>, screen: &mut dyn Output) {
            let (_, by, bw, _) = desk.window(TASKBAR_ID).unwrap();
            click(desk, (taskbar::start_x(bw) + 10) as i32, by + 10, screen);
        }

        #[test]
        fn a_left_gui_tap_opens_the_launcher_and_enter_launches() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(!desk.launcher_open());
            // The status bar says how to open it.
            let hint = String::from_utf8_lossy(&desk.status().row_text(1)).to_string();
            assert!(hint.contains("Left GUI with F1 shows the keys"), "{hint}");
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert!(desk.launcher_open());
            assert_eq!(desk.focused(), Some(LAUNCHER_ID));
            // Above the Wolf button, on top, its first entry selected.
            let (lx, ly, lw, lh) = desk.window(LAUNCHER_ID).unwrap();
            let (_, by, bw, _) = desk.window(TASKBAR_ID).unwrap();
            assert_eq!((lx + lw as i32, ly + lh as i32), ((taskbar::start_x(bw) + taskbar::START_W) as i32, by));
            assert_eq!(desk.order().last(), Some(LAUNCHER_ID));
            assert!(launcher_row(&desk, 0).contains("Wolf"));
            assert_eq!(launcher_row(&desk, 1), " >   WolfTerminal");
            assert_eq!(b.screen[(ly as usize + 4 + 15) * 800 + lx as usize + 4 + 128], super::super::terminal_render::NIGHT[7]);
            // Keys go to the menu, not the shell.
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            assert_eq!(launcher_row(&desk, 3), " >   WolfSettings");
            let out = press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!((out.ran, out.action), (None, Action::None));
            assert!(!desk.launcher_open());
            assert_eq!(desk.state(SETTINGS_ID), State::Focused);
            assert_eq!(row(&desk, 1), "wolf:~$");
            // Escape closes it and gives the keyboard back.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert!(desk.launcher_open());
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            assert_eq!(desk.window(LAUNCHER_ID).map(|_| desk.desktop.hidden(LAUNCHER_ID)), Some(Ok(true)));
            // A second tap closes it too; reopened, it starts on its first entry.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert_eq!(launcher_row(&desk, 1), " >   WolfTerminal");
            // Alt-Tab away closes it.
            alt_tab(&mut desk, &mut b.screen);
            assert!(!desk.launcher_open());
            assert!(APPS.contains(&desk.focused().unwrap()));
        }

        #[test]
        fn the_other_button_has_a_menu_about_what_it_is_pressed_on() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.setup.ease.plain = true;
            desk.start(facts(), &mut b.screen).unwrap();
            fn press(desk: &mut Desk<'_>, usage: u16, screen: &mut dyn Output) {
                for down in [true, false] { desk.key(usage, down, facts, screen).unwrap(); }
            }
            let right = |desk: &mut Desk<'_>, x: i32, y: i32, screen: &mut dyn Output| {
                let (px, py) = desk.router.pointer();
                desk.pointer(x - px, y - py, 0, &mut 0, screen).unwrap();
                let mut held = 0;
                desk.pointer(0, 0, 2, &mut held, screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, screen).unwrap();
            };
            let labels = |desk: &Desk<'_>| {
                let rows = desk.helper.menu.rows();
                (0..rows).map(|row| launcher_row(desk, row).trim().trim_start_matches("> ").to_string()).collect::<Vec<_>>()
            };
            // On the background.
            right(&mut desk, 795, 300, &mut b.screen);
            assert_eq!(labels(&desk), ["WolfOS", "Files", "Terminal", "All windows", "Screen settings", "Look of the desktop", "Lock the screen"]);
            assert!(desk.menu_open() && !desk.launcher_open());
            let (x, y, w, h) = desk.desktop.bounds(LAUNCHER_ID).unwrap();
            assert!(x + w as i32 <= 800 && y >= BELOW_STATUS as i32 && y + h as i32 <= 600 - taskbar::HEIGHT as i32);
            // Its keys: down to the look of the desktop.
            for _ in 0..4 { press(&mut desk, DOWN, &mut b.screen); }
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!((desk.menu_open(), desk.focused()), (false, Some(SETTINGS_ID)), "{:?}", labels(&desk));
            // On a window's bar: away with it, by the pointer.
            let (x, y, ..) = desk.desktop.bounds(MONITOR_ID + FRAME).unwrap();
            desk.focus_app(MONITOR_ID).unwrap();
            right(&mut desk, x + 60, y + 8, &mut b.screen);
            assert_eq!(labels(&desk)[..2], ["WolfMonitor", "Minimise"]);
            let (x, y, ..) = desk.desktop.bounds(LAUNCHER_ID).unwrap();
            let row = desk.helper.launcher_window.cell().1 as i32;
            let (px, py) = desk.router.pointer();
            desk.pointer(x + 30 - px, y + INPUT_MARGIN + row + row / 2 - py, 0, &mut 0, &mut b.screen).unwrap();
            let mut held = 0;
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.state(MONITOR_ID), State::Minimized);
            // On its button of the taskbar it can come back.
            let (from, _) = taskbar::span(1, 5, 800);
            right(&mut desk, from as i32 + 8, 600 - 10, &mut b.screen);
            assert_eq!(labels(&desk), ["WolfMonitor", "Bring up", "Close", "Take off the taskbar", "All windows"]);
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!(desk.state(MONITOR_ID), State::Focused);
            // With the menu key, about the file chosen; Escape leaves it.
            desk.launch(FILES_ID).unwrap();
            press(&mut desk, MENU_KEY, &mut b.screen);
            assert!(desk.menu_open(), "a menu about a file or its folder");
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(!desk.menu_open() && desk.focused() == Some(FILES_ID));
            // The editor's own.
            desk.launch(EDITOR_ID).unwrap();
            for byte in [0x04, 0x05] { press(&mut desk, byte, &mut b.screen); }
            press(&mut desk, MENU_KEY, &mut b.screen);
            assert_eq!(labels(&desk)[..2], ["WolfEditor", "Choose all"]);
            press(&mut desk, ENTER, &mut b.screen);
            assert!(desk.editor.has_chosen());
            press(&mut desk, MENU_KEY, &mut b.screen);
            press(&mut desk, DOWN, &mut b.screen);
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!(desk.editor.clipboard(), b"ab");
            // And what was copied goes into the terminal.
            desk.focus_app(TERMINAL_ID).unwrap();
            press(&mut desk, MENU_KEY, &mut b.screen);
            assert_eq!(labels(&desk)[..3], ["WolfTerminal", "Paste", "Find"]);
            press(&mut desk, ENTER, &mut b.screen);
            let row = desk.terminal().cursor().0;
            let mut line = Line::<512>::new();
            read_row(&desk.term, row, 0, &mut line);
            assert!(core::str::from_utf8(line.as_bytes()).unwrap().trim_end().ends_with("ab"));
        }

        #[test]
        fn left_gui_used_as_a_modifier_does_not_open_the_launcher() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // Left GUI with a drag moves the terminal; its release opens nothing.
            let (x0, y0, _, _) = desk.window(TERMINAL_ID).unwrap();
            desk.key(LEFT_GUI, true, facts, &mut b.screen).unwrap();
            let mut held = 0;
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(-20, 10, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            desk.key(LEFT_GUI, false, facts, &mut b.screen).unwrap();
            assert!(!desk.launcher_open());
            assert_eq!(desk.window(TERMINAL_ID).unwrap().0, x0 - 20);
            assert_eq!(desk.window(TERMINAL_ID).unwrap().1, y0 + 10);
            // Left GUI with another key held in between opens nothing either.
            desk.key(LEFT_GUI, true, facts, &mut b.screen).unwrap();
            press(&mut desk, 0x04, &mut b.screen);
            desk.key(LEFT_GUI, false, facts, &mut b.screen).unwrap();
            assert!(!desk.launcher_open());
        }

        #[test]
        fn the_wolf_button_and_clicks_drive_the_launcher() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            wolf_button(&mut desk, &mut b.screen);
            assert!(desk.launcher_open());
            // The button is lit while the menu is open.
            let (_, by, bw, _) = desk.window(TASKBAR_ID).unwrap();
            let lit = b.screen[(by as usize + 18) * 800 + taskbar::start_x(bw) as usize + 5];
            // Its top is a little lighter than its foot.
            let off = lit.to_be_bytes().into_iter().zip(taskbar::accent(Style::default()).to_be_bytes()).map(|(a, b)| a.abs_diff(b)).max();
            assert!(off < Some(9), "{lit:x}");
            wolf_button(&mut desk, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            let unlit = b.screen[(by as usize + 18) * 800 + taskbar::start_x(bw) as usize + 5];
            assert_eq!(unlit, taskbar::button_colour(State::Open));
            // A click on an entry chooses it: WolfMonitor comes up.
            wolf_button(&mut desk, &mut b.screen);
            let (lx, ly, _, _) = desk.window(LAUNCHER_ID).unwrap();
            click(&mut desk, lx + 20, ly + 2 * CELL_H as i32 + 4, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), Some(MONITOR_ID));
            assert_eq!(desk.take_action(), (None, Action::None));
            // A click on the heading chooses nothing and keeps it open.
            wolf_button(&mut desk, &mut b.screen);
            click(&mut desk, lx + 20, ly + 3, &mut b.screen);
            assert!(desk.launcher_open());
            // A click elsewhere closes it; the click still lands there.
            let (tx, ty, _, _) = desk.window(TERMINAL_ID).unwrap();
            click(&mut desk, tx + 30, ty + 30, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            // On the empty desktop it closes too, and that click leaves no
            // window focused, as it does with the launcher closed.
            wolf_button(&mut desk, &mut b.screen);
            click(&mut desk, 5, 300, &mut b.screen);
            assert!(!desk.launcher_open());
            assert_eq!(desk.focused(), None);
            click(&mut desk, tx + 30, ty + 30, &mut b.screen);
            click(&mut desk, 5, 300, &mut b.screen);
            assert_eq!(desk.focused(), None);
            // Restart and Power off become the kernel's actions, taken once.
            // Their rows: after the heading, where the menu lists them.
            let place = |entry| launcher::ENTRIES.iter().position(|e| e.1 == entry).unwrap();
            let restart = 1 + place(Entry::Restart) as i32;
            wolf_button(&mut desk, &mut b.screen);
            click(&mut desk, lx + 20, ly + restart * CELL_H as i32 + 4, &mut b.screen);
            assert_eq!(desk.take_action(), (Some("reboot"), Action::Reboot));
            assert_eq!(desk.take_action(), (None, Action::None));
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..place(Entry::PowerOff) {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            let out = press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!((out.ran, out.action), (Some("poweroff"), Action::Poweroff));
        }

        /// `usage` with Left GUI and Ctrl held, and Shift with `along`.
        fn space_keys(desk: &mut Desk<'_>, usage: u16, along: bool, screen: &mut dyn Output) {
            let held = [LEFT_GUI, 0xe0, SHIFT];
            let held = &held[..if along { 3 } else { 2 }];
            for &key in held {
                desk.key(key, true, facts, screen).unwrap();
            }
            press(desk, usage, screen);
            for &key in held {
                desk.key(key, false, facts, screen).unwrap();
            }
        }

        /// Left GUI and Tab.
        fn task_view(desk: &mut Desk<'_>, screen: &mut dyn Output) {
            for (usage, down) in [(LEFT_GUI, true), (TAB, true), (TAB, false), (LEFT_GUI, false)] {
                desk.key(usage, down, facts, screen).unwrap();
            }
        }

        fn view_apps(desk: &Desk<'_>) -> Vec<u32> {
            let (_, apps, count) = desk.view_grid();
            apps[..count].to_vec()
        }

        /// The middle of the picture of `app`, on the canvas.
        fn picture_of(desk: &Desk<'_>, app: u32) -> (i32, i32) {
            let (left, top, ..) = desk.window(VIEW_ID).unwrap();
            let (_, _, w, h) = desk.window(app).unwrap();
            let n = view_apps(desk).iter().position(|&it| it == app).unwrap();
            let (x, y, w, h) = desk.view_grid().0.picture(n, (w, h));
            (left + x + w as i32 / 2, top + y + h as i32 / 2)
        }

        /// Each key counts as an interrupt, which WolfMonitor shows: that is one
        /// row and not the window, and all of it is right on the screen.
        #[test]
        fn wolfmonitor_draws_only_rows_that_are_others() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let high = desk.window(MONITOR_ID).unwrap().3;
            let same = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                let was = screen.clone();
                desk.desktop.damage_all();
                desk.compose(screen).unwrap();
                assert!(*screen == was, "a row was left as it was");
            };
            for (irqs, changed) in [((1, 0), true), ((1, 0), false), ((12, 7), true)] {
                desk.irqs = irqs;
                desk.show_monitor().unwrap();
                let bounds = desk.compose(&mut b.screen).unwrap();
                assert_eq!(bounds.is_some(), changed, "{irqs:?}");
                assert!(bounds.is_none_or(|rect| rect.height <= high / 10), "{bounds:?}");
                same(&mut desk, &mut b.screen);
            }
            // Another page, and another look, are drawn whole.
            for page in [1, 2, DEVICE_PAGE, USAGE_PAGE, 0] {
                desk.monitor_page = page;
                desk.show_monitor().unwrap();
                desk.compose(&mut b.screen).unwrap();
                same(&mut desk, &mut b.screen);
            }
        }

        #[test]
        fn a_window_is_shown_small_while_the_pointer_rests_on_its_button() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.tell_ticks(5000);
            let mut held = 0;
            let shown = |desk: &Desk<'_>| (desk.desktop.hidden(PREVIEW_ID) == Ok(false)).then(|| desk.window(PREVIEW_ID).unwrap());
            let on = |desk: &Desk<'_>, app: u32| {
                let ((apps, count), (_, y, ..)) = (desk.bar_apps(), desk.window(TASKBAR_ID).unwrap());
                let (x, w) = taskbar::span(apps[..count].iter().position(|&own| own == app).unwrap(), count, desk.width);
                ((x + w / 2) as i32, y + 10)
            };
            let (x, y) = on(&desk, MONITOR_ID);
            to(&mut desk, x, y, &mut held, &mut b.screen);
            assert_eq!((shown(&desk), desk.wakes()), (None, Some(5000 + REST_TICKS)));
            desk.step_motion(5000 + REST_TICKS, &mut b.screen).unwrap();
            let (px, py, w, h) = shown(&desk).unwrap();
            assert!(px <= x && x < px + w as i32 && py + h as i32 <= y - 10 && w <= PREVIEW.0 + 2 * PREVIEW_PAD, "{:?}", (px, py, w, h));
            assert_eq!(desk.wakes(), None, "nothing to do until something changes");
            // What the window shows anew is seen in its picture too.
            let part = |screen: &[u32]| (0..h as usize).flat_map(|row| screen[(py as usize + row) * 1280 + px as usize..][..w as usize].to_vec()).collect::<Vec<_>>();
            let before = part(&b.screen);
            desk.monitor_page = 1;
            desk.show_monitor().unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert_ne!(part(&b.screen), before);
            // The one beside it at once, a closed one not, and none elsewhere.
            let (x, y) = on(&desk, TERMINAL_ID);
            to(&mut desk, x, y, &mut held, &mut b.screen);
            assert!(shown(&desk).is_some_and(|area| area.0 != px));
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(shown(&desk), None);
            let (x, y) = on(&desk, EDITOR_ID);
            to(&mut desk, x, y, &mut held, &mut b.screen);
            assert_eq!((shown(&desk), desk.helper.rests), (None, None));
            let (x, y) = on(&desk, MONITOR_ID);
            to(&mut desk, x, y, &mut held, &mut b.screen);
            to(&mut desk, x, y - 200, &mut held, &mut b.screen);
            assert_eq!((shown(&desk), desk.helper.rests), (None, None));
        }

        #[test]
        fn terminal_tabs_have_a_shell_each_and_what_runs_in_one_stays_there() {
            let mut b = bufs();
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Shared(list.clone());
            let mut desk = open!(1280, 800, b).unwrap();
            desk.set_programs(PROGS, &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            let shown = |desk: &Desk<'_>| (0..desk.term.grid().1).map(|row| latin5(&desk.term.terminal().row_text(row)).trim_end().to_string() + "\n").collect::<String>();
            let line = |desk: &mut Desk<'_>, text: &[u8], screen: &mut Vec<u32>| text.iter().chain(b"\r").for_each(|&ch| {
                press(desk, usage(ch), screen);
            });
            line(&mut desk, b"cd docs", &mut b.screen);
            line(&mut desk, b"run hello", &mut b.screen);
            let pid = desk.shell.foreground().unwrap();
            // Another, in the same folder, while a program runs in the first.
            chord(&mut desk, &[LEFT_CTRL, LEFT_SHIFT], 0x17, &mut b.screen);
            assert_eq!((desk.tab, desk.tab_count, desk.shell.cwd(), desk.shell.foreground()), (1, 2, desk.shell_of(0).unwrap().cwd(), None));
            assert!(desk.shell.cwd().ends_with("docs") && !shown(&desk).contains("run hello"));
            line(&mut desk, b"echo two", &mut b.screen);
            assert!(shown(&desk).contains("two"));
            // What the program writes and how it ends is in its own tab.
            let tab = desk.tab_of(&|own| own == pid).unwrap();
            assert_eq!(tab, 0);
            desk.in_tab(tab, |desk| desk.console_output(b"from one\n")).unwrap();
            assert!(!shown(&desk).contains("from one") && desk.terminal().row_text(0) != desk.tabs[0].as_ref().unwrap().term.terminal().row_text(9));
            desk.close_tab(0).unwrap();
            assert_eq!(desk.tab_count, 2, "it still runs there");
            list.borrow_mut()[0].state = ProcState::Ended(super::super::desktop_shell::RunEnd::Killed);
            let info = list.borrow()[0];
            desk.process_ended(&info, false).unwrap();
            assert_eq!((desk.tab, desk.tab_of(&|_| true)), (1, None));
            // Ctrl-Tab goes round, at the size the window has by now.
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            let grid = desk.term.grid();
            chord(&mut desk, &[LEFT_CTRL], TAB, &mut b.screen);
            assert_eq!((desk.tab, desk.term.grid()), (0, grid));
            assert!(shown(&desk).contains("from one") && !shown(&desk).contains("two"));
            // The pointer: another by the sign, one by its tab, none by the cross.
            let ((x, y, w, _), mut held) = (desk.window(TERMINAL_ID + FRAME).unwrap(), 0);
            let mut click = |desk: &mut Desk<'_>, at: u32| {
                to(desk, x + at as i32, y + 12, &mut held, &mut b.screen);
                desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            };
            let more = desk.tab_places(w).2 + 5;
            click(&mut desk, more);
            assert_eq!((desk.tab, desk.tab_count), (2, 3));
            let (from, each, _) = desk.tab_places(w);
            click(&mut desk, from + each + 10);
            assert_eq!((desk.tab, desk.tab_count), (1, 3));
            assert!(shown(&desk).contains("two"));
            click(&mut desk, from + 2 * each - 12);
            assert_eq!((desk.tab, desk.tab_count), (1, 2));
            assert!(!shown(&desk).contains("two"), "the one after it");
            // The room of the closed one is used again, with nothing in it.
            for _ in 0..3 {
                desk.new_tab().unwrap();
            }
            assert_eq!(desk.tab_count, TABS);
            for n in 1..TABS {
                desk.show_tab(n).unwrap();
                desk.term.look_back(&mut desk.desktop, 1000).unwrap();
                assert!(!shown(&desk).contains("two"), "{n}");
            }
            // The window opens with one again.
            desk.close(TERMINAL_ID).unwrap();
            desk.launch(TERMINAL_ID).unwrap();
            assert_eq!((desk.tab, desk.tab_count, desk.shell.cwd()), (0, 1, ""));
        }

        #[test]
        fn the_terminal_has_the_colours_that_were_chosen() {
            use super::super::terminal_render::shades;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let (x, y, w, h) = desk.window(TERMINAL_ID).unwrap();
            let at = (y as usize + h as usize - 40) * 1280 + x as usize + w as usize - 40;
            let own = b.screen[at];
            for shade in &Shade::ALL[1..] {
                desk.change_setup(Setup { habits: Habits { shade: *shade, ..desk.setup.habits }, ..desk.setup }).unwrap();
                desk.compose(&mut b.screen).unwrap();
                assert_eq!(b.screen[at], shades(desk.theme(), *shade)[0], "{shade:?}");
                // Everything can be read on it, and high contrast stays that.
                let colours = shades(desk.theme(), *shade);
                assert!(colours[1..].iter().all(|&ink| wolfos_model::ease::contrast(ink, colours[0]) >= 45), "{shade:?}");
                assert_eq!(shades(Theme::Strong, *shade), shades(Theme::Strong, Shade::Own));
            }
            desk.change_setup(Setup { habits: Habits { shade: Shade::Own, ..desk.setup.habits }, ..desk.setup }).unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert_eq!(b.screen[at], own);
        }

        #[test]
        fn two_terminals_stand_beside_each_other() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let line = |desk: &mut Desk<'_>, text: &[u8], screen: &mut Vec<u32>| text.iter().chain(b"\r").for_each(|&ch| {
                press(desk, usage(ch), screen);
            });
            let whole = desk.grid();
            let outer = desk.window(TERMINAL_ID).unwrap();
            line(&mut desk, b"echo left", &mut b.screen);
            chord(&mut desk, &[LEFT_CTRL, LEFT_SHIFT], 0x07, &mut b.screen);
            line(&mut desk, b"echo other", &mut b.screen);
            // Another beside the first, with the keyboard; the window stays.
            assert_eq!((desk.pair, desk.tab, desk.grid(), desk.window(TERMINAL_ID).unwrap()), (Some((0, 1)), 1, whole, outer));
            let sizes = |desk: &Desk<'_>| [desk.tabs[1 - desk.tab].as_ref().unwrap().term.grid(), desk.term.grid()];
            assert_eq!(sizes(&desk).map(|size| size.1), [whole.1; 2]);
            assert_eq!(sizes(&desk)[0].0 + sizes(&desk)[1].0 + 1, whole.0);
            let said = |term: &Term, text: &str| (0..term.grid().1).any(|row| latin5(&term.terminal().row_text(row)).contains(text));
            assert!(said(desk.term, "other") && said(desk.tabs[0].as_ref().unwrap().term, "left"));
            // Both are painted: letters on either side.
            let ink = |screen: &[u32], from: i32, to: i32| {
                let ground = screen[(outer.1 + 60) as usize * 1280 + outer.0 as usize + 1];
                (outer.1 + 8..outer.1 + 80).any(|y| (from..to).any(|x| screen[y as usize * 1280 + x as usize] != ground))
            };
            let middle = outer.0 + outer.2 as i32 / 2;
            assert!(ink(&b.screen, outer.0 + 10, middle - 60) && ink(&b.screen, middle + 20, middle + 100));
            // The cursor is told where it is in the window.
            assert!(desk.term.cursor_at().x > outer.2 / 2);
            // A press in the other gives it the keyboard.
            let mut held = 0;
            to(&mut desk, outer.0 + 30, outer.1 + 100, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!((desk.tab, desk.term.side), (0, Side::Left));
            // Both go with the window's size, and with the letters'.
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            desk.compose(&mut b.screen).unwrap();
            let large = desk.grid();
            assert_eq!(sizes(&desk).iter().map(|size| size.0).sum::<usize>() + 1, large.0);
            assert!(large.0 > whole.0 && sizes(&desk)[0].1 == large.1);
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            // A third one has all of the window, and those two still stand so.
            desk.new_tab().unwrap();
            assert_eq!((desk.tab, desk.term.grid(), desk.term.side), (2, whole, Side::Whole));
            desk.show_tab(1).unwrap();
            assert_eq!((desk.term.side, desk.beside()), (Side::Right, Some(0)));
            // Closing one of them leaves the other the window.
            desk.close_tab(0).unwrap();
            assert_eq!((desk.tab, desk.tab_count, desk.pair, desk.term.grid()), (0, 2, None, whole));
            assert!(said(desk.term, "other"));
            desk.split().unwrap();
            desk.split().unwrap();
            assert_eq!((desk.pair, desk.term.grid()), (None, whole));
        }

        #[test]
        fn the_launcher_finds_settings_and_files() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.files.make_folder("work").unwrap();
            desk.files.make_folder("work/volumes").unwrap();
            desk.files.write_file("work/volume.txt", b"x").unwrap();
            let mut find = |desk: &mut Desk<'_>, text: &[u8], downs: usize| {
                desk.open_launcher().unwrap();
                for &ch in text {
                    press(desk, usage(ch), &mut b.screen);
                }
                let rows: Vec<String> = (1..6).map(|row| launcher_row(desk, row).trim().trim_start_matches("> ").trim().to_string()).collect();
                press_all(desk, &vec![DOWN_KEY; downs], &mut b.screen);
                press(desk, ENTER_KEY, &mut b.screen);
                rows
            };
            assert_eq!(find(&mut desk, b"volu", 0)[..3], ["Output volume", "Voice volume", "volumes"]);
            assert_eq!((desk.focused(), desk.settings.selected_name()), (Some(SETTINGS_ID), "Output volume"));
            find(&mut desk, b"volu", 3);
            let mut path = [0; wolf_files::PATH_BYTES];
            assert_eq!((desk.focused(), desk.files.shown_path(&mut path)), (Some(FILES_ID), Some("work/volume.txt")));
            find(&mut desk, b"volu", 2);
            assert_eq!(desk.files.path(&mut path), "work/volumes");
            // One letter looks among the programs alone.
            assert!(find(&mut desk, b"v", 0).iter().all(|row| row != "volume.txt"));
        }

        #[test]
        fn habits_are_what_the_mouse_the_clock_and_the_keys_go_by() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.tell_time(Some(1_798_398_360)).unwrap();
            let bar = |desk: &Desk<'_>| latin5(&desk.status().row_text(0)).to_string();
            assert!(bar(&desk).contains("  19:06"), "{}", bar(&desk));
            desk.settings_change(Change::Habits(Habits { half: true, left: true, paper: true, ..Habits::PLAIN })).unwrap();
            assert!(bar(&desk).contains("  7:06 PM"), "{}", bar(&desk));
            desk.settings_change(Change::Zone(330)).unwrap();
            assert!(bar(&desk).contains("  12:36 AM") && read(&mut desk, "settings.conf").windows(12).any(|part| part == b"zone=+05:30\n"));
            // The right button chooses now, and the left one has the menu.
            let ((x, y, w, h), mut held) = (desk.window(TERMINAL_ID).unwrap(), 0);
            to(&mut desk, x + w as i32 / 2, y + h as i32 / 2, &mut held, &mut b.screen);
            for (button, menu) in [(2, false), (1, true)] {
                desk.pointer(0, 0, button, &mut held, &mut b.screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
                assert_eq!(desk.menu_open(), menu, "{button}");
            }
            press(&mut desk, ESCAPE, &mut b.screen);
            // Another letter for the panel; the one it had does nothing.
            let mut habits = desk.setup.habits;
            assert!(habits.assign(0, 0x10));
            desk.settings_change(Change::Habits(habits)).unwrap();
            chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
            assert_ne!(desk.focused(), Some(PANEL_ID));
            chord(&mut desk, &[LEFT_GUI], 0x10, &mut b.screen);
            assert_eq!(desk.focused(), Some(PANEL_ID));
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_ne!(desk.focused(), Some(PANEL_ID));
            chord(&mut desk, &[LEFT_GUI], F1, &mut b.screen);
            assert!(launcher_row(&desk, 7).contains("GUI+M  notices and more"), "{:?}", launcher_row(&desk, 7));
            press_all(&mut desk, &[DOWN_KEY; 6], &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.focused(), Some(PANEL_ID));
        }

        #[test]
        fn every_wallpaper_is_painted_and_one_colour_is_one_colour() {
            use wolfos_model::theme::Wall;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_display(1280, 800);
            let mut seen: Vec<Vec<u32>> = vec![];
            for wall in Wall::ALL {
                desk.settings_change(Change::Ease(Ease { wall, ..desk.setup.ease })).unwrap();
                desk.compose(&mut b.screen).unwrap();
                // At the right of all windows.
                let part: Vec<u32> = (0..2).flat_map(|n| b.screen[1280 * (500 + 100 * n) - 8..][..8].to_vec()).collect();
                assert!(!seen.contains(&part), "{wall:?}");
                assert_eq!(part.iter().all(|&pixel| pixel & 0xff_ffff == part[0] & 0xff_ffff), wall == Wall::Plain, "{wall:?}");
                seen.push(part);
            }
            assert!(read(&mut desk, "settings.conf").ends_with(b"wallpaper=plain\n"));
        }

        #[test]
        fn a_task_of_the_settings_is_done_in_wolfterminal() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for ch in *b"rm x" {
                press(&mut desk, usage(ch), &mut b.screen);
            }
            desk.settings_change(Change::Do(Task::Check)).unwrap();
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            let shown: String = (0..desk.term.grid().1).map(|row| latin5(&desk.term.terminal().row_text(row)).trim_end().to_string() + "\n").collect();
            assert!(shown.contains("$ disk check\n") && !shown.contains("rm x"), "{shown}");
            assert_eq!(desk.take_action().0, Some("disk_check"));
        }

        #[test]
        fn a_file_is_opened_by_what_was_chosen_for_its_kind() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.files.make_folder("apps").unwrap();
            for (path, text) in [("a.txt", &b"bir"[..]), ("apps/draw.elf", b"\x7fELF")] {
                desk.files.write_file(path, text).unwrap();
            }
            desk.files.refresh();
            let choose = |desk: &mut Desk<'_>| {
                desk.launch(FILES_ID).unwrap();
                desk.files.home();
                while !{ let mut own = false; desk.files.chosen_file(&mut |name| own = name == "a.txt"); own } {
                    desk.files.key(DOWN, true, b"");
                }
            };
            // By itself WolfFiles shows it; then WolfEditor, and then a
            // program that was put in /apps.
            for (want, name) in [(None, "WolfFiles"), (Some(EDITOR_ID), "WolfEditor"), (Some(FILES_ID), "draw"), (None, "WolfFiles")] {
                let kept = desk.setup.habits.opens[2];
                assert_eq!(if kept == Opener::OWN { "WolfFiles" } else { kept.name() }, name);
                choose(&mut desk);
                let event = desk.files.key(ENTER, true, b"");
                match want {
                    None => assert!(matches!(event, wolf_files::Event::Opened(3)), "{event:?}"),
                    Some(EDITOR_ID) => assert_eq!(event, wolf_files::Event::Edit),
                    _ => assert_eq!(event, wolf_files::Event::With(kept)),
                }
                desk.files_event(event).unwrap();
                if want == Some(EDITOR_ID) {
                    assert_eq!((desk.focused(), desk.editor.path()), (want, "a.txt"));
                }
                desk.settings_change(Change::Opens(2, 1)).unwrap();
            }
            // The menu offers them for this once.
            desk.setup.habits = Habits::PLAIN;
            desk.lay_out().unwrap();
            choose(&mut desk);
            desk.show_files().unwrap();
            assert!(desk.about_key().unwrap());
            let at = desk.helper.menu.labels().iter().position(|&label| label == "Open with another").unwrap();
            press_all(&mut desk, &vec![DOWN_KEY; at], &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!([1, 2, 3].map(|row| launcher_row(&desk, row).trim().trim_start_matches("> ").trim().to_string()), ["WolfFiles", "WolfEditor", "draw"]);
            press_all(&mut desk, &[DOWN_KEY], &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
        }

        #[test]
        fn what_was_copied_before_is_chosen_from_a_menu_and_pasted() {
            const V: u16 = 0x19;
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let open = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                desk.key(LEFT_GUI, true, facts, screen).unwrap();
                press(desk, V, screen);
                desk.key(LEFT_GUI, false, facts, screen).unwrap();
                desk.menu_open()
            };
            assert!(!open(&mut desk, &mut b.screen), "nothing was copied");
            for text in ["mem", "  a\n\tlong text with more letters than a menu has room for", "ılık çay"] {
                desk.editor.set_clipboard(text);
            }
            assert!(open(&mut desk, &mut b.screen));
            let rows = [1, 2, 3, 4].map(|row| launcher_row(&desk, row).trim().to_string());
            assert!(rows[0].contains("ılık çay") && rows[1].contains("a long text with more") && rows[2].ends_with("mem"), "{rows:?}");
            assert!(rows[3].contains("Forget all"), "{rows:?}");
            // Enter has it copied again and types it, but starts nothing.
            press_all(&mut desk, &[DOWN_KEY, DOWN_KEY], &mut b.screen);
            assert_eq!(press(&mut desk, ENTER_KEY, &mut b.screen).ran, None);
            assert_eq!((desk.menu_open(), desk.editor.clipboard()), (false, &b"mem"[..]));
            let term = desk.term.terminal();
            assert!(latin5(&term.row_text(term.cursor().0)).trim_end().ends_with("mem"));
            // Forgotten, also by who signs out.
            assert!(open(&mut desk, &mut b.screen));
            press_all(&mut desk, &[0x52, ENTER_KEY], &mut b.screen);
            assert!(desk.editor.clipboard().is_empty() && !open(&mut desk, &mut b.screen));
            desk.editor.set_clipboard("gizli");
            desk.leave(Action::SignOut, false).unwrap();
            assert!(desk.editor.clip().clip(0).is_none());
        }

        /// Opening the launcher and closing it paints where it is and what has
        /// the keyboard, not every window.
        #[test]
        fn the_launcher_leaves_other_windows_alone() {
            struct Seen(Vec<Rect>);
            impl Output for Seen {
                fn show(&mut self, _: &Desk<'_>, changes: &Changes) {
                    self.0.extend(changes.iter());
                }
            }
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            let mut seen = Seen(Vec::new());
            desk.start(facts(), &mut seen).unwrap();
            for usage in [LEFT_GUI, ESCAPE, LEFT_GUI, ESCAPE] {
                desk.compose(&mut seen).unwrap();
                seen.0.clear();
                press(&mut desk, usage, &mut seen);
                let painted: u32 = seen.0.iter().map(|rect| rect.width * rect.height).sum();
                assert!(painted < 1280 * 800 / 6, "{usage:x} {:?}", seen.0);
            }
        }

        #[test]
        fn all_windows_are_seen_side_by_side_and_chosen() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.launch(FILES_ID).unwrap();
            desk.hide(MONITOR_ID).unwrap();
            desk.show_status().unwrap();
            desk.after().unwrap();
            desk.compose(&mut b.screen).unwrap();
            let before = b.screen.clone();
            task_view(&mut desk, &mut b.screen);
            // Not the launcher, though Left GUI went up; the minimised too.
            assert_eq!((desk.focused(), desk.launcher_open()), (Some(VIEW_ID), false));
            assert_eq!(view_apps(&desk), [TERMINAL_ID, MONITOR_ID, FILES_ID]);
            assert_eq!(desk.helper.view.unwrap().chosen, Some(FILES_ID));
            let open = b.screen.clone();
            assert!(open != before);
            // Closed with nothing chosen, all is as it was.
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_eq!((desk.focused(), desk.state(MONITOR_ID)), (Some(FILES_ID), State::Minimized));
            assert!(b.screen == before);
            task_view(&mut desk, &mut b.screen);
            assert!(b.screen == open);
            task_view(&mut desk, &mut b.screen);
            assert!(b.screen == before && desk.focused() == Some(FILES_ID));
            // By keys: the minimised one comes back.
            task_view(&mut desk, &mut b.screen);
            press(&mut desk, LEFT, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.state(MONITOR_ID), State::Focused);
            // Tab goes round.
            task_view(&mut desk, &mut b.screen);
            press(&mut desk, TAB, &mut b.screen);
            press(&mut desk, TAB, &mut b.screen);
            assert_eq!(desk.helper.view.unwrap().chosen, Some(TERMINAL_ID));
            // Another window that takes the keyboard ends it.
            alt_tab(&mut desk, &mut b.screen);
            assert!(desk.helper.view.is_none() && desk.focused().and_then(app_of).is_some());
            // Keys typed there were not the terminal's.
            assert_eq!(row(&desk, 1), "wolf:~$");
        }

        #[test]
        fn the_task_view_shows_what_changes_as_drawn_anew() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // At its own size a picture has every pixel of its window.
            let part = |screen: &[u32], (x, y): (i32, i32), w: usize, h: usize| -> Vec<u32> {
                (y as usize..y as usize + h).flat_map(|row| screen[row * 1280 + x as usize..][..w].to_vec()).collect()
            };
            let (tx, ty, w, h) = desk.window(TERMINAL_ID).unwrap();
            // But for what the frame's corners cover.
            let h = h - 6;
            let own = part(&b.screen, (tx, ty), w as usize, h as usize);
            task_view(&mut desk, &mut b.screen);
            assert_eq!(desk.view_grid().0.percent(0), 100);
            let (mx, my) = picture_of(&desk, TERMINAL_ID);
            let corner = (mx - w as i32 / 2, my - (h + 6) as i32 / 2);
            assert!(part(&b.screen, corner, w as usize, h as usize) == own);
            let first = b.screen.clone();
            desk.term.write(&mut desk.desktop, b"something new in it\r\n").unwrap();
            desk.compose(&mut b.screen).unwrap();
            let changed = b.screen.clone();
            assert!(changed != first);
            press(&mut desk, RIGHT, &mut b.screen);
            assert!(b.screen != changed);
            press(&mut desk, LEFT, &mut b.screen);
            assert!(b.screen == changed);
            // Everything drawn again is the same.
            let (_, _, width, height) = desk.window(VIEW_ID).unwrap();
            desk.desktop.changed(VIEW_ID, Rect { x: 0, y: 0, width, height }).unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert!(b.screen == changed);
        }

        #[test]
        fn the_mouse_opens_closes_and_moves_windows_in_the_task_view() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.launch(FILES_ID).unwrap();
            // The secondary button on the taskbar, where there is no window's
            // button (ADR-0623), opens it and closes it.
            let right = |desk: &mut Desk<'_>, screen: &mut dyn Output| {
                let (_, by, ..) = desk.window(TASKBAR_ID).unwrap();
                let mut held = 0;
                to(desk, 1276, by + 8, &mut held, screen);
                desk.pointer(0, 0, 2, &mut held, screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, screen).unwrap();
            };
            right(&mut desk, &mut b.screen);
            assert_eq!((desk.focused(), desk.helper.view.unwrap().from), (Some(VIEW_ID), Some(FILES_ID)));
            right(&mut desk, &mut b.screen);
            assert_eq!((desk.focused(), desk.helper.view.is_none()), (Some(FILES_ID), true));
            // A press on a picture goes to it, let go elsewhere it does not.
            task_view(&mut desk, &mut b.screen);
            let (x, y) = picture_of(&desk, MONITOR_ID);
            let mut held = 0;
            to(&mut desk, x, y, &mut held, &mut b.screen);
            assert_eq!(desk.helper.view.unwrap().chosen, Some(MONITOR_ID), "the pointer chooses");
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            let (fx, fy) = picture_of(&desk, FILES_ID);
            to(&mut desk, fx, fy, &mut held, &mut b.screen);
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert!(desk.helper.view.is_some());
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!((desk.state(MONITOR_ID), desk.helper.view.is_none()), (State::Focused, true));
            // Carried to the third desktop.
            task_view(&mut desk, &mut b.screen);
            let (left, top, width, _) = desk.window(VIEW_ID).unwrap();
            let third = overview::space(2, desk.boxes(), width);
            let third = (left + third.0 + 9, top + third.1 + 9);
            to(&mut desk, fx, fy, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            to(&mut desk, third.0, third.1, &mut held, &mut b.screen);
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!((desk.state(FILES_ID), view_apps(&desk)), (State::Away, vec![TERMINAL_ID, MONITOR_ID]));
            assert_eq!(desk.space_counts(), [2, 0, 1, 0, 0, 0, 0, 0]);
            // A press on that desktop shows what is there.
            click(&mut desk, third.0, third.1, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), view_apps(&desk), desk.focused()), (2, vec![FILES_ID], Some(VIEW_ID)));
            // Its cross closes it, and then there is nothing.
            let (cx, cy, ..) = desk.view_grid().0.close(0);
            click(&mut desk, left + cx + 5, top + cy + 5, &mut b.screen);
            assert_eq!((desk.state(FILES_ID), view_apps(&desk)), (State::Closed, vec![]));
            for usage in [DELETE, LEFT, TAB, DOWN_KEY] {
                press(&mut desk, usage, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!((desk.helper.view.is_none(), desk.focused()), (true, None));
            // By keys: the first desktop, and the terminal to the second.
            task_view(&mut desk, &mut b.screen);
            press(&mut desk, DIGIT_1, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), desk.helper.view.unwrap().chosen), (0, Some(MONITOR_ID)));
            press(&mut desk, LEFT, &mut b.screen);
            desk.key(SHIFT, true, facts, &mut b.screen).unwrap();
            press(&mut desk, DIGIT_1 + 1, &mut b.screen);
            desk.key(SHIFT, false, facts, &mut b.screen).unwrap();
            assert_eq!((desk.state(TERMINAL_ID), view_apps(&desk)), (State::Away, vec![MONITOR_ID]));
            // A press beside everything closes it.
            click(&mut desk, left + 3, top + 3, &mut b.screen);
            assert_eq!((desk.helper.view.is_none(), desk.state(MONITOR_ID)), (true, State::Focused));
        }

        /// The middle of the box of desktop `n` in the task view.
        fn box_of(desk: &Desk<'_>, n: u8) -> (i32, i32) {
            let (left, top, width, _) = desk.window(VIEW_ID).unwrap();
            let (x, y, w, h) = overview::space(n, desk.boxes(), width);
            (left + x + w as i32 / 2, top + y + h as i32 / 2)
        }

        fn space_names(desk: &Desk<'_>) -> Vec<String> {
            (0..desk.helper.spaces.count()).map(|n| desk.helper.spaces.name(n).to_string()).collect()
        }

        /// Press at one place and let go at another.
        fn carry_to(desk: &mut Desk<'_>, from: (i32, i32), at: (i32, i32), screen: &mut dyn Output) {
            let mut held = 0;
            to(desk, from.0, from.1, &mut held, screen);
            desk.pointer(0, 0, 1, &mut held, screen).unwrap();
            to(desk, at.0, at.1, &mut held, screen);
            desk.pointer(0, 0, 0, &mut held, screen).unwrap();
        }

        #[test]
        fn desktops_are_added_named_moved_and_removed_and_kept() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            choose_layout(&mut desk, "us");
            assert!(!desk.files.exists(SPACES_FILE), "nothing changed, nothing written");
            let notice = |desk: &Desk<'_>| latin5(&desk.status.terminal().row_text(1));
            task_view(&mut desk, &mut b.screen);
            // By keys: a name, with a letter taken back, and one given up.
            press(&mut desk, F2, &mut b.screen);
            assert_eq!(desk.writes_to(), Some(VIEW_ID));
            for ch in *b"works" {
                press(&mut desk, usage(ch), &mut b.screen);
            }
            press(&mut desk, 0x2a, &mut b.screen);
            // Digits and arrows are the name's, not the view's.
            press(&mut desk, DIGIT_1 + 1, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), space_names(&desk)[0].as_str()), (0, ""));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(space_names(&desk), ["work2", "", "", ""]);
            assert!(notice(&desk).contains("work2 is its name"), "{}", notice(&desk));
            press(&mut desk, F2, &mut b.screen);
            press(&mut desk, usage(b'x'), &mut b.screen);
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.helper.view.is_some() && space_names(&desk)[0] == "work2");
            // The button at the end adds one until there are eight.
            for count in 5..=8 {
                let (x, y) = box_of(&desk, count - 1);
                click(&mut desk, x, y, &mut b.screen);
                assert_eq!((desk.helper.spaces.count(), desk.boxes()), (count, (count + 1).min(8)));
            }
            press(&mut desk, INSERT, &mut b.screen);
            assert!(notice(&desk).contains("there can't be more desktops"));
            // Carried to another place, with its windows, and still shown.
            let (from, at) = (box_of(&desk, 0), box_of(&desk, 2));
            carry_to(&mut desk, from, at, &mut b.screen);
            assert_eq!((space_names(&desk)[2].as_str(), desk.helper.spaces.now(0), desk.space_counts()), ("work2", 2, [0, 0, 2, 0, 0, 0, 0, 0]));
            assert_eq!(view_apps(&desk), [TERMINAL_ID, MONITOR_ID]);
            for (key, want) in [(LEFT, 1), (LEFT, 0), (LEFT, 0), (RIGHT, 1)] {
                desk.key(0xe0, true, facts, &mut b.screen).unwrap();
                press(&mut desk, key, &mut b.screen);
                desk.key(0xe0, false, facts, &mut b.screen).unwrap();
                assert_eq!(desk.helper.spaces.now(0), want);
            }
            // The cross on a box removes it; the windows stay in reach.
            let width = desk.window(VIEW_ID).unwrap().2;
            let (cx, cy, ..) = overview::closes_space(1, 8, width).unwrap();
            let (left, top, ..) = desk.window(VIEW_ID).unwrap();
            click(&mut desk, left + cx + 4, top + cy + 4, &mut b.screen);
            assert_eq!((desk.helper.spaces.count(), desk.helper.spaces.now(0), view_apps(&desk)), (7, 0, vec![TERMINAL_ID, MONITOR_ID]));
            for count in (1..7).rev().chain([1]) {
                desk.key(0xe0, true, facts, &mut b.screen).unwrap();
                press(&mut desk, DELETE, &mut b.screen);
                desk.key(0xe0, false, facts, &mut b.screen).unwrap();
                assert_eq!((desk.helper.spaces.count(), view_apps(&desk).len()), (count, 2));
            }
            assert!(notice(&desk).contains("one desktop stays"));
            // A window carried to the button gets a new desktop, which the
            // secondary button names.
            let (from, at) = (picture_of(&desk, MONITOR_ID), box_of(&desk, 1));
            carry_to(&mut desk, from, at, &mut b.screen);
            assert_eq!((desk.space_counts()[..2].to_vec(), view_apps(&desk)), (vec![1, 1], vec![TERMINAL_ID]));
            let (x, y) = box_of(&desk, 1);
            let mut held = 0;
            to(&mut desk, x, y, &mut held, &mut b.screen);
            desk.pointer(0, 0, 2, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            for ch in *b"see" {
                press(&mut desk, usage(ch), &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!((space_names(&desk), view_apps(&desk)), (vec![String::new(), "see".into()], vec![MONITOR_ID]));
            assert_eq!(read(&mut desk, SPACES_FILE), b"desktop=\ndesktop=see\n");
            // Read again as after a restart.
            desk.helper.spaces = Spaces::new();
            desk.apply_stored().unwrap();
            assert_eq!(space_names(&desk), ["", "see"]);
        }

        #[test]
        fn the_keys_are_shown_and_do_what_they_say() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let hint = |desk: &Desk<'_>| latin5(&desk.status().row_text(1)).trim().to_string();
            assert_eq!(hint(&desk), "Left GUI with F1 shows the keys");
            // Whole rows, in both languages.
            for words in Language::ALL {
                desk.change_setup(Setup { words, ..desk.setup }).unwrap();
                chord(&mut desk, &[LEFT_GUI], F1, &mut b.screen);
                for (row, act) in desk.helper.menu.labels().into_iter().enumerate() {
                    assert!(launcher_row(&desk, 1 + row).contains(super::words::own(act, words)), "{act}: {:?}", launcher_row(&desk, 1 + row));
                }
                press(&mut desk, ESCAPE, &mut b.screen);
            }
            desk.change_setup(Setup { words: Language::English, ..desk.setup }).unwrap();
            chord(&mut desk, &[LEFT_GUI], F1, &mut b.screen);
            for (row, name) in [(0, "applications"), (2, "all windows"), (6, "notices"), (7, "taskbar"), (9, "copied"), (10, "lock")] {
                assert!(launcher_row(&desk, 1 + row).contains(name), "{name}: {:?}", launcher_row(&desk, 1 + row));
            }
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(!desk.menu_open());
            // It was looked at: the hint does not come back.
            assert_eq!((hint(&desk).as_str(), read(&mut desk, "settings.conf").ends_with(b"known=1\n")), ("", true));
            let screen = &mut b.screen;
            let mut choose = |desk: &mut Desk<'_>, row: usize| {
                chord(desk, &[LEFT_GUI], F1, screen);
                for _ in 0..row { press(desk, DOWN, screen); }
                press(desk, ENTER_KEY, screen);
            };
            let before = desk.focused();
            choose(&mut desk, 1);
            assert_ne!(desk.focused(), before);
            choose(&mut desk, 2);
            assert!(desk.helper.view.is_some());
            choose(&mut desk, 6);
            assert!(desk.helper.view.is_none() && desk.focused() == Some(PANEL_ID));
            choose(&mut desk, 7);
            assert_eq!(desk.helper.bar, Some(0));
            desk.helper.bar = None;
            let zoom = desk.setup.ease.zoom;
            choose(&mut desk, 8);
            assert!(desk.setup.ease.zoom > zoom);
        }

        #[test]
        fn an_application_can_leave_the_taskbar() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let shown = |desk: &Desk<'_>| { let (apps, count) = desk.bar_apps(); apps[..count].to_vec() };
            assert_eq!(shown(&desk), APPS[..5]);
            for app in [SETTINGS_ID, TERMINAL_ID] {
                desk.do_act(Do::Pin(app)).unwrap();
            }
            // One that runs stays as long as it does.
            assert_eq!(shown(&desk), [TERMINAL_ID, MONITOR_ID, FILES_ID, EDITOR_ID]);
            desk.close(TERMINAL_ID).unwrap();
            assert_eq!(shown(&desk), [MONITOR_ID, FILES_ID, EDITOR_ID]);
            chord(&mut desk, &[LEFT_GUI], 0x20, &mut b.screen);
            assert_eq!((desk.focused(), shown(&desk)), (Some(SETTINGS_ID), vec![MONITOR_ID, SETTINGS_ID, FILES_ID, EDITOR_ID]));
            assert!(read(&mut desk, "settings.conf").ends_with(b"offbar=005\n"));
            desk.do_act(Do::Pin(TERMINAL_ID)).unwrap();
            assert_eq!(shown(&desk)[0], TERMINAL_ID);
        }

        #[test]
        fn an_outline_goes_with_a_window_that_comes_goes_or_fills_a_part() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let clock = std::cell::Cell::new(5000);
            // Where the outline is at each tick until it is gone.
            let path = |desk: &mut Desk<'_>, screen: &mut dyn Output| {
                let mut path = vec![];
                loop {
                    clock.set(clock.get() + 1);
                    let now = clock.get();
                    desk.step_motion(now, screen).unwrap();
                    let lit = SNAP_IDS.map(|id| !desk.desktop.hidden(id).unwrap());
                    // A card, or an outline of four strips.
                    let card = desk.helper.motion.carded();
                    assert_eq!(lit[1..], [lit[0] && !card; 3]);
                    if !lit[0] {
                        desk.tell_ticks(now);
                        return path;
                    }
                    let ((x, y, w, _), (_, _, _, h)) = (desk.window(SNAP_IDS[0]).unwrap(), desk.window(SNAP_IDS[if card { 0 } else { 2 }]).unwrap());
                    let over = |at: i32, size: u32| at + size as i32 / 2;
                    assert!(desk.desktop.hit(x + 1, over(y, h)).is_none_or(|id| !SNAP_IDS.contains(&id)), "a press goes to what is behind it");
                    path.push((x, y, w, h));
                }
            };
            path(&mut desk, &mut b.screen);
            desk.focus_app(TERMINAL_ID).unwrap();
            desk.after().unwrap();
            assert_eq!(path(&mut desk, &mut b.screen), [], "nothing moved");
            let before = b.screen.clone();
            let window = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert_eq!(desk.wakes(), None);
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(desk.wakes(), Some(desk.now + 1));
            let down = path(&mut desk, &mut b.screen);
            assert!(down.len() as u64 == wolfos_model::motion::TICKS - 1 && down[0].1 > window.1 && down.last().unwrap().3 < 60, "{down:?}");
            taskbar_button(&mut desk, 0, &mut b.screen);
            let up = path(&mut desk, &mut b.screen);
            assert!(up[0].1 > up.last().unwrap().1 && up.last().unwrap().2 + 8 > window.2, "{up:?}");
            // Nothing of it is left, once the pointer is off the button.
            aside(&mut desk, &mut b.screen);
            let other: Vec<_> = (0..1280 * 800).filter(|&i| b.screen[i] != before[i]).map(|i| (i % 1280, i / 1280)).collect();
            assert!(other.is_empty(), "{} {:?} {:?}", other.len(), other.first(), other.last());
            chord(&mut desk, &[LEFT_GUI], LEFT, &mut b.screen);
            assert!(path(&mut desk, &mut b.screen).last().unwrap().0 < 10);
            // A window that is dragged shows itself where it goes, and so do
            // all of a desktop's.
            let (x, y, ..) = desk.window(TERMINAL_ID + FRAME).unwrap();
            let mut held = 0;
            to(&mut desk, x + 100, y + 5, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(40, 60, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(path(&mut desk, &mut b.screen), []);
            chord(&mut desk, &[0xe0, LEFT_GUI], RIGHT, &mut b.screen);
            assert_eq!(path(&mut desk, &mut b.screen), []);
            // They come in from the side their desktop is at, and stand where
            // they did all the while.
            let mut sides = vec![];
            chord(&mut desk, &[0xe0, LEFT_GUI], LEFT, &mut b.screen);
            let (place, mut at) = (desk.window(TERMINAL_ID + FRAME).unwrap(), desk.now);
            assert!(desk.wakes().is_some());
            while desk.helper.sliding.is_some() {
                sides.push(desk.aside(TERMINAL_ID));
                at += 1;
                desk.step_motion(at, &mut b.screen).unwrap();
                assert_eq!(desk.window(TERMINAL_ID + FRAME).unwrap(), place);
            }
            assert!(sides[0] < 0 && sides.is_sorted() && sides.len() > 8 && desk.aside(TERMINAL_ID) == 0, "{sides:?}");
            let slid = b.screen.clone();
            desk.desktop.damage_all();
            desk.compose(&mut b.screen).unwrap();
            assert!(slid == b.screen);
            clock.set(clock.get().max(at));
            desk.tell_ticks(clock.get());
            // Where only few places are seen in the time it takes, there is
            // an outline, and then nothing.
            for level in [2, 2, 1, 1, 0, 0] {
                assert_eq!(desk.helper.motion.level(), level);
                taskbar_button(&mut desk, 0, &mut b.screen);
                assert_eq!((desk.helper.motion.carded(), desk.helper.glide.is_some()), (level == 2, level > 0));
                clock.set(clock.get() + 40);
                let now = clock.get();
                desk.step_motion(now, &mut b.screen).unwrap();
                desk.tell_ticks(now);
                assert!(desk.helper.glide.is_none() && desk.helper.veiled.is_none());
                assert!(SNAP_IDS.iter().all(|&id| desk.desktop.hidden(id) == Ok(true)));
            }
            desk.helper.motion = Pace::NEW;
            // None at all if they are not wanted.
            desk.change_setup(Setup { ease: Ease { calm: true, ..Ease::PLAIN }, ..desk.setup }).unwrap();
            assert!(read(&mut desk, "settings.conf").ends_with(b"motion=0\n"));
            taskbar_button(&mut desk, 0, &mut b.screen);
            taskbar_button(&mut desk, 0, &mut b.screen);
            assert_eq!(path(&mut desk, &mut b.screen), []);
        }

        #[test]
        fn slow_and_bounce_keys_count_as_asked() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            let line = |desk: &Desk<'_>| {
                let (row, _) = desk.term.terminal().cursor();
                latin5(&desk.term.terminal().row_text(row)).trim_end().to_string()
            };
            let mut at = 1000;
            let mut event = |desk: &mut Desk<'_>, usage: u16, down: bool, after: u64, screen: &mut dyn Output| {
                at += after;
                desk.tell_ticks(at);
                desk.held_key(facts, screen).unwrap();
                desk.key(usage, down, facts, screen).unwrap();
            };
            desk.change_setup(Setup { ease: Ease { slow: 300, ..Ease::PLAIN }, ..desk.setup }).unwrap();
            // Too short, and long enough. The desk asks to be woken when the
            // key counts, though nothing else happens, and only then.
            while desk.wakes().is_some() {
                desk.tell_ticks(desk.now + 1);
                desk.step_motion(desk.now, &mut b.screen).unwrap();
            }
            event(&mut desk, 0x04, true, 0, &mut b.screen);
            assert_eq!(desk.wakes(), Some(desk.now + 30));
            event(&mut desk, 0x04, false, 29, &mut b.screen);
            assert_eq!(desk.wakes(), None);
            event(&mut desk, 0x05, true, 1, &mut b.screen);
            event(&mut desk, 0x05, false, 30, &mut b.screen);
            assert!(line(&desk).ends_with("$ b"), "{}", line(&desk));
            desk.change_setup(Setup { ease: Ease { bounce: 600, ..Ease::PLAIN }, ..desk.setup }).unwrap();
            for after in [100, 5, 5, 59, 60] {
                event(&mut desk, 0x04, true, after, &mut b.screen);
                event(&mut desk, 0x04, false, 1, &mut b.screen);
            }
            assert!(line(&desk).ends_with("$ baa"), "{}", line(&desk));
            assert!(read(&mut desk, "settings.conf").ends_with(b"bouncekeys=600\n"));
        }

        #[test]
        fn a_notice_lights_the_edge_or_makes_a_sound() {
            use wolfos_model::comfort::Alert;
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let lit = |desk: &Desk<'_>| SNAP_IDS.iter().all(|&id| desk.desktop.hidden(id) == Ok(false));
            let mut now = 1000;
            for (alert, heard, edge, sound) in [
                (Alert::Line, true, false, false), (Alert::Flash, true, true, false), (Alert::Sound, true, false, true),
                (Alert::Sound, false, true, false), (Alert::Both, true, true, true),
            ] {
                desk.change_setup(Setup { quiet: false, ease: Ease { alert, ..Ease::PLAIN }, ..desk.setup }).unwrap();
                desk.speaker.borrow_mut().heard = heard;
                desk.tell_ticks(now);
                desk.notify(b"news").unwrap();
                assert_eq!((lit(&desk), desk.speaker.borrow().speaking()), (edge, sound), "{alert:?} {heard}");
                // Not taken away by what is typed meanwhile.
                press(&mut desk, SHIFT, &mut b.screen);
                assert_eq!(lit(&desk), edge);
                desk.after_processes(now + FLASH_TICKS, &mut b.screen).unwrap();
                assert!(!lit(&desk));
                desk.speaker.borrow_mut().stop();
                // Not disturbed, but for what must not be missed.
                desk.change_setup(Setup { quiet: true, ..desk.setup }).unwrap();
                desk.notify(b"news").unwrap();
                assert!(!lit(&desk) && !desk.speaker.borrow().speaking());
                desk.warn(b"the disk failed").unwrap();
                assert_eq!((lit(&desk), desk.speaker.borrow().speaking()), (edge, sound));
                desk.speaker.borrow_mut().stop();
                now += 2 * FLASH_TICKS;
                desk.after_processes(now, &mut b.screen).unwrap();
            }
        }

        fn panel_text(desk: &Desk<'_>) -> Vec<String> {
            (0..PANEL_ROWS).map(|n| latin5(&desk.helper.panel.terminal().row_text(n)).trim_end().to_string()).collect()
        }

        /// Programs that ask, and what was done about it.
        #[derive(Default)]
        struct Seen {
            may: Option<i64>,
            told: Option<questions::Package>,
            done: Vec<(u64, questions::Kind, bool, String)>,
        }

        #[derive(Default)]
        struct Asked(std::rc::Rc<std::cell::RefCell<Seen>>);

        impl Processes for Asked {
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn spawn_file(&mut self, _: &str, _: &str, _: &mut dyn super::super::desktop_shell::Volume, _: &[u8]) -> Result<u64, &'static str> { Err("no") }
            fn image(&self, _: &str) -> Option<&'static [u8]> { None }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> { Err("no") }
            fn set_priority(&mut self, _: u64, _: super::super::desktop_shell::Priority) -> Result<(), &'static str> { Err("no") }
            fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            fn may(&mut self, _: u64, _: &str, _: questions::Kind) -> Option<i64> { self.0.borrow().may }
            fn package_told(&mut self, _: questions::Kind, _: &str, _: &mut dyn super::super::desktop_shell::Volume) -> Result<questions::Package, i64> {
                self.0.borrow().told.ok_or(questions::EPERM)
            }
            fn answered(&mut self, question: &Question, yes: bool, path: &str, _: &mut dyn super::super::desktop_shell::Volume) -> i64 {
                self.0.borrow_mut().done.push((question.pid, question.kind, yes, path.into()));
                0
            }
        }

        #[test]
        fn only_the_person_answers_what_a_program_asks() {
            use questions::{EACCES, EAGAIN, EINVAL, Kind};
            let mut b = bufs();
            let mut procs = Asked::default();
            let seen = procs.0.clone();
            let told = || seen.borrow().done.clone();
            let set = |may| seen.borrow_mut().may = may;
            let mut desk = open!(1280, 800, b).unwrap();
            desk.set_programs(&[], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            let shown = |desk: &Desk<'_>| desk.desktop.hidden(QUESTION_ID) == Ok(false);
            let row = |desk: &Desk<'_>, n: usize| latin5(&desk.helper.question.terminal().row_text(n)).trim_end().to_string();
            assert!(!shown(&desk));
            assert_eq!(desk.ask_person(7, "get", Kind::Network, b"").unwrap(), EAGAIN);
            assert!(shown(&desk) && row(&desk, 0).contains("get: may it use the network?"));
            // The keyboard stays where it was: what is typed answers nothing.
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            press(&mut desk, LEFT, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(told().is_empty() && shown(&desk));
            // Nothing opens over it.
            desk.focus_app(MONITOR_ID).unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert_eq!(desk.desktop.order().last(), Some(QUESTION_ID));
            // A press in the moment it came up is not for it; later it is.
            let (x, y, ..) = desk.window(QUESTION_ID).unwrap();
            let (w, h) = desk.helper.question.cell();
            let size = (question_text::COLS as u32 * w + 8, question_text::ROWS as u32 * h + 8);
            assert_eq!(desk.window(QUESTION_ID), Some(((1280 - size.0 as i32) / 2, 40, size.0, size.1)));
            let button = |col: u32| (x + INPUT_MARGIN + (col * w + 2) as i32, y + INPUT_MARGIN + (7 * h + 2) as i32);
            click(&mut desk, button(4).0, button(4).1, &mut b.screen);
            assert!(told().is_empty());
            desk.tell_ticks(desk.now + QUESTION_TICKS);
            click(&mut desk, button(4).0, button(4).1 - 2 * h as i32, &mut b.screen);
            assert!(told().is_empty(), "beside the buttons");
            click(&mut desk, button(4).0, button(4).1, &mut b.screen);
            assert_eq!(told(), [(7, Kind::Network, true, "".into())]);
            assert!(!shown(&desk));
            assert_eq!(desk.ask_person(7, "get", Kind::Network, b"").unwrap(), 0);
            // By the keyboard, which starts on the button that says no.
            assert_eq!(desk.ask_person(7, "get", Kind::Camera, b"").unwrap(), EAGAIN);
            assert_eq!(desk.ask_person(8, "record", Kind::Microphone, b"").unwrap(), EAGAIN);
            desk.focus_app(TERMINAL_ID).unwrap();
            chord(&mut desk, &[LEFT_GUI], Y, &mut b.screen);
            assert_eq!(desk.focused(), Some(QUESTION_ID));
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_eq!((desk.focused(), told().len()), (Some(TERMINAL_ID), 1), "it can wait");
            chord(&mut desk, &[LEFT_GUI], Y, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(told()[1..], [(7, Kind::Camera, false, "".into())]);
            assert_eq!(desk.ask_person(7, "get", Kind::Camera, b"").unwrap(), EACCES);
            // The next is shown, and the keyboard is not on it unread.
            assert!(shown(&desk) && row(&desk, 0).contains("record: may it hear"));
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            // Allowed in WolfTerminal, the question goes.
            set(Some(0));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(!shown(&desk));
            assert_eq!(desk.ask_person(8, "record", Kind::Microphone, b"").unwrap(), 0);
            set(None);
            // A program that ends asks nothing any more.
            assert_eq!(desk.ask_person(9, "ask", Kind::Serve, b"").unwrap(), EAGAIN);
            assert!(shown(&desk));
            desk.programs_ended(9).unwrap();
            assert!(!shown(&desk));
            // A name only where one belongs, and never a path.
            for (kind, name) in [(Kind::Network, b"x".as_slice()), (Kind::Install, b""), (Kind::Install, b"../x"), (Kind::Remove, b"a/b")] {
                assert_eq!(desk.ask_person(7, "store", kind, name).unwrap(), EINVAL);
            }
            assert_eq!(told().len(), 2);
        }

        #[test]
        fn a_package_is_asked_about_with_what_it_is() {
            use questions::{EAGAIN, EPERM, Kind};
            let mut b = bufs();
            let name = |text: &str| questions::Name::new(text.as_bytes()).unwrap();
            let mut procs = Asked::default();
            let seen = procs.0.clone();
            let mut desk = open!(640, 480, b).unwrap();
            desk.set_programs(&[], &mut procs);
            desk.start(facts(), &mut b.screen).unwrap();
            // What is not a trusted package is not even asked about.
            assert_eq!(desk.ask_person(7, "store", Kind::Install, b"plot.wpkg").unwrap(), EPERM);
            assert_eq!(desk.desktop.hidden(QUESTION_ID), Ok(true));
            let plot = questions::Package { name: name("plot"), version: 0x1_0200, was: Some(0x1_0000), publisher: name("ada"), granted: 1, digest: [0; 32] };
            seen.borrow_mut().told = Some(plot);
            assert_eq!(desk.ask_person(7, "store", Kind::Install, b"plot.wpkg").unwrap(), EAGAIN);
            let rows: String = (0..4).map(|n| latin5(&desk.helper.question.terminal().row_text(n)).trim_end().to_string() + "\n").collect();
            assert!(rows.contains("plot 1.0.0 -> 1.2.0") && rows.contains("From ada") && rows.contains("read your files"), "{rows}");
            // It fits the smallest screen in any letters.
            for percent in LETTERS {
                desk.setup.letters = percent;
                desk.lay_out().unwrap();
                let (x, y, w, h) = desk.window(QUESTION_ID).unwrap();
                assert!(x >= 0 && x as u32 + w <= 640 && y as u32 + h <= 480, "{percent}: {x} {y} {w} {h}");
            }
            // Turkish at once, as all else.
            desk.setup.words = wolfos_model::speech::Language::Turkish;
            desk.show_question().unwrap();
            assert!(latin5(&desk.helper.question.terminal().row_text(0)).contains("bir program"));
            chord(&mut desk, &[LEFT_GUI], Y, &mut b.screen);
            press(&mut desk, LEFT, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(seen.borrow().done, [(7, Kind::Install, true, "data/store/plot.wpkg".into())]);
            assert_eq!(desk.ask_person(7, "store", Kind::Install, b"plot.wpkg").unwrap(), 0);
            assert_eq!(desk.ask_person(7, "store", Kind::Remove, b"plot").unwrap(), EAGAIN);
            chord(&mut desk, &[LEFT_GUI], Y, &mut b.screen);
            press(&mut desk, LEFT, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(seen.borrow().done[1].3, "plot");
        }

        #[test]
        fn notices_are_kept_in_a_panel_with_the_quick_settings() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            let bar = |desk: &Desk<'_>| latin5(&desk.status.terminal().row_text(1));
            assert_eq!(desk.helper.signs, taskbar::Signs::default());
            for n in 0..11 {
                desk.notify(format!("news {n}: something that is longer than one row of the panel has room for\r\nsecond").as_bytes()).unwrap();
            }
            desk.notify(b"the end").unwrap();
            desk.notify(b"the end").unwrap();
            assert!(bar(&desk).contains("the end") && desk.helper.signs.notices == 12);
            desk.compose(&mut b.screen).unwrap();
            let before = b.screen.clone();
            // By the keyboard, and closed with nothing done all is as it was
            // but for the sign.
            chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
            assert_eq!((desk.focused(), desk.launcher_open()), (Some(PANEL_ID), false));
            let text = panel_text(&desk);
            assert_eq!(text[0], " Quick settings");
            assert!(text[1].starts_with(" > Output volume") && text[9] == " Notices  12, new: 12" && text[10] == "   Clear all", "{text:?}");
            assert!(text[PANEL_FIRST].contains("2x the end") && text[PANEL_FIRST + 1].contains("news 10: something") && text[PANEL_FIRST + 1].ends_with('?'), "{text:?}");
            let (x, y, w, _) = desk.window(PANEL_ID).unwrap();
            assert_eq!((x + w as i32, y), (1280, BELOW_STATUS as i32));
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_eq!((desk.focused(), desk.helper.signs.notices), (Some(TERMINAL_ID), 0));
            assert!(b.screen != before);
            // The keys that change a setting do here too.
            chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
            assert!(!panel_text(&desk)[9].contains("new"));
            press(&mut desk, LEFT, &mut b.screen);
            assert_eq!(desk.audio.volume(), 95);
            assert!(panel_text(&desk)[1].contains("95%"));
            press(&mut desk, TAB, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(desk.audio.muted() && read(&mut desk, "settings.conf").windows(7).any(|part| part == b"muted=1"));
            // Down to the last notice, which is told whole.
            press(&mut desk, 0x4d, &mut b.screen);
            let text = panel_text(&desk);
            assert!(text[PANEL_FIRST + PANEL_NOTICES - 1].contains("> ") && text[PANEL_FIRST + PANEL_NOTICES..].concat().contains("news 0: something that is longer than one row"), "{text:?}");
            press(&mut desk, DELETE, &mut b.screen);
            assert_eq!(desk.helper.notices.list().len(), 11);
            // By the mouse: the sign closes and opens it, a press changes.
            let press_row = |desk: &mut Desk<'_>, row: usize, button: u8, screen: &mut dyn Output| {
                let (x, y, ..) = desk.window(PANEL_ID).unwrap();
                let mut held = 0;
                to(desk, x + 40, y + INPUT_MARGIN + row as i32 * CELL_H as i32 + 4, &mut held, screen);
                desk.pointer(0, 0, button, &mut held, screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, screen).unwrap();
            };
            click(&mut desk, 1280 - 14, 10, &mut b.screen);
            assert!(desk.helper.panel_from.is_none());
            click(&mut desk, 1280 - 14, 10, &mut b.screen);
            assert_eq!(desk.focused(), Some(PANEL_ID));
            press_row(&mut desk, 5, 1, &mut b.screen);
            assert!(desk.setup.ease.light);
            press_row(&mut desk, 5, 2, &mut b.screen);
            assert!(!desk.setup.ease.light);
            press_row(&mut desk, PANEL_FIRST, 2, &mut b.screen);
            assert_eq!((desk.helper.notices.list().len(), desk.helper.notices.list()[0].text().starts_with("news 10")), (10, true));
            press_row(&mut desk, PANEL_FIRST - 1, 1, &mut b.screen);
            assert!(desk.helper.notices.list().is_empty() && panel_text(&desk)[10] == "   There are none");
            // Not disturbed: kept, told by the sign alone, but for what must
            // not be missed.
            press_row(&mut desk, 8, 1, &mut b.screen);
            assert!(desk.setup.quiet && read(&mut desk, "settings.conf").ends_with(b"quiet=1\n"));
            press(&mut desk, ESCAPE, &mut b.screen);
            desk.notice = None;
            desk.show_status().unwrap();
            desk.notify(b"a mail").unwrap();
            assert!(!bar(&desk).contains("a mail") && desk.helper.signs.notices == 1 && desk.helper.signs.quiet);
            desk.warn(b"the disk failed").unwrap();
            assert!(bar(&desk).contains("the disk failed") && desk.helper.signs.notices == 2);
            // Another window that takes the keyboard closes it, and so does
            // the menu.
            chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
            alt_tab(&mut desk, &mut b.screen);
            assert!(desk.helper.panel_from.is_none() && desk.focused().and_then(app_of).is_some());
            chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
            wolf_button(&mut desk, &mut b.screen);
            assert!(desk.helper.panel_from.is_none() && desk.launcher_open());
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.focused().and_then(app_of).is_some());
        }

        /// What there is for the passphrase whose public key is all `n`.
        fn record(n: u8) -> Record {
            Record { cost: wolfos_model::argon2id::Cost { blocks: 64, passes: 1 }, salt: [1; 16], public: [n; 32], chip: false, spare: false }
        }

        /// Press Enter, and have what was typed give the key `n`.
        fn answer(desk: &mut Desk<'_>, typed: &str, n: u8, screen: &mut dyn Output) -> Tried {
            press(desk, ENTER_KEY, screen);
            assert_eq!(desk.to_try().map(|work| work.phrase.to_vec()), Some(typed.as_bytes().to_vec()));
            assert_eq!(desk.wakes(), Some(desk.now + 1), "trying goes on at once");
            let tried = desk.tried(record(n)).unwrap();
            desk.compose(screen).unwrap();
            tried
        }

        #[test]
        fn a_locked_desktop_shows_and_takes_nothing_but_the_passphrase() {
            const L_KEY: u16 = 0x0f;
            let mut seen: Vec<Vec<u32>> = Vec::new();
            for text in [&b"echo first secret"[..], b"ls"] {
                let mut b = bufs();
                let mut desk = open!(1280, 800, b).unwrap();
                desk.start(facts(), &mut b.screen).unwrap();
                desk.focus_app(TERMINAL_ID).unwrap();
                // Without a passphrase there is nothing to lock with.
                chord(&mut desk, &[LEFT_GUI], L_KEY, &mut b.screen);
                assert!(!desk.locked() && hint(&desk).contains("vault set"));
                desk.setup.vault = Some(record(1));
                say(&mut desk, text, &mut b.screen);
                let line = row(&desk, 1);
                chord(&mut desk, &[LEFT_GUI], L_KEY, &mut b.screen);
                assert!(desk.locked() && !desk.launcher_open());
                desk.notify(b"a letter from somebody").unwrap();
                desk.helper.questions.ask(7, questions::Name::new(text.get(..2).unwrap()).unwrap(), questions::Kind::Camera, questions::Name::EMPTY, None);
                desk.compose(&mut b.screen).unwrap();
                seen.push(b.screen.clone());
                // No shortcut, picture or button of the desktop does a thing.
                for (with, key) in [(0xe2, TAB), (LEFT_GUI, N), (LEFT_GUI, Y), (LEFT_GUI, TAB), (0xe2, F4), (0xe0, 0x06)] {
                    chord(&mut desk, &[with], key, &mut b.screen);
                }
                press(&mut desk, LEFT_GUI, &mut b.screen);
                assert_eq!(press(&mut desk, PRINT_SCREEN, &mut b.screen).action, Action::None);
                wolf_button(&mut desk, &mut b.screen);
                // Nor is a program's question answered there.
                desk.tell_ticks(desk.now + QUESTION_TICKS);
                let (x, y, _, h) = desk.window(QUESTION_ID).unwrap();
                click(&mut desk, x + 40, y + h as i32 - 2 * CELL_H as i32, &mut b.screen);
                assert_eq!(desk.helper.questions.waiting(), 1);
                assert!(desk.locked() && !desk.launcher_open() && desk.helper.view.is_none() && desk.focused() == Some(TERMINAL_ID));
                assert!(b.screen == *seen.last().unwrap());
                say(&mut desk, b"wrong one", &mut b.screen);
                assert!(b.screen != *seen.last().unwrap());
                assert_eq!(answer(&mut desk, "wrong one", 2, &mut b.screen), Tried::Wrong);
                assert!(desk.locked());
                say(&mut desk, b"right one", &mut b.screen);
                assert_eq!(answer(&mut desk, "right one", 1, &mut b.screen), Tried::Open);
                assert!(!desk.locked() && desk.focused() == Some(TERMINAL_ID));
                // Nothing typed there came here, and here it goes on.
                assert_eq!(row(&desk, 1), line);
                say(&mut desk, b"x", &mut b.screen);
                assert_eq!(row(&desk, 1), line.clone() + "x");
                let mut whole = vec![0; b.screen.len()];
                desk.desktop.damage_all();
                desk.compose(&mut whole).unwrap();
                assert!(whole == b.screen);
            }
            // Whatever was open, the locked screen is the same.
            assert!(seen[0] == seen[1]);
        }

        #[test]
        fn a_passphrase_is_chosen_kept_and_taken_back() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            let stored = |desk: &mut Desk<'_>| {
                let mut text = [0; wolf_settings::FILE_BYTES];
                let n = desk.files.read_file(wolf_settings::FILE, &mut text).unwrap_or(0);
                wolf_settings::load(&text[..n]).setup.and_then(|setup| setup.vault)
            };
            say(&mut desk, b"vault set", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(desk.asks_for() == Some(Purpose::Set(vault::Part::Nowhere)) && !desk.locked());
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.asks_for().is_none() && stored(&mut desk).is_none());
            say(&mut desk, b"vault set", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            say(&mut desk, b"a long one", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(desk.to_try().is_none());
            say(&mut desk, b"a long one", &mut b.screen);
            assert_eq!(answer(&mut desk, "a long one", 5, &mut b.screen), Tried::Keep(record(5)));
            assert!(desk.asks_for().is_none() && stored(&mut desk) == Some(record(5)));
            assert_eq!(desk.setup.vault, Some(record(5)));
            say(&mut desk, b"lock", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(desk.locked());
            say(&mut desk, b"a long one", &mut b.screen);
            answer(&mut desk, "a long one", 5, &mut b.screen);
            // A recovery key is shown until Enter, and kept only as a mark.
            say(&mut desk, b"vault recovery", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            say(&mut desk, b"a long one", &mut b.screen);
            assert_eq!(answer(&mut desk, "a long one", 5, &mut b.screen), Tried::Spare);
            let before = b.screen.clone();
            desk.show_spare(&wolfos_model::recovery_key::Spare::new([3; 16])).unwrap();
            desk.compose(&mut b.screen).unwrap();
            assert!(b.screen != before && stored(&mut desk) == Some(Record { spare: true, ..record(5) }));
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.asks_for() == Some(Purpose::Spare));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!(desk.asks_for().is_none());
            say(&mut desk, b"vault remove", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            say(&mut desk, b"not that", &mut b.screen);
            assert_eq!(answer(&mut desk, "not that", 6, &mut b.screen), Tried::Wrong);
            assert_eq!(stored(&mut desk), Some(Record { spare: true, ..record(5) }));
            say(&mut desk, b"a long one", &mut b.screen);
            assert_eq!(answer(&mut desk, "a long one", 5, &mut b.screen), Tried::Remove);
            assert!(stored(&mut desk).is_none() && desk.setup.vault.is_none());
        }

        #[test]
        fn a_desktop_with_a_passphrase_starts_locked() {
            for patient in [false, true] {
                let mut b = bufs();
                let mut desk = open!(800, 600, b).unwrap();
                let text = format!("layout=us\nspeed=1\nvault=010000010003{}{}\n{}", "01".repeat(16), "01".repeat(32), if patient { "autolock=0\n" } else { "" });
                desk.files.write_file(wolf_settings::FILE, text.as_bytes()).unwrap();
                desk.start(facts(), &mut b.screen).unwrap();
                assert!(desk.locked() != patient);
            }
        }

        /// A desktop as the next one is made: with what this one left.
        fn settings_with(n: u8) -> String {
            format!("layout=tr-q\nspeed=1\nvault=010000010003{}{}\nautolock=0\n", "01".repeat(16), format!("{n:02x}").repeat(32))
        }

        #[test]
        fn at_the_door_of_a_machine_of_several_another_person_can_be_chosen() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.files.write_file(wolf_settings::FILE, settings_with(1).as_bytes()).unwrap();
            desk.files.add_person("ada").unwrap();
            desk.files.add_person("bora").unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            // Told not to lock by itself, it does all the same here.
            assert!(desk.locked() && desk.at_door() && desk.person() == Some("Owner"));
            let first = b.screen.clone();
            // Three wrong ones, and the pause is not got around by a look at
            // somebody else.
            for _ in 0..3 {
                say(&mut desk, b"wrong one", &mut b.screen);
                answer(&mut desk, "wrong one", 2, &mut b.screen);
            }
            say(&mut desk, b"half", &mut b.screen);
            press(&mut desk, UP, &mut b.screen);
            assert_eq!(desk.next(), Some(2));
            assert_ne!(desk.files.people.tries(0), (0, 0));
            desk.helper.next = None;
            press(&mut desk, DOWN, &mut b.screen);
            assert_eq!(desk.next(), Some(1));
            desk.helper.next = None;
            desk.unlock().unwrap();
            assert_eq!(desk.files.people.tries(0), (0, 0));
            desk.compose(&mut b.screen).unwrap();
            assert!(b.screen != first);
            // Once somebody is in, theirs is the only passphrase that opens.
            desk.lock().unwrap();
            for key in [UP, DOWN, ESCAPE] {
                press(&mut desk, key, &mut b.screen);
            }
            assert!(desk.locked() && !desk.at_door() && desk.next().is_none());
            desk.unlock().unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            for (line, words) in [(&b"people"[..], "Owner, the owner (here)"), (b"vault remove", "not yours alone"), (b"people add ada", "exists"), (b"people remove bora", "in the trash"), (b"people name can", "can, the owner")] {
                say(&mut desk, line, &mut b.screen);
                press(&mut desk, ENTER_KEY, &mut b.screen);
                let shown = (0..desk.grid().1).map(|y| row(&desk, y)).collect::<String>();
                assert!(shown.contains(words), "{words}: {shown}");
            }
            assert_eq!((desk.files.people.count(), desk.asks_for()), (2, None));
            say(&mut desk, b"signout", &mut b.screen);
            assert_eq!(press(&mut desk, ENTER_KEY, &mut b.screen).action, Action::SignOut);
            desk.sign_out();
            assert_eq!(desk.next(), Some(0));
        }

        #[test]
        fn who_comes_for_the_first_time_chooses_a_passphrase_and_has_their_own_files() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.files.write_file(wolf_settings::FILE, settings_with(1).as_bytes()).unwrap();
            desk.files.add_person("ada").unwrap();
            assert_eq!(desk.files.come(1), Ok(1));
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(desk.asks_for() == Some(Purpose::Set(vault::Part::Nowhere)) && desk.at_door() && desk.setup.vault.is_none());
            // There is no way in without one.
            say(&mut desk, b"a long one", &mut b.screen);
            press(&mut desk, ESCAPE, &mut b.screen);
            assert!(desk.asks_for() == Some(Purpose::Set(vault::Part::Nowhere)) && desk.next().is_none());
            press(&mut desk, ESCAPE, &mut b.screen);
            assert_eq!(desk.next(), Some(0));
            desk.helper.next = None;
            say(&mut desk, b"a long one", &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            say(&mut desk, b"a long one", &mut b.screen);
            assert_eq!(answer(&mut desk, "a long one", 5, &mut b.screen), Tried::Keep(record(5)));
            assert!(desk.asks_for().is_none() && desk.files.exists(wolf_settings::FILE));
            // What is the machine's is the owner's to decide.
            desk.focus_app(TERMINAL_ID).unwrap();
            for line in [&b"disk format"[..], b"people add bora"] {
                say(&mut desk, line, &mut b.screen);
                press(&mut desk, ENTER_KEY, &mut b.screen);
                let shown = (0..desk.grid().1).map(|y| row(&desk, y)).collect::<String>();
                assert!(shown.contains("only_the_owner_may"), "{shown}");
                say(&mut desk, b"clear", &mut b.screen);
                press(&mut desk, ENTER_KEY, &mut b.screen);
            }
            // Away for a while, ada alone comes back; and the owner's
            // passphrase is what it was.
            desk.left_alone().unwrap();
            assert!(desk.locked() && !desk.at_door());
            assert_eq!(desk.files.come(0), Ok(0));
            assert_eq!(read(&mut desk, wolf_settings::FILE), settings_with(1).as_bytes());
        }

        /// No cipher, but nothing it turns can be read.
        struct Turned;
        impl wolfos_model::file_seal::Cipher for Turned {
            fn block(&self, _lba: u64, bytes: &mut [u8], _seal: bool) {
                bytes.iter_mut().for_each(|byte| *byte ^= 0x5a);
            }
            fn name(&self, _parent: u16, name: &mut [u8; 32], _seal: bool) {
                name.iter_mut().for_each(|byte| *byte ^= 0xa5);
            }
            fn mix_text(&self, parent: u16, place: u8, text: &[u8], into: &mut [u8; 16]) {
                let sum = text.iter().fold(u64::from(parent) + u64::from(place), |sum, &byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
                into.iter_mut().zip(sum.to_le_bytes().iter().cycle()).for_each(|(byte, own)| *byte ^= own);
            }
        }

        #[test]
        fn the_settings_show_and_change_what_the_passphrase_guards() {
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            let shown = |desk: &mut Desk<'_>| {
                desk.show_settings().unwrap();
                let mut all = Vec::new();
                desk.settings.all((b"US", b"US"), 1, desk.audio, Setup { words: Language::English, ..desk.setup }, desk.infos(), &mut |part: &[u8]| all.extend_from_slice(part));
                let all = String::from_utf8(all).unwrap();
                let first = wolf_settings::above(wolf_settings::Row::Vault(Guard::Passphrase));
                let files = wolf_settings::above(wolf_settings::Row::Vault(Guard::Files));
                let lines: Vec<_> = all.lines().collect();
                [first, first + 1, first + 2, files, first + 3].into_iter().map(|n| lines[n]).map(|line| line.trim_end().rsplit("  ").next().unwrap().trim().to_string()).collect::<Vec<_>>()
            };
            assert_eq!(shown(&mut desk), ["None", "None", "No TPM", "Not sealed", "Off"]);
            for guard in [Guard::Recovery, Guard::Chip, Guard::Files, Guard::Locks] {
                desk.settings_change(Change::Vault(guard)).unwrap();
                assert!(desk.asks_for().is_none() && desk.to_seal().is_none() && desk.setup.vault.is_none() && !desk.setup.patient);
            }
            desk.settings_change(Change::Vault(Guard::Passphrase)).unwrap();
            assert_eq!(desk.asks_for(), Some(Purpose::Set(vault::Part::Nowhere)));
            desk.helper.asking = None;
            desk.setup.vault = Some(record(1));
            assert_eq!(shown(&mut desk), ["Set", "None", "No TPM", "Not sealed", "On"]);
            desk.settings_change(Change::Vault(Guard::Locks)).unwrap();
            assert!(desk.setup.patient && shown(&mut desk)[4] == "Off");
            // Neither without a TPM nor without a disk.
            for guard in [Guard::Chip, Guard::Files] {
                desk.settings_change(Change::Vault(guard)).unwrap();
                assert!(desk.asks_for().is_none() && desk.to_seal().is_none());
            }
            desk.facts.tpm = true;
            assert_eq!(shown(&mut desk)[2], "No");
            for (guard, purpose) in [(Guard::Chip, Purpose::Replace(vault::Part::Tpm)), (Guard::Recovery, Purpose::Spare), (Guard::Passphrase, Purpose::Replace(vault::Part::Nowhere))] {
                desk.settings_change(Change::Vault(guard)).unwrap();
                assert_eq!(desk.asks_for(), Some(purpose));
                desk.helper.asking = None;
            }
            // Sealed files are opened again, and a part in the TPM stays there
            // with another passphrase.
            desk.files.give_keys(&Turned, false, false);
            desk.setup.vault = Some(Record { chip: true, spare: true, ..record(1) });
            assert_eq!(shown(&mut desk), ["Set", "There is one", "A part of it", "Being sealed", "Off"]);
            desk.settings_change(Change::Vault(Guard::Files)).unwrap();
            assert_eq!(desk.to_seal(), Some(false));
            desk.settings_change(Change::Vault(Guard::Passphrase)).unwrap();
            assert_eq!(desk.asks_for(), Some(Purpose::Replace(vault::Part::Tpm)));
        }

        #[test]
        fn sealed_files_are_there_once_the_passphrase_opened_them() {
            use wolfos_model::file_seal::{Kept, Stage};
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.setup.vault = Some(record(1));
            desk.focus_app(TERMINAL_ID).unwrap();
            let mut ask = |desk: &mut Desk<'_>, line: &[u8], words: &str| {
                say(desk, b"clear", &mut b.screen);
                press(desk, ENTER_KEY, &mut b.screen);
                say(desk, line, &mut b.screen);
                press(desk, ENTER_KEY, &mut b.screen);
                let shown = (0..desk.grid().1).map(|y| row(desk, y)).collect::<String>();
                assert!(shown.contains(words), "{words}: {shown}");
            };
            ask(&mut desk, b"vault files", "whoever has the disk reads them");
            ask(&mut desk, b"vault files on", "no disk");
            assert_eq!(desk.to_seal(), None);
            let kept = Kept::new(&[7; 32], Stage::Sealed, [1; 32], &record(1).public, &[3; 32]).unwrap();
            desk.files.keep_key(&record(1), &kept).unwrap();
            desk.files.give_keys(&Turned, false, true);
            ask(&mut desk, b"vault files", "being sealed");
            while desk.files.sealing_ended().is_none() {
                desk.files.step_seal();
            }
            ask(&mut desk, b"vault", "sees only sizes and dates");
            ask(&mut desk, b"vault remove", "it stays");
            assert_eq!(desk.asks_for(), None);
            ask(&mut desk, b"vault files off", "being opened");
            assert_eq!((desk.to_seal(), desk.to_seal()), (Some(false), None));

            // It starts again, and the settings are not what they were: the
            // record beside the key is asked for.
            desk.files.come(0).unwrap();
            desk.setup.vault = None;
            desk.meet().unwrap();
            assert!(desk.locked() && desk.at_door() && desk.files.files_locked());
            assert_eq!(desk.setup.vault, Some(record(1)));
            say(&mut desk, b"a long one", &mut b.screen);
            // As the kernel does it with the key at hand.
            desk.files.give_keys(&Turned, false, false);
            desk.let_in();
            assert_eq!(answer(&mut desk, "a long one", 1, &mut b.screen), Tried::Open);
            assert_eq!(desk.next(), Some(0));
            desk.files.come(0).unwrap();
            desk.helper.next = None;
            desk.meet().unwrap();
            assert!(!desk.locked() && desk.files.exists("hello.txt") && !desk.files.let_in);
        }

        #[test]
        fn while_another_session_waits_on_the_disk_nothing_is_written() {
            for back in [true, false] {
                let mut b = bufs();
                let mut desk = open!(800, 600, b).unwrap();
                desk.expect(record(1));
                desk.start(facts(), &mut b.screen).unwrap();
                let before = desk.files_summary();
                assert!(desk.comes_back() && desk.locked());
                chord(&mut desk, &[LEFT_GUI], SPACE, &mut b.screen);
                desk.close_files();
                desk.power_off().unwrap();
                assert_eq!((desk.files_summary(), desk.decided()), (before, None));
                if back {
                    say(&mut desk, b"proper one", &mut b.screen);
                    assert_eq!(answer(&mut desk, "proper one", 1, &mut b.screen), Tried::Open);
                    // What is shown stays until that machine is there.
                    assert!(desk.locked() && desk.decided() == Some(true));
                } else {
                    press(&mut desk, ESCAPE, &mut b.screen);
                    assert_eq!(desk.decided(), None);
                    press(&mut desk, ESCAPE, &mut b.screen);
                    assert_eq!(desk.decided(), Some(false));
                }
                assert_eq!(desk.files_summary(), before);
                desk.setup.vault = Some(record(1));
                desk.go_on_alone().unwrap();
                assert!(!desk.comes_back() && desk.locked() != back);
                assert!(desk.store_settings().is_ok() && desk.files_summary() != before);
            }
        }

        #[test]
        fn a_locked_screen_fits_and_counts_down_and_its_keys_can_be_touched() {
            for (w, h) in [(640, 480), (800, 600), (1280, 720), (1920, 1080)] {
                let mut b = bufs();
                let mut desk = open!(w, h, b).unwrap();
                desk.set_display(w.into(), h.into());
                desk.start(facts(), &mut b.screen).unwrap();
                desk.setup.vault = Some(record(1));
                desk.lock().unwrap();
                desk.compose(&mut b.screen).unwrap();
                let plain = b.screen.clone();
                for n in 0..3 {
                    say(&mut desk, b"wrong", &mut b.screen);
                    assert_eq!(answer(&mut desk, "wrong", 2, &mut b.screen), Tried::Wrong, "{n}");
                }
                let waiting = b.screen.clone();
                desk.tell_ticks(200);
                assert!(desk.step_motion(200, &mut b.screen).unwrap().is_some() && b.screen != waiting);
                say(&mut desk, b"right", &mut b.screen);
                press(&mut desk, ENTER_KEY, &mut b.screen);
                assert!(desk.to_try().is_none(), "too soon");
                desk.tell_ticks(600);
                desk.step_motion(600, &mut b.screen).unwrap();
                assert_eq!(answer(&mut desk, "right", 1, &mut b.screen), Tried::Open);
                desk.lock().unwrap();
                desk.compose(&mut b.screen).unwrap();
                assert!(b.screen == plain, "{w}x{h}");
                // A finger brings the keyboard on the screen, and it writes.
                let mut held = 0;
                to(&mut desk, 5, 5, &mut held, &mut b.screen);
                desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
                desk.finger(&mut b.screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
                assert!(desk.helper.boarded);
                let (x, y, bw, bh) = desk.window(BOARD_ID).unwrap();
                let key = screen_keys::keys(bw, bh).find(|key| key.usage == usage(b'k')).unwrap();
                click(&mut desk, x + key.x + 3, y + key.y + 3, &mut b.screen);
                while let Some((usage, down)) = desk.take_typed() {
                    desk.board_key(usage, down, facts, &mut b.screen).unwrap();
                }
                assert_eq!(answer(&mut desk, "k", 1, &mut b.screen), Tried::Open);
            }
        }

        #[test]
        fn the_panel_fits_every_screen_and_text_size() {
            for (w, h) in [(640, 480), (800, 600), (1280, 720), (1920, 1080)] {
                let mut b = bufs();
                let mut desk = open!(w, h, b).unwrap();
                desk.set_display(w.into(), h.into());
                desk.start(facts(), &mut b.screen).unwrap();
                for letters in LETTERS {
                    desk.change_setup(Setup { letters, ..desk.setup }).unwrap();
                    chord(&mut desk, &[LEFT_GUI], N, &mut b.screen);
                    let (w, h) = (desk.width, desk.height);
                    let (x, y, pw, ph) = desk.window(PANEL_ID).unwrap();
                    assert!(x >= 0 && x as u32 + pw == w && y as u32 + ph <= h - taskbar::HEIGHT, "{w}x{h} at {letters}: {x},{y} {pw}x{ph}");
                    press(&mut desk, ESCAPE, &mut b.screen);
                }
            }
        }

        #[test]
        fn windows_are_open_again_as_they_were_left() {
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((1280, 720)), [0b11, 0b11]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            choose_layout(&mut desk, "us");
            desk.change_setup(Setup { keep: true, ..desk.setup }).unwrap();
            assert!(desk.trying.is_none() && read(&mut desk, "settings.conf").ends_with(b"windows=kept\n"));
            // The editor with a file at the right, WolfFiles minimised on the
            // second desktop, the terminal large on the other screen, and no
            // monitor.
            desk.files.write_file("notes.txt", b"hello").unwrap();
            desk.focus_app(TERMINAL_ID).unwrap();
            type_line(&mut desk, b"edit notes.txt\r", &mut b.screen);
            assert_eq!((desk.focused(), desk.editor_path()), (Some(EDITOR_ID), "notes.txt"));
            chord(&mut desk, &[LEFT_GUI], RIGHT, &mut b.screen);
            desk.close(MONITOR_ID).unwrap();
            desk.launch(FILES_ID).unwrap();
            desk.resize_app(FILES_ID, 0, 70, 20).unwrap();
            desk.place(FILES_ID, 200, 90).unwrap();
            space_keys(&mut desk, DIGIT_1 + 1, true, &mut b.screen);
            desk.hide(FILES_ID).unwrap();
            space_keys(&mut desk, DIGIT_1, false, &mut b.screen);
            desk.focus_app(TERMINAL_ID).unwrap();
            chord(&mut desk, &[LEFT_GUI, SHIFT], RIGHT, &mut b.screen);
            desk.toggle_maximize(TERMINAL_ID).unwrap();
            desk.focus_app(EDITOR_ID).unwrap();
            desk.after().unwrap();
            let stand = |desk: &Desk<'_>| APPS[..5].iter().map(|&app| {
                let open = desk.running[slot(app)];
                (desk.state(app), open.then(|| (desk.window(app + FRAME), desk.size_of(app), desk.snapped(app).map(|(zone, before)| (zone, before)))))
            }).collect::<Vec<_>>();
            let was = stand(&desk);
            assert_eq!([0, 1, 2, 3, 4].map(|n| was[n].0), [State::Open, State::Closed, State::Closed, State::Away, State::Focused]);
            // Written by itself once they have stood still, and once only.
            let kept = |desk: &mut Desk<'_>| String::from_utf8(read(desk, SPACES_FILE)).unwrap();
            for now in (desk.now + 25..desk.now + 600).step_by(25) {
                desk.after_processes(now, &mut b.screen).unwrap();
            }
            let file = kept(&mut desk);
            assert!(file.contains("window=editor 0 0 ") && file.contains(" open right notes.txt\n") && file.contains("window=files 0 1 200 ") && file.ends_with("shown=00\n"), "{file}");
            desk.files.write_file(SPACES_FILE, b"").unwrap();
            for now in (desk.now + 25..desk.now + 600).step_by(25) {
                desk.after_processes(now, &mut b.screen).unwrap();
            }
            assert_eq!(kept(&mut desk), "", "nothing changed, nothing written");
            desk.power_off().unwrap();
            assert_eq!(kept(&mut desk), file);
            // As a machine that starts: the two windows it opens, on the
            // first desktop.
            let start = |desk: &mut Desk<'_>| {
                for app in [EDITOR_ID, FILES_ID, TERMINAL_ID] {
                    desk.close(app).unwrap();
                }
                desk.helper.spaces = Spaces::new();
                desk.launch(TERMINAL_ID).unwrap();
                desk.launch(MONITOR_ID).unwrap();
                desk.after().unwrap();
                desk.put_windows().unwrap();
                desk.after().unwrap();
            };
            start(&mut desk);
            assert_eq!(stand(&desk), was);
            assert_eq!((desk.editor_path(), desk.helper.spaces.of(slot(FILES_ID))), ("notes.txt", 1));
            // With one screen, and its file gone, all are still in reach.
            desk.set_screen(1, None).unwrap();
            desk.files.remove("notes.txt").unwrap();
            start(&mut desk);
            assert_eq!(stand(&desk).iter().map(|(state, _)| *state).collect::<Vec<_>>(), was.iter().map(|(state, _)| *state).collect::<Vec<_>>());
            assert_eq!((desk.editor_path(), desk.home(TERMINAL_ID).unwrap()), ("", 0));
            // Damaged lines open nothing; without any all is as ever.
            desk.files.write_file(SPACES_FILE, b"window=files 0 9 0\nwindow=terminal 9 200 16384 -16384 1 16384 open free\nshown=zz\n").unwrap();
            start(&mut desk);
            assert_eq!((desk.state(TERMINAL_ID), desk.state(FILES_ID), desk.state(MONITOR_ID)), (State::Focused, State::Closed, State::Closed));
            let (left, top, w, h) = desk.work(0);
            let (x, y, fw, fh) = desk.window(TERMINAL_ID + FRAME).unwrap();
            assert!(x >= left && y >= top && x + fw as i32 <= left + w as i32 && y + fh as i32 <= top + h as i32);
            desk.files.write_file(SPACES_FILE, b"desktop=a\n").unwrap();
            start(&mut desk);
            assert_eq!((desk.state(MONITOR_ID), desk.state(TERMINAL_ID)), (State::Focused, State::Open));
            // Switched off, the file has the desktops alone.
            desk.settings_change(Change::Keep).unwrap();
            assert_eq!(kept(&mut desk), "desktop=\n".repeat(4));
        }

        #[test]
        fn each_screen_can_show_a_desktop_of_its_own() {
            let mut b = bufs();
            let mut screens = two((1280, 720), Some((1280, 720)), [0b11, 0b11]);
            let mut desk = open!(800, 600, b).unwrap();
            desk.set_screens(&mut screens);
            desk.start(facts(), &mut b.screen).unwrap();
            let states = |desk: &Desk<'_>| [TERMINAL_ID, MONITOR_ID].map(|app| desk.state(app));
            desk.focus_app(TERMINAL_ID).unwrap();
            chord(&mut desk, &[LEFT_GUI, SHIFT], RIGHT, &mut b.screen);
            assert_eq!(desk.home(TERMINAL_ID).unwrap(), 1);
            // Together, both change.
            space_keys(&mut desk, RIGHT, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Away, State::Away]);
            space_keys(&mut desk, LEFT, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Open]);
            desk.change_setup(Setup { apart: true, ..desk.setup }).unwrap();
            assert!(desk.trying.is_none() && read(&mut desk, "settings.conf").ends_with(b"apart=1\n"));
            desk.after().unwrap();
            // Apart, only the one with the keyboard does, again and again.
            space_keys(&mut desk, RIGHT, false, &mut b.screen);
            assert_eq!((states(&desk), desk.focused()), ([State::Away, State::Open], None));
            assert!(latin5(&desk.status.terminal().row_text(1)).contains("desktop 2 of 4, screen 2"));
            space_keys(&mut desk, RIGHT, false, &mut b.screen);
            assert_eq!([0, 1].map(|n| desk.helper.spaces.now(n)), [0, 2]);
            // Its task view is on that screen, of what is there.
            task_view(&mut desk, &mut b.screen);
            assert_eq!((desk.window(VIEW_ID).unwrap().0, view_apps(&desk)), (1280, vec![]));
            press(&mut desk, DIGIT_1, &mut b.screen);
            assert_eq!((view_apps(&desk), states(&desk)), (vec![TERMINAL_ID], [State::Open, State::Open]));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            // Carried to the other screen a window is on what that shows.
            space_keys(&mut desk, DIGIT_1 + 3, true, &mut b.screen);
            assert_eq!((desk.helper.spaces.of(0), desk.state(TERMINAL_ID)), (3, State::Focused));
            chord(&mut desk, &[LEFT_GUI, SHIFT], LEFT, &mut b.screen);
            assert_eq!((desk.helper.spaces.of(0), states(&desk)), (0, [State::Focused, State::Open]));
            space_keys(&mut desk, DIGIT_1 + 1, true, &mut b.screen);
            assert_eq!([0, 1].map(|n| desk.helper.spaces.now(n)), [1, 3]);
            assert_eq!(states(&desk), [State::Focused, State::Away]);
            // Without the second screen there is one desktop, and all can be
            // reached.
            desk.set_screen(1, None).unwrap();
            desk.after().unwrap();
            assert_eq!([0, 1].map(|n| desk.helper.spaces.now(n)), [1, 1]);
            space_keys(&mut desk, LEFT, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Away, State::Focused]);
        }

        #[test]
        fn an_unsaved_text_is_asked_about_from_the_task_view() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.launch(EDITOR_ID).unwrap();
            press(&mut desk, 0x04, &mut b.screen);
            task_view(&mut desk, &mut b.screen);
            press(&mut desk, DELETE, &mut b.screen);
            assert_eq!((desk.state(EDITOR_ID), desk.helper.view.is_none()), (State::Focused, true));
            desk.hide(EDITOR_ID).unwrap();
            task_view(&mut desk, &mut b.screen);
            desk.view_choose(Some(EDITOR_ID));
            press(&mut desk, DELETE, &mut b.screen);
            assert_ne!(desk.state(EDITOR_ID), State::Minimized);
        }

        #[test]
        fn windows_are_spread_over_desktops() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let states = |desk: &Desk<'_>| [TERMINAL_ID, MONITOR_ID, FILES_ID].map(|app| desk.state(app));
            let status = |desk: &Desk<'_>, row: usize| latin5(&desk.status.terminal().row_text(row));
            assert!(!status(&desk, 0).contains("desktop"));
            let first = b.screen.clone();
            // The second one is empty; what is launched there opens there.
            space_keys(&mut desk, RIGHT, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Away, State::Away, State::Closed]);
            assert_eq!(desk.focused(), None);
            assert!(status(&desk, 1).contains("desktop 2 of 4") && status(&desk, 0).contains("desktop 2"));
            assert!(!desk.launcher_open());
            // Without a window to tell, keys and Alt-Tab do nothing.
            press(&mut desk, ENTER_KEY, &mut b.screen);
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(states(&desk), [State::Away, State::Away, State::Closed]);
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!(states(&desk), [State::Away, State::Away, State::Focused]);
            // Back, all is as it was, the keyboard and what is on top too.
            space_keys(&mut desk, LEFT, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Open, State::Away]);
            space_keys(&mut desk, LEFT, false, &mut b.screen);
            assert_eq!(desk.helper.spaces.now(0), 0);
            // A taskbar button goes where its window is.
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), states(&desk)), (1, [State::Away, State::Away, State::Focused]));
            // Taken along to the fourth, by its number.
            space_keys(&mut desk, DIGIT_1 + 3, true, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), desk.state(FILES_ID)), (3, State::Focused));
            // Minimised there it stays there, and comes back there.
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!(desk.state(FILES_ID), State::Minimized);
            space_keys(&mut desk, DIGIT_1, false, &mut b.screen);
            space_keys(&mut desk, DIGIT_1 + 3, false, &mut b.screen);
            assert_eq!(desk.state(FILES_ID), State::Minimized);
            space_keys(&mut desk, DIGIT_1, false, &mut b.screen);
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!((desk.helper.spaces.now(0), desk.state(FILES_ID)), (3, State::Focused));
            // Closed, it opens where the person is; then nothing tells of
            // desktops, and the first looks as it did.
            desk.close(FILES_ID).unwrap();
            space_keys(&mut desk, DIGIT_1, false, &mut b.screen);
            assert_eq!(states(&desk), [State::Focused, State::Open, State::Closed]);
            desk.notice = None;
            desk.show_status().unwrap();
            assert!(!status(&desk, 0).contains("desktop"));
            aside(&mut desk, &mut b.screen);
            assert!(b.screen == first);
            // The keys were nobody else's.
            assert_eq!(row(&desk, 1), "wolf:~$");
        }

        /// Where a cell of a window's text is.
        fn cell_of(desk: &Desk<'_>, app: u32, (row, col): (i32, i32), (w, h): (u32, u32)) -> (i32, i32) {
            let ((x, y, _, _), inset) = (desk.window(app).unwrap(), desk.inset(app));
            (x + inset.0 as i32 + col * w as i32 + 2, y + inset.1 as i32 + row * h as i32 + 2)
        }

        #[test]
        fn the_mouse_works_inside_the_desktops_own_windows() {
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.tell_ticks(1000);
            // WolfFiles: a press chooses, two open, and not two far apart.
            taskbar_button(&mut desk, 3, &mut b.screen);
            let size = desk.files_window.cell();
            let (x, y) = cell_of(&desk, FILES_ID, (3, 5), size);
            click(&mut desk, x, y, &mut b.screen);
            assert!(files_row(&desk, 3).starts_with(" > notes/"), "{}", files_row(&desk, 3));
            desk.tell_ticks(1000 + 50 + 1);
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!(files_row(&desk, 0), " /");
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!(files_row(&desk, 0), " /notes");
            // A third press is no second one.
            click(&mut desk, x, y, &mut b.screen);
            let (px, py) = cell_of(&desk, FILES_ID, (0, 2), size);
            click(&mut desk, px, py, &mut b.screen);
            click(&mut desk, px, py, &mut b.screen);
            assert_eq!(files_row(&desk, 0), " /");
            // hello.txt carried onto notes.
            let (fx, fy) = cell_of(&desk, FILES_ID, (4, 5), size);
            let mut held = 0;
            to(&mut desk, fx, fy, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, y - fy, 1, &mut held, &mut b.screen).unwrap();
            assert!(files_row(&desk, FILES_ROWS - 1).contains("Let go to move it into /notes."));
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert!(desk.files.exists("notes/hello.txt") && !desk.files.exists("hello.txt"));
            // Ctrl+T, Ctrl+Tab and Ctrl+W go through WolfFiles' tabs.
            for (usage, first) in [(0x17, " /        [/]"), (0x2b, "[/]        /"), (0x1a, " /")] {
                chord(&mut desk, &[LEFT_CTRL], usage, &mut b.screen);
                assert_eq!(files_row(&desk, 0).trim_end().split_whitespace().collect::<Vec<_>>(), first.split_whitespace().collect::<Vec<_>>());
            }
            // With Ctrl held one by one, and Delete is about them all.
            for row in [2, 3] {
                desk.key(LEFT_CTRL, true, facts, &mut b.screen).unwrap();
                let (x, y) = cell_of(&desk, FILES_ID, (row, 5), size);
                click(&mut desk, x, y, &mut b.screen);
                desk.key(LEFT_CTRL, false, facts, &mut b.screen).unwrap();
            }
            press(&mut desk, 0x4c, &mut b.screen);
            assert_eq!(files_row(&desk, FILES_ROWS - 1).trim_end(), " Delete 2 entries? Press Delete again.");
            press(&mut desk, 0x29, &mut b.screen);
            assert!(files_row(&desk, 2).starts_with("   docs/"), "{}", files_row(&desk, 2));
            // WolfEditor: a word by two presses, a part by a drag, typed over.
            desk.files.go_to("notes");
            desk.show_files().unwrap();
            press(&mut desk, 0x08, &mut b.screen);
            assert_eq!((desk.focused(), desk.editor_path()), (Some(EDITOR_ID), "notes/hello.txt"));
            let size = desk.editor_window.cell();
            let (x, y) = cell_of(&desk, EDITOR_ID, (1, 1), size);
            click(&mut desk, x, y, &mut b.screen);
            click(&mut desk, x, y, &mut b.screen);
            press(&mut desk, 0x4c, &mut b.screen);
            assert!(editor_row(&desk, 1).starts_with(" from WolfFS."), "{}", editor_row(&desk, 1));
            to(&mut desk, x, y, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(4 * size.0 as i32, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            desk.pointer(9, 0, 0, &mut held, &mut b.screen).unwrap();
            press(&mut desk, 0x4c, &mut b.screen);
            assert!(editor_row(&desk, 1).starts_with("  WolfFS."), "{}", editor_row(&desk, 1));
            // WolfSettings: the pointer's speed chosen, raised and put back.
            taskbar_button(&mut desk, 2, &mut b.screen);
            let size = desk.settings_window.cell();
            let at = (0..30).find(|&row| latin5(&desk.settings_window.terminal().row_text(row)).contains("Pointer speed")).unwrap();
            let (x, y) = cell_of(&desk, SETTINGS_ID, (at as i32, wolf_settings::SIDE as i32 + 5), size);
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!(desk.speed(), 1);
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!(desk.speed(), 2);
            for buttons in [2, 0] {
                desk.pointer(0, 0, buttons, &mut held, &mut b.screen).unwrap();
            }
            assert_eq!(desk.speed(), 1);
            // WolfMonitor's heading turns its pages.
            taskbar_button(&mut desk, 1, &mut b.screen);
            let (x, y) = cell_of(&desk, MONITOR_ID, (0, 3), desk.monitor.cell());
            click(&mut desk, x, y, &mut b.screen);
            assert_eq!(desk.monitor_page, 1);
            for buttons in [2, 0] {
                desk.pointer(0, 0, buttons, &mut held, &mut b.screen).unwrap();
            }
            assert_eq!(desk.monitor_page, 0);
        }

        fn files_row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.files_window.terminal().row_text(row))
        }

        #[test]
        fn wolffiles_browses_wolffs_and_reads_checked_files() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.state(FILES_ID), State::Closed);
            // Its taskbar button, the fourth, launches it.
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!(desk.state(FILES_ID), State::Focused);
            assert_eq!(files_row(&desk, 0), " /");
            assert!(files_row(&desk, 1).starts_with(" WolfFS gen "), "{}", files_row(&desk, 1));
            assert!(files_row(&desk, 2).starts_with(" > docs/"));
            assert!(files_row(&desk, 4).starts_with("   hello.txt"));
            // Keys reach WolfFiles, not the shell: into docs, onto readme.txt.
            press(&mut desk, ENTER_KEY, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            assert_eq!(files_row(&desk, 0), " /docs");
            assert_eq!(desk.files_opened(), (0, 0));
            press(&mut desk, ENTER_KEY, &mut b.screen);
            let readme = wolf_files::SEED[2].1.unwrap();
            assert_eq!(desk.files_opened(), (1, readme.len()));
            let mut path = [0u8; wolf_files::PATH_BYTES];
            assert_eq!(desk.files_path(&mut path), "docs/readme.txt");
            assert!(files_row(&desk, 2).starts_with(" WolfOS: an independent operating system"));
            assert_eq!(row(&desk, 1), "wolf:~$");
            // Back at the root, Delete twice with Shift deletes hello.txt from
            // WolfFS.
            let before = desk.files_summary().unwrap();
            press(&mut desk, 0x2a, &mut b.screen);
            press(&mut desk, 0x2a, &mut b.screen);
            press(&mut desk, 0x52, &mut b.screen);
            desk.key(SHIFT, true, facts, &mut b.screen).unwrap();
            press(&mut desk, 0x4c, &mut b.screen);
            assert!(files_row(&desk, FILES_ROWS - 1).contains("Delete for good: hello.txt? Press Delete again."));
            assert_eq!(desk.files_summary(), Some(before));
            press(&mut desk, 0x4c, &mut b.screen);
            desk.key(SHIFT, false, facts, &mut b.screen).unwrap();
            let after = desk.files_summary().unwrap();
            assert!(after.0 > before.0 && after.1 == before.1 - 1, "{before:?} {after:?}");
            assert!(files_row(&desk, FILES_ROWS - 1).contains("Deleted."));
            // Without it notes goes to the trash, as the shell says too, which
            // empties it: by steps, shown as the desktop goes on.
            press(&mut desk, 0x4c, &mut b.screen);
            press(&mut desk, 0x4c, &mut b.screen);
            assert!(files_row(&desk, FILES_ROWS - 1).contains("In the trash (T)."));
            alt_tab(&mut desk, &mut b.screen);
            type_line(&mut desk, b"trash\r", &mut b.screen);
            assert!((0..ROWS).any(|at| row(&desk, at) == "  notes  from /notes"));
            assert!(!desk.checking());
            type_line(&mut desk, b"trash empty\r", &mut b.screen);
            let mut steps = 0;
            while desk.checking() {
                desk.go_on(facts, &mut b.screen).unwrap();
                steps += 1;
                assert!(steps < 20);
            }
            // today.txt was in it; folders are not counted.
            assert_eq!(desk.files_summary().unwrap().1, after.1 - 1);
            assert!(files_row(&desk, FILES_ROWS - 1).contains("The trash is empty."));
            taskbar_button(&mut desk, 3, &mut b.screen);
            // Closed and launched again, it starts at the root.
            frame_button(&mut desk, FILES_ID, CLOSE, &mut b.screen);
            assert_eq!(desk.state(FILES_ID), State::Closed);
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..3 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.state(FILES_ID), State::Focused);
            assert_eq!(files_row(&desk, 0), " /");
            // Alt-Tab includes it.
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(TERMINAL_ID));
            alt_tab(&mut desk, &mut b.screen);
            alt_tab(&mut desk, &mut b.screen);
            assert_eq!(desk.focused(), Some(FILES_ID));
        }

        fn editor_row(desk: &Desk<'_>, row: usize) -> String {
            latin5(&desk.editor_window.terminal().row_text(row))
        }

        /// A key pressed with Left Ctrl held.
        fn ctrl(desk: &mut Desk<'_>, usage: u16, screen: &mut dyn Output) {
            desk.key(0xe0, true, facts, screen).unwrap();
            press(desk, usage, screen);
            desk.key(0xe0, false, facts, screen).unwrap();
        }

        fn read(desk: &mut Desk<'_>, path: &str) -> Vec<u8> {
            let mut out = vec![0u8; 8192];
            let n = desk.read_file(path, &mut out).unwrap();
            out.truncate(n);
            out
        }

        const KEY_E: u16 = 0x08;
        const KEY_S: u16 = 0x16;
        const ESCAPE_KEY: u16 = 0x29;

        #[test]
        fn wolfeditor_opens_from_wolffiles_and_saves_through_wolffs() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            taskbar_button(&mut desk, 3, &mut b.screen);
            // docs/readme.txt, then E: WolfEditor opens it, focused.
            press(&mut desk, ENTER_KEY, &mut b.screen);
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, KEY_E, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Focused);
            assert_eq!(desk.editor_path(), "docs/readme.txt");
            assert!(editor_row(&desk, 0).starts_with(" docs/readme.txt"), "{}", editor_row(&desk, 0));
            assert!(editor_row(&desk, 1).starts_with("WolfOS: an independent"));
            // Typing goes to the editor: the text and its title change.
            press(&mut desk, usage(b'x'), &mut b.screen);
            assert!(editor_row(&desk, 0).starts_with(" docs/readme.txt *"));
            assert!(editor_row(&desk, 1).starts_with("xWolfOS:"));
            assert_eq!(row(&desk, 1), "wolf:~$");
            // Ctrl+S writes the whole text in one WolfFS transaction.
            let before = desk.files_summary().unwrap();
            ctrl(&mut desk, KEY_S, &mut b.screen);
            let readme = wolf_files::SEED[2].1.unwrap();
            assert_eq!(desk.editor_saves(), (1, readme.len() + 1));
            let after = desk.files_summary().unwrap();
            assert!(after.0 > before.0 && after.1 == before.1, "{before:?} {after:?}");
            let mut saved = b"x".to_vec();
            saved.extend_from_slice(readme);
            assert_eq!(read(&mut desk, "docs/readme.txt"), saved);
            assert!(editor_row(&desk, EDITOR_ROWS - 1).contains("Saved."));
            // Unsaved again: Escape asks, the close button asks too, then
            // the second press closes without writing.
            press(&mut desk, usage(b'y'), &mut b.screen);
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Focused);
            assert!(editor_row(&desk, EDITOR_ROWS - 1).contains("Unsaved changes"));
            frame_button(&mut desk, EDITOR_ID, CLOSE, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            assert_eq!(read(&mut desk, "docs/readme.txt"), saved);
            assert_eq!(desk.editor_saves().0, 1);
            assert_eq!(desk.focused(), Some(FILES_ID));
        }

        #[test]
        fn wolfeditor_keeps_unsaved_text_and_names_new_files() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 3, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            press(&mut desk, KEY_E, &mut b.screen);
            assert_eq!(desk.editor_path(), "docs/keys.txt");
            press(&mut desk, usage(b'z'), &mut b.screen);
            // Another file asked for while this one is unsaved: it stays.
            alt_tab(&mut desk, &mut b.screen);
            while desk.focused() != Some(FILES_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            press(&mut desk, DOWN_KEY, &mut b.screen);
            press(&mut desk, KEY_E, &mut b.screen);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
            assert_eq!(desk.editor_path(), "docs/keys.txt");
            assert!(editor_row(&desk, EDITOR_ROWS - 1).contains("Save (Ctrl+S) or close this file first."));
            assert!(editor_row(&desk, 1).starts_with("zAlt-Tab"));
            // Escape twice drops the change; the file is as it was.
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            assert_eq!(read(&mut desk, "docs/keys.txt"), wolf_files::SEED[3].1.unwrap());
            // Launched alone it starts empty; Ctrl+S names the new file.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..4 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Focused);
            assert!(editor_row(&desk, 0).starts_with(" (no file)"), "{}", editor_row(&desk, 0));
            for c in *b"hi" {
                press(&mut desk, usage(c), &mut b.screen);
            }
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(desk.editor_path(), "untitled.txt");
            assert_eq!(read(&mut desk, "untitled.txt"), "hı".as_bytes(), "Turkish Q types a dotless i");
            // A second new text takes the next free name.
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..4 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            press(&mut desk, usage(b'a'), &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(desk.editor_path(), "untitled2.txt");
            assert_eq!(desk.editor_saves().0, 2);
        }

        #[test]
        fn a_new_file_named_in_wolffiles_opens_in_wolfeditor() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            taskbar_button(&mut desk, 3, &mut b.screen);
            // F asks for a name, typed on WolfFiles' US layout.
            press(&mut desk, 0x09, &mut b.screen);
            for c in *b"todo" {
                press(&mut desk, usage(c), &mut b.screen);
            }
            press(&mut desk, 0x37, &mut b.screen);
            for c in *b"txt" {
                press(&mut desk, usage(c), &mut b.screen);
            }
            assert!(files_row(&desk, FILES_ROWS - 1).contains("todo.txt"), "{}", files_row(&desk, FILES_ROWS - 1));
            let before = desk.files_summary().unwrap();
            press(&mut desk, ENTER_KEY, &mut b.screen);
            // Created empty in one transaction, then opened to edit.
            assert_eq!(desk.files_summary().unwrap().1, before.1 + 1);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
            assert_eq!(desk.editor_path(), "todo.txt");
            assert_eq!(read(&mut desk, "todo.txt"), b"");
            // The editor types on the desktop's layout, Turkish Q.
            for c in *b"wolf" {
                press(&mut desk, usage(c), &mut b.screen);
            }
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(read(&mut desk, "todo.txt"), b"wolf");
            assert_eq!(desk.editor_saves(), (1, 4));
        }

        #[test]
        fn wolfmonitor_follows_interrupts_wolffs_and_open_apps() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let (_, files, _) = desk.files_summary().unwrap();
            let total = desk.files.capacity_kib();
            desk.sample(facts(), (40, 9), &mut b.screen).unwrap().expect("the monitor repainted");
            assert_eq!(mon_row(&desk, 8), " Key, mouse IRQ 40, 9");
            assert!(mon_row(&desk, 9).starts_with(" WolfFS (RAM)  "), "{}", mon_row(&desk, 9));
            assert!(mon_row(&desk, 9).ends_with(&format!(" of {total} KiB")), "{}", mon_row(&desk, 9));
            assert!(mon_row(&desk, 10).starts_with(&format!(" Files, gen    {files}, ")));
            assert_eq!(mon_row(&desk, 11), " Apps open     2 of 5");
            // A new file and a launch show at the next sample.
            desk.files.write_file("new.txt", &[b'x'; 2048]).unwrap();
            taskbar_button(&mut desk, 3, &mut b.screen);
            let mut more = facts();
            more.allocated_frames += 512;
            desk.sample(more, (41, 12), &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 8), " Key, mouse IRQ 41, 12");
            assert!(mon_row(&desk, 10).starts_with(&format!(" Files, gen    {}, ", files + 1)));
            assert_eq!(mon_row(&desk, 11), " Apps open     3 of 5");
            assert!(mon_row(&desk, 1).starts_with(&format!(" Memory free   {} of", free_mib(&more))));
        }

        /// Type ASCII on the US layout: a-z, digits, space, `/`, `.`, Enter.
        fn type_us(desk: &mut Desk<'_>, text: &str, screen: &mut dyn Output) {
            for c in text.bytes() {
                let code = match c {
                    b'1'..=b'9' => 0x1e + u16::from(c - b'1'),
                    b'0' => 0x27,
                    b'/' => 0x38,
                    b'.' => 0x37,
                    _ => usage(c),
                };
                press(desk, code, screen);
            }
        }

        #[test]
        fn a_program_saves_in_its_own_folder_and_wolffiles_follows() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert!(!desk.is_folder("data/note"));
            desk.make_folder("data").unwrap();
            desk.make_folder("data/note").unwrap();
            assert_eq!(desk.make_folder("data/note"), Err(wolf_files::Error::AlreadyExists));
            assert!(desk.is_folder("data/note"));
            let before = desk.files_summary().unwrap().1;
            desk.write_file("data/note/note.txt", b"hello wolf\n").unwrap();
            desk.files_changed().unwrap();
            assert_eq!(desk.files_summary().unwrap().1, before + 1);
            assert_eq!(read(&mut desk, "data/note/note.txt"), b"hello wolf\n");
            assert!(!desk.is_folder("data/note/note.txt"));
        }

        #[test]
        fn programs_list_folders_first_and_disk_format_moves_wolffiles_to_the_spare_disk() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.make_folder("data").unwrap();
            desk.make_folder("data/zeta").unwrap();
            desk.write_file("data/alpha.txt", b"a").unwrap();
            desk.make_folder("data/beta").unwrap();
            let mut listed = Vec::new();
            desk.list_folder("data", &mut |name, dir| listed.push((name.to_string(), dir))).unwrap();
            assert_eq!(listed, [("beta".into(), true), ("zeta".into(), true), ("alpha.txt".into(), false)]);
            assert!(desk.list_folder("data/alpha.txt", &mut |_, _| panic!("a file has no entries")).is_err());
            // WolfFiles starts in memory; `disk format` takes the blank disk.
            assert!(!desk.files_on_disk());
            let bytes: &'static mut [u8] = Box::leak(vec![0u8; 4096 * 512].into_boxed_slice());
            desk.set_spare_disk(Box::leak(Box::new(wolf_files::RamDisk::new(bytes))));
            type_us(&mut desk, "layout us\r", &mut b.screen);
            type_us(&mut desk, "disk format\r", &mut b.screen);
            assert!(desk.files_on_disk());
        }

        thread_local! {
            /// How far the disk of the test below says it is.
            static REACHED: core::cell::Cell<Progress> = const { core::cell::Cell::new(Progress { given: 0, kept: 0, failed: false }) };
        }

        struct Behind(wolf_files::RamDisk<'static>);
        impl wolf_files::Disk for Behind {
            fn block_size(&self) -> usize {
                self.0.block_size()
            }
            fn blocks(&self) -> u64 {
                self.0.blocks()
            }
            fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), wolf_files::wolffs::IoError> {
                self.0.read(lba, block)
            }
            fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), wolf_files::wolffs::IoError> {
                self.0.write(lba, block)
            }
            fn flush(&mut self) -> Result<(), wolf_files::wolffs::IoError> {
                Ok(())
            }
            fn progress(&self) -> Progress {
                REACHED.get()
            }
        }

        #[test]
        fn a_disk_that_was_cut_off_is_read_as_the_desktop_goes_on_and_one_line_tells() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let bytes: &'static mut [u8] = Box::leak(vec![0u8; 4096 * 512].into_boxed_slice());
            let raw: *const [u8] = bytes;
            desk.set_spare_disk(Box::leak(Box::new(Behind(wolf_files::RamDisk::new(bytes)))));
            type_us(&mut desk, "layout us\r", &mut b.screen);
            type_us(&mut desk, "disk format\r", &mut b.screen);
            desk.files.write_file("a.txt", &[7; 40_000]).unwrap();
            assert!(desk.files.room(1, 40_000));
            // What the disk has if the power goes now, and after `close_files`.
            // SAFETY: nothing writes to the disk as this copies it.
            let copy = || unsafe { (*raw).to_vec() };
            let cut = copy();
            desk.close_files();
            let closed = copy();
            let mut found = |mut disk: Vec<u8>, damaged: bool| {
                if damaged {
                    let at = disk.windows(600).position(|bytes| bytes == [7; 600]).unwrap();
                    disk[at] = 8;
                }
                let disk = wolf_files::RamDisk::new(Box::leak(disk.into_boxed_slice()));
                assert!(desk.files.use_disk(Box::leak(Box::new(Behind(disk)))).is_ok());
                for _ in 0..1000 {
                    desk.go_on(facts, &mut b.screen).unwrap();
                    if let Some(report) = desk.check_report() {
                        let line = String::from_utf8_lossy(desk.notice.as_ref().unwrap().0.as_bytes()).to_string();
                        // Read to the end: the next round has nothing to do.
                        desk.go_on(facts, &mut b.screen).unwrap();
                        assert!(!desk.checking());
                        return Some((report.unwrap().bad, line));
                    }
                }
                None
            };
            let (bad, line) = found(cut.clone(), false).unwrap();
            assert!(bad == 0 && line.contains("WolfOS was cut off: 1 files checked, all whole"), "{line}");
            let (bad, line) = found(cut, true).unwrap();
            assert!(bad == 1 && line.contains("1 of 1 files are damaged"), "{line}");
            assert_eq!(found(closed, false), None);
        }

        #[test]
        fn windows_tell_what_waits_for_the_disk_and_the_session_ends_after_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            assert_eq!(desk.progress(), None);
            let bytes: &'static mut [u8] = Box::leak(vec![0u8; 4096 * 512].into_boxed_slice());
            desk.set_spare_disk(Box::leak(Box::new(Behind(wolf_files::RamDisk::new(bytes)))));
            type_us(&mut desk, "layout us\r", &mut b.screen);
            type_us(&mut desk, "disk format\r", &mut b.screen);
            let reach = |given, kept, failed| REACHED.set(Progress { given, kept, failed });
            macro_rules! go_on {
                () => {
                    desk.go_on(facts, &mut b.screen).unwrap().map(|out| out.action)
                };
            }
            assert_eq!(go_on!(), None);
            // Saved, but only in memory; then on the disk.
            type_us(&mut desk, "edit x.txt\r", &mut b.screen);
            type_us(&mut desk, "hi", &mut b.screen);
            reach(5, 3, false);
            assert_eq!(desk.progress(), Some(REACHED.get()));
            ctrl(&mut desk, KEY_S, &mut b.screen);
            let note = |desk: &Desk<'_>| editor_row(desk, EDITOR_ROWS - 1);
            assert!(note(&desk).contains("Saving: not on the disk yet."), "{}", note(&desk));
            assert_eq!(go_on!(), Some(Action::None));
            assert!(files_row(&desk, 1).contains("Disk, saving"), "{}", files_row(&desk, 1));
            reach(6, 5, false);
            go_on!();
            assert!(note(&desk).contains("Saved."), "{}", note(&desk));
            assert_eq!(go_on!(), None);
            // The disk fails before it has the next: the text is unsaved again.
            type_us(&mut desk, "x", &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            reach(6, 5, true);
            go_on!();
            assert!(note(&desk).contains("NOT saved: the disk failed."), "{}", note(&desk));
            assert!(editor_row(&desk, 0).contains("x.txt *"));
            assert!(files_row(&desk, 1).contains("Disk FAILED"), "{}", files_row(&desk, 1));

            // Leaving waits for the disk, and does not go on by itself without it.
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            reach(8, 7, false);
            let halt = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                type_us(desk, "halt", screen);
                desk.key(ENTER_KEY, true, facts, screen).unwrap().action
            };
            assert_eq!(halt(&mut desk, &mut b.screen), Action::None);
            desk.key(ENTER_KEY, false, facts, &mut b.screen).unwrap();
            assert!(desk.leaving());
            go_on!();
            assert_eq!(go_on!(), None);
            reach(8, 8, false);
            assert_eq!(go_on!(), Some(Action::Halt));
            assert!(!desk.leaving());
            reach(9, 8, false);
            assert_eq!(halt(&mut desk, &mut b.screen), Action::None);
            desk.key(ENTER_KEY, false, facts, &mut b.screen).unwrap();
            reach(9, 8, true);
            assert_eq!(go_on!(), Some(Action::None));
            assert!(!desk.leaving());
            // Told once, they may.
            assert_eq!(halt(&mut desk, &mut b.screen), Action::Halt);
            // The machine's own button waits for the disk just so.
            reach(10, 9, false);
            assert_eq!(desk.power_off().unwrap().action, Action::None);
            assert!(desk.leaving());
            reach(10, 10, false);
            assert_eq!(go_on!(), Some(Action::Poweroff));
            assert_eq!(desk.power_off().unwrap().action, Action::Poweroff);
        }

        #[test]
        fn ctrl_v_in_wolfterminal_pastes_wolfeditors_clipboard_without_running_it() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            type_us(&mut desk, "layout us\r", &mut b.screen);
            // Nothing copied yet: Ctrl+V adds nothing.
            ctrl(&mut desk, 0x19, &mut b.screen);
            type_us(&mut desk, "edit clip.txt\r", &mut b.screen);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
            type_us(&mut desk, "echo pasted ok", &mut b.screen);
            // Shift+Home selects the line; Ctrl+C copies it.
            desk.key(0xe1, true, facts, &mut b.screen).unwrap();
            press(&mut desk, 0x4a, &mut b.screen);
            desk.key(0xe1, false, facts, &mut b.screen).unwrap();
            ctrl(&mut desk, 0x06, &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            let commands = desk.commands;
            ctrl(&mut desk, 0x19, &mut b.screen);
            // The text is on the line, and nothing ran.
            assert_eq!(desk.commands, commands);
            assert_eq!(desk.shell.line(), b"echo pasted ok");
            press(&mut desk, ENTER_KEY, &mut b.screen);
            let shown: Vec<String> = (0..ROWS).map(|r| row(&desk, r)).collect();
            assert!(shown.iter().any(|r| r == "pasted ok"), "{shown:?}");
        }

        #[test]
        fn what_one_application_copies_another_pastes() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            type_us(&mut desk, "layout us\r", &mut b.screen);
            // A word of the shell's line, copied, is a folder's name.
            type_us(&mut desk, "echo report", &mut b.screen);
            for usage in [0xe0, 0xe1] {
                desk.key(usage, true, facts, &mut b.screen).unwrap();
            }
            press(&mut desk, 0x50, &mut b.screen);
            for usage in [0xe1, 0xe0] {
                desk.key(usage, false, facts, &mut b.screen).unwrap();
            }
            ctrl(&mut desk, 0x06, &mut b.screen);
            assert_eq!(desk.shell.line(), b"echo report");
            taskbar_button(&mut desk, 3, &mut b.screen);
            assert_eq!(desk.focused(), Some(FILES_ID));
            press(&mut desk, 0x11, &mut b.screen);
            ctrl(&mut desk, 0x19, &mut b.screen);
            let last = files_row(&desk, FILES_ROWS - 1);
            assert!(last.starts_with(" New folder: report"), "{last}");
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert!((0..FILES_ROWS).any(|r| files_row(&desk, r).contains("report/")));
        }

        #[test]
        fn shell_file_commands_change_wolffs_and_open_wolfeditor() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            type_us(&mut desk, "layout us\r", &mut b.screen);
            assert_eq!(desk.layout(), KeyLayout::Us);
            // WolfFiles open in a folder the shell will remove.
            taskbar_button(&mut desk, 3, &mut b.screen);
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(files_row(&desk, 0), " /docs");
            alt_tab(&mut desk, &mut b.screen);
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            let before = desk.files_summary().unwrap();
            type_us(&mut desk, "mkdir work\r", &mut b.screen);
            type_us(&mut desk, "cd work\r", &mut b.screen);
            type_us(&mut desk, "touch todo.txt\r", &mut b.screen);
            type_us(&mut desk, "cp todo.txt copy.txt\r", &mut b.screen);
            assert!(desk.files.entry("work").unwrap().is_dir());
            assert_eq!(read(&mut desk, "work/copy.txt"), b"");
            assert_eq!(desk.files_summary().unwrap().1, before.1 + 2);
            // ls shows them, folders first, with sizes.
            type_us(&mut desk, "ls\r", &mut b.screen);
            let shown: Vec<String> = (0..ROWS).map(|r| row(&desk, r)).collect();
            assert!(shown.iter().any(|r| r == "  copy.txt  0 B"), "{shown:?}");
            assert!(shown.iter().any(|r| r == "  todo.txt  0 B"), "{shown:?}");
            // edit opens the file in WolfEditor; saving goes through WolfFS.
            type_us(&mut desk, "edit todo.txt\r", &mut b.screen);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
            assert_eq!(desk.editor_path(), "work/todo.txt");
            type_us(&mut desk, "milk", &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(read(&mut desk, "work/todo.txt"), b"milk");
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            // A new name opens empty; saving creates it.
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            type_us(&mut desk, "edit new.txt\r", &mut b.screen);
            assert_eq!((desk.editor_path(), desk.focused()), ("work/new.txt", Some(EDITOR_ID)));
            assert!(!desk.files.exists("work/new.txt"));
            type_us(&mut desk, "x", &mut b.screen);
            ctrl(&mut desk, KEY_S, &mut b.screen);
            assert_eq!(read(&mut desk, "work/new.txt"), b"x");
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            // WolfFiles showed docs: moved, it follows; removed, it goes home.
            type_us(&mut desk, "mv /docs /work\r", &mut b.screen);
            assert!(desk.files.entry("work/docs/readme.txt").is_some());
            assert_eq!(files_row(&desk, 0), " /work/docs");
            type_us(&mut desk, "rm /work/docs\r", &mut b.screen);
            assert!((0..ROWS).any(|r| row(&desk, r) == "rm: not_empty"));
            type_us(&mut desk, "rm docs/readme.txt\r", &mut b.screen);
            type_us(&mut desk, "rm docs/keys.txt\r", &mut b.screen);
            type_us(&mut desk, "rm docs\r", &mut b.screen);
            assert!(desk.files.entry("work/docs").is_none());
            assert_eq!(files_row(&desk, 0), " /");
            assert_eq!(desk.commands, 13);
        }

        /// A key pressed with a modifier held.
        fn with(desk: &mut Desk<'_>, modifier: u16, usage: u16, screen: &mut dyn Output) {
            desk.key(modifier, true, facts, screen).unwrap();
            press(desk, usage, screen);
            desk.key(modifier, false, facts, screen).unwrap();
        }

        #[test]
        fn window_shortcuts_close_maximise_restore_and_minimise() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let before = desk.grid();
            // Left GUI+Up maximises WolfTerminal; again does nothing more.
            with(&mut desk, LEFT_GUI, 0x52, &mut b.screen);
            assert!(desk.maximized());
            with(&mut desk, LEFT_GUI, 0x52, &mut b.screen);
            assert!(desk.maximized());
            // Left GUI+Down restores it, then minimises it.
            with(&mut desk, LEFT_GUI, 0x51, &mut b.screen);
            assert_eq!((desk.maximized(), desk.grid()), (false, before));
            assert!(!desk.launcher_open(), "a shortcut is not a tap of Left GUI");
            with(&mut desk, LEFT_GUI, 0x51, &mut b.screen);
            assert_eq!(desk.state(TERMINAL_ID), State::Minimized);
            // The terminal saw none of it.
            assert_eq!(row(&desk, 1), "wolf:~$");
            // Alt+F4 closes the focused application; WolfEditor with
            // unsaved text asks first, then closes.
            taskbar_button(&mut desk, 2, &mut b.screen);
            assert_eq!(desk.focused(), Some(SETTINGS_ID));
            with(&mut desk, LEFT_ALT, 0x3d, &mut b.screen);
            assert_eq!(desk.state(SETTINGS_ID), State::Closed);
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..4 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.focused(), Some(EDITOR_ID));
            press(&mut desk, usage(b'a'), &mut b.screen);
            with(&mut desk, LEFT_ALT, 0x3d, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Focused);
            assert!(editor_row(&desk, EDITOR_ROWS - 1).contains("Unsaved changes"));
            with(&mut desk, LEFT_ALT, 0x3d, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            // With the launcher open, the shortcuts leave it alone.
            press(&mut desk, LEFT_GUI, &mut b.screen);
            assert!(desk.launcher_open());
            with(&mut desk, LEFT_ALT, 0x3d, &mut b.screen);
            assert!(desk.launcher_open());
        }

        #[test]
        fn wolfeditor_maximises_resizes_and_lays_its_text_out_again() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            press(&mut desk, LEFT_GUI, &mut b.screen);
            for _ in 0..4 {
                press(&mut desk, DOWN_KEY, &mut b.screen);
            }
            press(&mut desk, ENTER_KEY, &mut b.screen);
            assert_eq!(desk.editor_window.grid(), (EDITOR_COLS, EDITOR_ROWS));
            // A line longer than the first grid.
            for _ in 0..90 {
                press(&mut desk, usage(b'w'), &mut b.screen);
            }
            assert_eq!(editor_row(&desk, 1).trim_end().len(), EDITOR_COLS);
            // Its maximise button fills the work area; the line shows whole.
            frame_button(&mut desk, EDITOR_ID, MAXIMIZE, &mut b.screen);
            let (cols, rows) = desk.editor_window.grid();
            assert!(cols > 90 && rows > EDITOR_ROWS, "{cols}x{rows}");
            assert_eq!(editor_row(&desk, 1).trim_end(), "w".repeat(90));
            assert!(editor_row(&desk, 0).starts_with(" (no file) *"));
            // Left GUI+Down puts it back where and as large as it was.
            let (fx, fy, _, _) = desk.window(EDITOR_ID + FRAME).unwrap();
            assert_eq!((fx, fy), (0, BELOW_STATUS as i32));
            with(&mut desk, LEFT_GUI, 0x51, &mut b.screen);
            assert_eq!(desk.editor_window.grid(), (EDITOR_COLS, EDITOR_ROWS));
            // Its grip drags it smaller; closed and launched again it is
            // back at its first size.
            let (gx, gy, gw, gh) = desk.window(EDITOR_ID + FRAME).unwrap();
            let mut held = 0;
            to(&mut desk, gx + gw as i32 - 3, gy + gh as i32 - 2, &mut held, &mut b.screen);
            desk.pointer(0, 0, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(-120, -60, 1, &mut held, &mut b.screen).unwrap();
            desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            assert_eq!(desk.editor_window.grid(), (EDITOR_COLS - 20, EDITOR_ROWS - 6));
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            press(&mut desk, ESCAPE_KEY, &mut b.screen);
            assert_eq!(desk.state(EDITOR_ID), State::Closed);
            assert_eq!(desk.editor_window.grid(), (EDITOR_COLS, EDITOR_ROWS));
        }

        #[test]
        fn untitled_names_count_up() {
            let mut out = [0u8; 24];
            for (n, name) in [(1, "untitled.txt"), (2, "untitled2.txt"), (10, "untitled10.txt"), (99, "untitled99.txt")] {
                let len = untitled(n, &mut out);
                assert_eq!(&out[..len], name.as_bytes());
            }
        }

        #[test]
        fn a_long_session_scrolls_instead_of_failing() {
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            for _ in 0..12 {
                assert_eq!(type_line(&mut desk, b"status\r", &mut b.screen).ran, None);
            }
            assert_eq!(rows(&desk)[ROWS - 1], "wolf:~$");
        }

        /// Processes in a shared list, so the test sees what the desk did.
        struct Shared(std::rc::Rc<std::cell::RefCell<Vec<ProcInfo>>>);

        impl Processes for Shared {
            fn spawn(&mut self, name: &str, _: &[u8]) -> Result<u64, &'static str> {
                let mut list = self.0.borrow_mut();
                PROGS.iter().find(|(n, _)| *n == name).ok_or("no such program")?;
                let pid = list.len() as u64 + 1;
                let name = super::super::desktop_shell::ProcName::new(name);
                list.push(ProcInfo {
                    pid,
                    name,
                    state: ProcState::Ready,
                    ticks: 0,
                    syscalls: 0,
                    frames: 7,
                    priority: super::super::desktop_shell::Priority::Normal,
                    cpu: 0,
                    affinity: 1,
                    migrations: 0,
                });
                Ok(pid)
            }
            fn kill(&mut self, pid: u64) -> Result<(), &'static str> {
                let mut list = self.0.borrow_mut();
                let p = list.iter_mut().find(|p| p.pid == pid).ok_or("no such process")?;
                p.state = ProcState::Ended(super::super::desktop_shell::RunEnd::Killed);
                Ok(())
            }
            fn set_priority(
                &mut self,
                pid: u64,
                priority: super::super::desktop_shell::Priority,
            ) -> Result<(), &'static str> {
                let mut list = self.0.borrow_mut();
                list.iter_mut().find(|p| p.pid == pid).ok_or("no such process")?.priority = priority;
                Ok(())
            }
            fn each(&mut self, each: &mut dyn FnMut(&ProcInfo)) {
                for p in self.0.borrow().iter().filter(|p| !matches!(p.state, ProcState::Ended(_))) {
                    each(p);
                }
            }
            fn spawn_file(
                &mut self,
                _: &str,
                _: &str,
                _: &mut dyn super::super::desktop_shell::Volume,
                _: &[u8],
            ) -> Result<u64, &'static str> {
                Err("no files here")
            }
            fn image(&self, _: &str) -> Option<&'static [u8]> {
                None
            }
        }

        const PROGS: Programs = &[("spin", "loops"), ("hello", "greets")];

        /// No processes, but processors that count their busy ticks.
        struct Counted(std::rc::Rc<std::cell::Cell<Option<CoreTicks>>>);

        impl Processes for Counted {
            fn spawn(&mut self, _: &str, _: &[u8]) -> Result<u64, &'static str> {
                Err("no programs here")
            }
            fn spawn_file(
                &mut self,
                _: &str,
                _: &str,
                _: &mut dyn super::super::desktop_shell::Volume,
                _: &[u8],
            ) -> Result<u64, &'static str> {
                Err("no files here")
            }
            fn image(&self, _: &str) -> Option<&'static [u8]> {
                None
            }
            fn kill(&mut self, _: u64) -> Result<(), &'static str> {
                Err("no such process")
            }
            fn set_priority(&mut self, _: u64, _: super::super::desktop_shell::Priority) -> Result<(), &'static str> {
                Err("no such process")
            }
            fn each(&mut self, _: &mut dyn FnMut(&ProcInfo)) {}
            fn cores(&mut self) -> Option<CoreTicks> {
                self.0.get()
            }
        }

        /// Processes in a shared list, and a processor report of `cores`
        /// processors, the third taken out of use.
        struct Reported(Shared, usize);

        impl Processes for Reported {
            fn sensors(&mut self) -> wolfos_model::power_sensors::Readings {
                use wolfos_model::power_sensors::{Battery, Readings};
                let battery = Battery { full: Some(100), remaining: Some(self.1 as u32), flow: Flow::Charging, ..Battery::default() };
                Readings { batteries: [Some(battery), None], adapter: Some(true), ..Readings::default() }
            }
            fn speeds(&mut self, line: &mut dyn FnMut(core::fmt::Arguments<'_>)) {
                line(format_args!("Speed by Intel SpeedStep, to 100%"));
            }
            fn watching(&mut self) -> Option<u64> {
                (self.1 == 4).then_some(5)
            }
            fn devices(&mut self, each: &mut dyn FnMut(&super::super::desktop_shell::DeviceInfo)) -> usize {
                for n in 0..16 {
                    let (kind, word, dma) = if n % 2 == 0 { ("Ethernet", "none", Dma::On) } else { ("wireless or other network", "in use", Dma::Isolated) };
                    // The second is a bridge, which is not shown.
                    each(&super::super::desktop_shell::DeviceInfo { at: super::super::desktop_shell::DevicePlace::Pci((0, n, 0)), ids: Some((1, 1)), kind, name: Default::default(), support: "82574L_held", word, dma: Some(dma), system: n == 1 });
                }
                16
            }
            fn radio(&mut self) -> Option<bluetooth_page::Now> {
                use wolfos_model::bluetooth::{Address, Name};
                use bluetooth_page::{Row, Use};
                let row = |number, name: &str, now| Row { number, address: Address { bytes: [now as u8; 6], random: false }, name: Name::new(name.as_bytes()), now };
                let mut now = bluetooth_page::Now::default();
                now.ready = true;
                now.add(row(2, "Wolf Keys", Use::InUse));
                now.add(row(1, "Wolf Mouse", Use::Found));
                (self.1 == 4).then_some(now)
            }
            fn bluetooth(&mut self, ask: super::super::desktop_shell::BluetoothAsk, _: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> Result<(), &'static str> {
                use super::super::desktop_shell::BluetoothAsk;
                match ask {
                    BluetoothAsk::Pair(1) => Err("another device is being paired"),
                    BluetoothAsk::Forget(2) | BluetoothAsk::Find => Ok(()),
                    _ => panic!("{ask:?}"),
                }
            }
            fn stop_device(&mut self, at: DevicePlace, reset: bool) -> Result<(), &'static str> {
                assert_eq!(at, DevicePlace::Pci((0, 14, 0)));
                if reset { Err("other devices depend on it") } else { Ok(()) }
            }
            fn troubles(&mut self, each: &mut dyn FnMut(&usb_ledger::Trouble)) {
                use usb_ledger::{Port, Trouble, What};
                for second in 0..8 {
                    each(&Trouble { second, what: What::Disk, why: "write_failed", times: 1 });
                }
                each(&Trouble { second: 68, what: What::Usb(Port { root: 4, route: 1 }), why: "transfer_timeout", times: 3 });
            }
            fn spawn(&mut self, name: &str, image: &[u8]) -> Result<u64, &'static str> {
                self.0.spawn(name, image)
            }
            fn spawn_file(
                &mut self,
                a: &str,
                b: &str,
                v: &mut dyn super::super::desktop_shell::Volume,
                c: &[u8],
            ) -> Result<u64, &'static str> {
                self.0.spawn_file(a, b, v, c)
            }
            fn image(&self, name: &str) -> Option<&'static [u8]> {
                self.0.image(name)
            }
            fn kill(&mut self, pid: u64) -> Result<(), &'static str> {
                self.0.kill(pid)
            }
            fn set_priority(&mut self, pid: u64, p: super::super::desktop_shell::Priority) -> Result<(), &'static str> {
                self.0.set_priority(pid, p)
            }
            fn each(&mut self, each: &mut dyn FnMut(&ProcInfo)) {
                self.0.each(each)
            }
            fn smp(&mut self) -> Option<super::super::desktop_shell::SmpReport> {
                use super::super::desktop_shell::{CoreReport, SmpReport};
                let mut report = SmpReport { moves: 4, recalls: 2, rounds: 3, acks: 5, tlb: "pcid", fpu: "xsave+avx", warm: 9, cold: 2, ..SmpReport::default() };
                for cpu in 0..self.1 {
                    let state = match cpu {
                        0 => CoreState::Boot,
                        2 => CoreState::Quarantined,
                        _ => CoreState::Online,
                    };
                    report.cores[cpu] = CoreReport { state, runnable: cpu as u8 % 3, busy: (cpu * 6) as u8, waiting: 0 };
                }
                Some(report)
            }
        }

        #[test]
        fn wolfmonitor_turns_to_its_processors_and_programs() {
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Reported(Shared(list.clone()), 4);
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            procs.spawn("spin", &[]).unwrap();
            desk.set_programs(PROGS, &mut procs);
            list.borrow_mut()[0].cpu = 3;
            list.borrow_mut()[0].affinity = 0xc;
            list.borrow_mut()[0].migrations = 2;
            assert!(mon_row(&desk, 0).starts_with(" CPUs"));
            desk.monitor_key(RIGHT).unwrap();
            let page: Vec<String> = (0..10).map(|r| mon_row(&desk, r).trim_end().to_string()).collect();
            assert_eq!(page[0], " Processors 4, faults 1");
            assert_eq!(page[1], " CPU STATE   QUEUE BUSY WAIT");
            assert_eq!(page[2], "  0 boot       0   0%   0%");
            assert_eq!(page[4], "  2 fault      2  12%   0%");
            assert_eq!(page[6], " Moves 4, recalls 2");
            assert_eq!(page[7], " TLB rounds 3 (5 acks)");
            assert_eq!(page[8], " TLB pcid kept 9, dropped 2");
            assert_eq!(page[9], " FPU xsave+avx");
            // Up and Down select nothing here.
            desk.monitor_key(DOWN).unwrap();
            assert_eq!(mon_row(&desk, 0).trim_end(), " Processors 4, faults 1");
            desk.monitor_key(RIGHT).unwrap();
            assert_eq!(mon_row(&desk, 0).trim_end(), " Programs on CPUs");
            assert_eq!(mon_row(&desk, 1).trim_end(), " PID NAME    CPU MASK   MOVES USE");
            assert_eq!(mon_row(&desk, 2).trim_end(), "   1 spin      3 0xc        2   0%");
            desk.monitor_key(RIGHT).unwrap();
            let page: Vec<String> = (0..17).map(|r| mon_row(&desk, r).trim_end().to_string()).collect();
            assert_eq!(page[..5], [" Unknown PC", " DEVICE             USE     DMA", " Ethernet           none    ON", " Ethernet           none    ON", " wireless or other  in use  walled"]);
            assert_eq!(page[16], " 1 of 15  Enter: more  E: errors");
            let page = |desk: &Desk| -> Vec<String> { (0..17).map(|r| mon_row(desk, r).trim_end().to_string()).collect() };
            // Down past the end stays on the last, and the list follows.
            for _ in 0..20 {
                desk.monitor_key(DOWN).unwrap();
            }
            assert_eq!(page(&desk)[15..], [" wireless or other  in use  walled", " 15 of 15  Enter: more  E: errors"]);
            assert_eq!(chosen_row(&desk.monitor), Some(15));
            desk.monitor_key(UP).unwrap();
            desk.monitor_key(ENTER).unwrap();
            assert_eq!(page(&desk)[..13], [
                " Ethernet", "", " Kind    Ethernet", " Place   00:0e.0", " Number  0001:0001", " Use     82574L held", " State   none",
                " Memory  NOT LIMITED", "", " S  let go, to take it out", " R  reset", " Esc  the list", "",
            ]);
            desk.monitor_key(S).unwrap();
            assert_eq!(page(&desk)[9], " It can be taken out now.");
            desk.monitor_key(R).unwrap();
            assert_eq!(page(&desk)[9], " other devices depend on it");
            desk.monitor_key(ESCAPE).unwrap();
            desk.monitor_key(E).unwrap();
            // Nine troubles, of which seven fit.
            let errors = page(&desk);
            assert_eq!(errors[..3], [" Device errors, the newest last", " 0:02 disk", "   write failed"]);
            assert_eq!(errors[13..], [" 1:08 usb4.1, 3 times", "   transfer timeout", " Esc  the list", ""]);
            desk.monitor_key(BACKSPACE).unwrap();
            assert_eq!(page(&desk)[0], " Unknown PC");
            desk.monitor_key(RIGHT).unwrap();
            let page: Vec<String> = (0..4).map(|r| mon_row(&desk, r).trim_end().to_string()).collect();
            assert_eq!(page, [" Battery 1   4%, charging", " Charger     connected", " Speed by Intel SpeedStep, to 100%", ""]);
            desk.tell_time(None).unwrap();
            let status = String::from_utf8_lossy(&desk.status().row_text(0)).to_string();
            assert!(status.contains("  battery 4% charging"), "{status}");
            assert!(status.contains("  camera: PID 5 "), "{status}");
            desk.monitor_key(RIGHT).unwrap();
            assert!(mon_row(&desk, 0).starts_with(" Bluetooth"));
            // The last minute: what was counted, and what nothing counts.
            desk.monitor_key(RIGHT).unwrap();
            let rows = |desk: &Desk| -> Vec<String> { (0..17).map(|r| mon_row(desk, r).trim_end().to_string()).collect() };
            let page = rows(&desk);
            assert_eq!((page[0].as_str(), page[13].as_str(), page[16].as_str()), (" The last minute", " Disk  none", " Its load is not measured"));
            assert!(page.iter().all(|row| row.chars().count() < MONITOR_COLS), "{page:?}");
            for now in [500, 600, 700] { desk.after_processes(now, &mut b.screen).unwrap(); }
            let of = desk.facts.total_frames / 256;
            assert!(rows(&desk)[7].ends_with(&format!(" of {of} MiB")), "{:?}", rows(&desk));
            // The programs: one is found by its name, and ended only when
            // that is asked for twice.
            desk.monitor_key(RIGHT).unwrap();
            assert_eq!(rows(&desk)[0], " Programs 1");
            assert_eq!(rows(&desk)[2].split_whitespace().take(3).collect::<Vec<_>>(), [">1", "spin", "0%"]);
            desk.focus_app(MONITOR_ID).unwrap();
            let mut key = |desk: &mut Desk<'_>, usage| for down in [true, false] { desk.key(usage, down, facts, &mut b.screen).unwrap(); };
            key(&mut desk, 0x1d);
            assert_eq!(rows(&desk)[2].trim(), "no programs running");
            key(&mut desk, ESCAPE);
            // Its share of the processors, by a key and from its menu.
            let share = |desk: &Desk| (rows(desk)[2].chars().nth(20), list.borrow()[0].priority);
            desk.list_asks(usage::Ask::Share(1, true)).unwrap();
            assert_eq!(share(&desk), (Some('+'), Priority::High));
            desk.list_asks(usage::Ask::Share(1, true)).unwrap();
            desk.list_asks(usage::Ask::Share(1, false)).unwrap();
            assert_eq!(share(&desk), (Some(' '), Priority::Normal));
            key(&mut desk, 0x65);
            assert_eq!(desk.helper.menu.labels(), ["End this program", "A larger share of the CPU", "A smaller share of the CPU"]);
            for usage in [DOWN, DOWN, ENTER] { key(&mut desk, usage); }
            assert_eq!(share(&desk), (Some('-'), Priority::Low));
            key(&mut desk, DELETE);
            assert!(rows(&desk)[16].contains("spin: Delete again ends it"), "{:?}", rows(&desk));
            assert!(!matches!(list.borrow()[0].state, ProcState::Ended(_)));
            key(&mut desk, DELETE);
            assert!(list.borrow().is_empty() || matches!(list.borrow()[0].state, ProcState::Ended(_)));
            desk.monitor_key(RIGHT).unwrap();
            assert!(mon_row(&desk, 0).starts_with(" CPUs"));
            for _ in 0..6 {
                desk.monitor_key(LEFT).unwrap();
            }
            assert_eq!(mon_row(&desk, 0).trim_end(), " Programs on CPUs");
        }

        #[test]
        fn devices_are_opened_and_bluetooth_is_paired_with_the_mouse() {
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Reported(Shared(list), 4);
            let mut b = bufs();
            let mut desk = open!(1024, 768, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_programs(PROGS, &mut procs);
            let row = |desk: &Desk<'_>, row: usize| mon_row(desk, row).trim_end().to_string();
            // WolfSettings tells how it is and leads there.
            desk.open_app(App::Settings).unwrap();
            for _ in 0..wolf_settings::above(wolf_settings::Row::Radio) { press(&mut desk, DOWN_KEY, &mut b.screen); }
            let settings = desk.settings_window.terminal();
            assert!((0..settings.size().1).any(|n| latin5(&settings.row_text(n)).contains("> Bluetooth        1 of 1 in use")));
            press(&mut desk, ENTER, &mut b.screen);
            assert_eq!((desk.focused(), row(&desk, 0)), (Some(MONITOR_ID), " Bluetooth".to_string()));
            assert_eq!([3, 4, 5].map(|n| row(&desk, n)), [" Look for keyboards and mice", " Wolf Keys            in use", " Wolf Mouse           found"]);
            let at = |desk: &Desk<'_>, line: i32| {
                let ((x, y, _, _), (w, h)) = (desk.window(MONITOR_ID).unwrap(), desk.monitor.cell());
                (x + 3 * w as i32, y + line * h as i32 + 2)
            };
            let mut press_row = |desk: &mut Desk<'_>, line: i32, button: u8| {
                let ((x, y), mut held) = (at(desk, line), 0);
                to(desk, x, y, &mut held, &mut b.screen);
                desk.pointer(0, 0, button, &mut held, &mut b.screen).unwrap();
                desk.pointer(0, 0, 0, &mut held, &mut b.screen).unwrap();
            };
            press_row(&mut desk, 5, 1);
            assert_eq!((chosen_row(&desk.monitor), row(&desk, 15), row(&desk, 16)), (Some(5), "".to_string(), " Enter: pair".to_string()));
            press_row(&mut desk, 5, 1);
            assert_eq!(row(&desk, 15), " another device is being paired");
            press_row(&mut desk, 4, 1);
            press_row(&mut desk, 4, 1);
            assert_eq!((row(&desk, 15), row(&desk, 16)), ("".to_string(), " Enter once more forgets it".to_string()));
            press_row(&mut desk, 4, 1);
            assert_eq!(row(&desk, 16), " Enter: forget");
            // The page of devices: one is chosen, opened, and left again.
            for _ in 0..2 { desk.monitor_key(LEFT).unwrap(); }
            press_row(&mut desk, 6, 1);
            assert_eq!((chosen_row(&desk.monitor), desk.device_view), (Some(6), DeviceView::List));
            press_row(&mut desk, 6, 1);
            assert!(matches!(desk.device_view, DeviceView::One(_)));
            press_row(&mut desk, 6, 2);
            assert_eq!(desk.device_view, DeviceView::List);
        }

        #[test]
        fn a_long_list_of_programs_pushes_nothing_out_of_wolfmonitor() {
            use wolfos_model::speech::Language;
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            for (pid, name, frames) in [(9, "sh", 249), (54, "wolfbrowser", 250), (4321, "linux", 200_000)] {
                list.borrow_mut().push(ProcInfo {
                    pid, name: super::super::desktop_shell::ProcName::new(name), state: ProcState::Sleeping, ticks: 0, syscalls: 0, frames,
                    priority: super::super::desktop_shell::Priority::Normal, cpu: 0, affinity: 1, migrations: 0,
                });
            }
            let mut b = bufs();
            let mut desk = open!(1280, 800, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            let mut procs = Shared(list);
            desk.set_programs(PROGS, &mut procs);
            for language in [Language::English, Language::Turkish] {
                desk.setup.words = language;
                desk.show_monitor().unwrap();
                assert!(mon_row(&desk, 0).trim_start().starts_with(if language == Language::English { "CPUs" } else { "\u{130}\u{15f}lemciler" }), "{}", mon_row(&desk, 0));
                let rows = [13, 14, 15].map(|row| mon_row(&desk, row));
                assert!(rows[0].ends_with(" 996 KiB") && rows[1].contains(" 54 wolfbr ") && rows[1].ends_with(" 1 MiB") && rows[2].contains("4321 linu ") && rows[2].ends_with(" 782 MiB"), "{rows:?}");
            }
        }

        #[test]
        fn sixteen_processors_fit_two_to_a_row() {
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Reported(Shared(list), 16);
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_programs(PROGS, &mut procs);
            desk.tell_time(None).unwrap();
            assert!(!String::from_utf8_lossy(&desk.status().row_text(0)).contains("camera"));
            desk.monitor_key(RIGHT).unwrap();
            assert_eq!(mon_row(&desk, 0).trim_end(), " Processors 16, faults 1");
            assert_eq!(mon_row(&desk, 1).trim_end(), "  # STATE  Q BUSY  # STATE  Q BUSY");
            assert_eq!(mon_row(&desk, 2).trim_end(), "  0 boot   0   0%  8 online 2  48%");
            assert_eq!(mon_row(&desk, 4).trim_end(), "  2 fault  2  12% 10 online 1  60%");
            assert_eq!(mon_row(&desk, 9).trim_end(), "  7 online 1  42% 15 online 0  90%");
            assert_eq!(mon_row(&desk, 13).trim_end(), " FPU xsave+avx");
            for row in 0..MONITOR_ROWS {
                assert!(mon_row(&desk, row).trim_end().len() <= MONITOR_COLS, "row {row}");
            }
        }

        #[test]
        fn wolfmonitor_shows_each_processors_share() {
            let ticks = std::rc::Rc::new(std::cell::Cell::new(None));
            let mut procs = Counted(ticks.clone());
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_programs(PROGS, &mut procs);
            // Processors that are not counted add nothing.
            desk.after_processes(10, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2");
            // The first count is only a start; the second shows each
            // processor's share of the ticks between them.
            let at = |clock, bsp, ap: Option<u64>| {
                let mut busy = [None; CORES];
                (busy[0], busy[1]) = (Some(bsp), ap);
                Some(CoreTicks { clock, busy })
            };
            ticks.set(at(100, 5, Some(0)));
            desk.after_processes(20, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2");
            ticks.set(at(120, 9, Some(20)));
            desk.after_processes(30, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2  20/100%");
            // A processor that stops running programs drops out; the same
            // clock again keeps what is shown.
            ticks.set(at(120, 9, Some(20)));
            desk.after_processes(31, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2  20/100%");
            ticks.set(at(130, 9, None));
            desk.after_processes(40, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2  0%");
            // Four processors, all busy, still fit the window's width.
            let all = |clock| {
                let mut busy = [None; CORES];
                busy[..4].fill(Some(clock));
                Some(CoreTicks { clock, busy })
            };
            ticks.set(all(200));
            desk.after_processes(50, &mut b.screen).unwrap();
            ticks.set(all(300));
            desk.after_processes(60, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2  100/100/100/100%");
            // More than four: their mean and the busiest (ADR-0363).
            let many = |clock, busy: u64| {
                let mut ticks = [None; CORES];
                for (core, slot) in ticks.iter_mut().enumerate().take(8) {
                    *slot = Some(if core == 3 { clock } else { busy });
                }
                Some(CoreTicks { clock, busy: ticks })
            };
            ticks.set(many(1000, 0));
            desk.after_processes(70, &mut b.screen).unwrap();
            ticks.set(many(1100, 50));
            desk.after_processes(80, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 0), " CPUs          2  avg 56% max 100%");
        }

        #[test]
        fn keys_go_to_the_program_the_terminal_waits_for() {
            struct Mine(Vec<u8>);
            impl console_input::UserMemory for Mine {
                fn read(&mut self, _: u64, _: &mut [u8]) -> bool {
                    false
                }
                fn write(&mut self, _: u64, bytes: &[u8]) -> bool {
                    self.0 = bytes.to_vec();
                    true
                }
            }
            fn read(desk: &mut Desk<'_>) -> Vec<u8> {
                let mut mine = Mine(vec![]);
                let answer = desk.console_call(true, console_input::SYS_TERM_READ, [1, 99, 0], (0, 0), &mut mine);
                assert_eq!(answer, console_input::Answer::Now(if mine.0.is_empty() { console_input::EAGAIN } else { mine.0.len() as u64 }));
                mine.0
            }
            fn mode(desk: &mut Desk<'_>, mode: u64) -> u64 {
                match desk.console_call(true, console_input::SYS_TERM_MODE, [mode, 0, 0], (0, 0), &mut Mine(vec![])) {
                    console_input::Answer::Now(told) => told,
                    console_input::Answer::Wait => panic!(),
                }
            }
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Shared(list.clone());
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_programs(PROGS, &mut procs);
            type_us(&mut desk, "layout us\r", &mut b.screen);
            type_us(&mut desk, "run spin\r", &mut b.screen);
            assert_eq!(desk.shell.foreground(), Some(1));
            // A line that is changed, seen, and read once it is whole.
            type_us(&mut desk, "helpp", &mut b.screen);
            press(&mut desk, 0x2a, &mut b.screen);
            assert_eq!(read(&mut desk), b"");
            type_us(&mut desk, "\r", &mut b.screen);
            assert!(rows(&desk).iter().any(|r| r == "help"));
            assert_eq!(read(&mut desk), b"help\n");
            assert!(!rows(&desk).iter().any(|r| r.starts_with("commands:")), "the shell did not hear it");
            // Each key by itself, unseen; the size is told.
            let (columns, height) = desk.term.grid();
            assert_eq!(mode(&mut desk, 0), (columns as u64) << 16 | (height as u64) << 32);
            type_us(&mut desk, "q", &mut b.screen);
            press(&mut desk, UP, &mut b.screen);
            assert_eq!(read(&mut desk), b"q\x1b[A");
            // It draws, asks where the cursor is, and is told.
            desk.console_output(b"\x1b[2J\x1b[3;5H\x1b[31mred\nx\x1b[6n").unwrap();
            assert_eq!((rows(&desk)[2].as_str(), rows(&desk)[3].as_str()), ("    red", "x"));
            assert_eq!(read(&mut desk), b"\x1b[4;2R");
            // Ctrl-C ends it all the same, and its colours go with it.
            let ctrl_c = |desk: &mut Desk<'_>, screen: &mut Vec<u32>| {
                desk.key(LEFT_CTRL, true, facts, screen).unwrap();
                press(desk, usage(b'c'), screen);
                desk.key(LEFT_CTRL, false, facts, screen).unwrap();
            };
            mode(&mut desk, console_input::NOTICE);
            ctrl_c(&mut desk, &mut b.screen);
            assert_eq!(mode(&mut desk, console_input::KEEP) >> 48, 1);
            assert!(!matches!(list.borrow()[0].state, ProcState::Ended(_)));
            mode(&mut desk, 0);
            type_us(&mut desk, "left", &mut b.screen);
            ctrl_c(&mut desk, &mut b.screen);
            let ended = list.borrow()[0];
            assert!(matches!(ended.state, ProcState::Ended(_)));
            desk.process_ended(&ended, false).unwrap();
            let told = rows(&desk).iter().position(|r| r == "[1] spin was killed").unwrap();
            assert_eq!(desk.terminal().cell(told, 0).fg(), super::super::terminal::DEFAULT_FG);
            // Nothing that was typed for it is the shell's or the next one's.
            type_us(&mut desk, "run spin\r", &mut b.screen);
            assert_eq!((desk.shell.foreground(), read(&mut desk)), (Some(2), vec![]));
            assert_eq!(mode(&mut desk, console_input::KEEP) & 0xffff, console_input::LINES | console_input::ECHO);
        }

        #[test]
        fn run_waits_wolfmonitor_lists_and_ends_processes() {
            let list = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut procs = Shared(list.clone());
            let mut b = bufs();
            let mut desk = open!(800, 600, b).unwrap();
            desk.start(facts(), &mut b.screen).unwrap();
            desk.set_programs(PROGS, &mut procs);
            type_us(&mut desk, "layout us\r", &mut b.screen);
            type_us(&mut desk, "run spin\r", &mut b.screen);
            assert_eq!(list.borrow().len(), 1);
            // The prompt waits for the foreground process.
            assert_eq!(rows(&desk).iter().filter(|r| r.starts_with("wolf:~$ run spin")).count(), 1);
            assert!(!rows(&desk).iter().any(|r| r.as_str() == "wolf:~$"));
            assert_eq!(mon_row(&desk, 12), " Processes     1 live, 0 ended");
            assert_eq!(mon_row(&desk, 13), " >1 spin   ready      0%  28 KiB");
            // WolfMonitor shows each process's share of the ticks since the
            // last sample, and the memory it holds.
            desk.after_processes(10, &mut b.screen).unwrap();
            list.borrow_mut()[0].ticks = 15;
            desk.after_processes(30, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 13), " >1 spin   ready     75%  28 KiB");
            list.borrow_mut()[0].ticks = 40;
            desk.after_processes(55, &mut b.screen).unwrap();
            assert_eq!(mon_row(&desk, 13), " >1 spin   ready    100%  28 KiB");
            // Its output reaches WolfTerminal.
            desk.process_output(b"spinning\n", false).unwrap();
            assert!(rows(&desk).iter().any(|r| r == "spinning"));
            // WolfMonitor: Delete ends the selected process.
            while desk.focused() != Some(MONITOR_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            press(&mut desk, DELETE, &mut b.screen);
            let ended = list.borrow()[0];
            assert!(matches!(ended.state, ProcState::Ended(_)));
            desk.process_ended(&ended, false).unwrap();
            desk.after_processes(60, &mut b.screen).unwrap();
            assert!(rows(&desk).iter().any(|r| r == "[1] spin was killed"));
            assert_eq!(mon_row(&desk, 12), " Processes     0 live, 1 ended");
            assert_eq!(mon_row(&desk, 13), "");
            // The prompt is back: a new command runs.
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            type_us(&mut desk, "run hello\r", &mut b.screen);
            assert_eq!(list.borrow().len(), 2);
            // Up and Down move WolfMonitor's selection within the list.
            while desk.focused() != Some(MONITOR_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            press(&mut desk, DOWN, &mut b.screen);
            assert_eq!(mon_row(&desk, 13), " >2 hello  ready      0%  28 KiB");
            press(&mut desk, K, &mut b.screen);
            assert!(matches!(list.borrow()[1].state, ProcState::Ended(_)));
            // A foreground process's end stays in WolfTerminal; a
            // background one's is also a notice in the status bar, until
            // three seconds of ticks pass.
            let status = |desk: &Desk<'_>| String::from_utf8_lossy(&desk.status().row_text(1)).trim_end().to_string();
            let ended = list.borrow()[1];
            desk.process_ended(&ended, false).unwrap();
            assert!(status(&desk).starts_with(" Left GUI with F1 shows the keys"), "{}", status(&desk));
            while desk.focused() != Some(TERMINAL_ID) {
                alt_tab(&mut desk, &mut b.screen);
            }
            type_us(&mut desk, "run spin ", &mut b.screen);
            // "&" is Shift+7 on the US layout.
            desk.key(0xe1, true, facts, &mut b.screen).unwrap();
            press(&mut desk, 0x24, &mut b.screen);
            desk.key(0xe1, false, facts, &mut b.screen).unwrap();
            type_us(&mut desk, "\r", &mut b.screen);
            assert_eq!(list.borrow().len(), 3);
            list.borrow_mut()[2].state = ProcState::Ended(super::super::desktop_shell::RunEnd::Exited(0));
            let ended = list.borrow()[2];
            desk.process_ended(&ended, false).unwrap();
            assert_eq!(status(&desk), "  Notice  [3] spin exited with status 0");
            // One that another program started and hears of is only counted.
            let before = rows(&desk);
            desk.process_ended(&ended, true).unwrap();
            assert_eq!(rows(&desk), before);
            desk.after_processes(60 + NOTICE_TICKS - 1, &mut b.screen).unwrap();
            assert!(status(&desk).contains("Notice"));
            desk.after_processes(60 + NOTICE_TICKS, &mut b.screen).unwrap();
            assert!(status(&desk).starts_with(" Left GUI with F1 shows the keys"), "{}", status(&desk));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::desktop_input::{Event, Router};
    use super::gfx_raster::Surface;
    use super::*;

    const W: u32 = 200;
    const H: u32 = 120;
    const BG: u32 = 0xff10_2030;
    const COLS: usize = 20;
    const ROWS: usize = 6;
    type Term = TerminalWindow<COLS, ROWS>;
    const MOVE_KEY: u32 = 0xe3;

    fn compose<const N: usize>(c: &mut Compositor<'_, N>, screen: &mut [u32]) {
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: screen,
            depth: None,
        };
        c.compose(&mut target).unwrap();
    }

    /// The terminal's own rendering of everything it has been sent.
    fn reference(bytes: &[u8]) -> Vec<u32> {
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed(bytes);
        let mut pixels = vec![0; Term::PIXELS];
        let mut target = Target {
            width: Term::WIDTH as usize,
            height: Term::HEIGHT as usize,
            pitch: Term::WIDTH as usize,
            pixels: &mut pixels,
        };
        Renderer::default().frame(&mut term, &mut target).unwrap();
        pixels
    }

    fn region(screen: &[u32], x: u32, y: u32) -> Vec<u32> {
        (0..Term::HEIGHT)
            .flat_map(|row| {
                let start = ((y + row) * W + x) as usize;
                screen[start..start + Term::WIDTH as usize].to_vec()
            })
            .collect()
    }

    /// A program that echoes what it reads, the way a shell's line editor
    /// does: Enter starts a new line, Backspace rubs out.
    fn echo(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in input {
            match b {
                b'\r' => out.extend_from_slice(b"\r\n"),
                0x7f => out.extend_from_slice(b"\x08 \x08"),
                _ => out.push(b),
            }
        }
        out
    }

    #[test]
    fn typing_on_the_desktop_reaches_the_terminal_and_the_screen() {
        let wallpaper = vec![0xff40_4040u32; 60 * 40];
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        c.add(1, 5, 5, 60, 40, &wallpaper, true).unwrap();
        let (tx, ty) = (30, 40);
        let mut term = Term::open(&mut c, 7, tx, ty, &mut pixels, Layout::TurkishQ).unwrap();
        assert_eq!(c.focused(), Some(7));
        let mut screen = vec![0u32; (W * H) as usize];
        compose(&mut c, &mut screen);
        let mut sent = b"$ ".to_vec();
        term.write(&mut c, b"$ ").unwrap();

        // A click on the wallpaper moves the focus away: keys go nowhere.
        let mut router = Router::new(MOVE_KEY);
        let deliver = |router: &mut Router, c: &mut Compositor<'_, 4>, event| {
            router.handle(c, event).unwrap()
        };
        deliver(&mut router, &mut c, Event::PointerTo { x: 10, y: 10 });
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        );
        assert_eq!(c.focused(), Some(1));
        let stray = deliver(
            &mut router,
            &mut c,
            Event::Key {
                code: 0x04,
                down: true,
            },
        );
        assert_eq!(stray.and_then(|d| term.deliver(d)), None);
        deliver(
            &mut router,
            &mut c,
            Event::Key {
                code: 0x04,
                down: false,
            },
        );
        // A click on the terminal, where the raised wallpaper doesn't
        // cover it, gives it the keyboard and brings it back on top.
        deliver(
            &mut router,
            &mut c,
            Event::PointerTo {
                x: tx + 50,
                y: ty + 20,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        );
        assert_eq!(c.focused(), Some(7));

        // "Işık ls" with a typo rubbed out, then Enter, on Turkish Q.
        const SHIFT: u32 = 0xe1;
        let events: &[(u32, bool)] = &[
            (SHIFT, true),
            (0x0c, true),
            (0x0c, false),
            (SHIFT, false),
            (0x33, true),
            (0x33, false),
            (0x0c, true),
            (0x0c, false),
            (0x0e, true),
            (0x0e, false),
            (0x2c, true),
            (0x2c, false),
            (0x0f, true),
            (0x0f, false),
            (0x16, true),
            (0x16, false),
            (0x16, true),
            (0x16, false),
            (0x2a, true),
            (0x2a, false),
            (0x28, true),
            (0x28, false),
        ];
        let mut read = Vec::new();
        for &(code, down) in events {
            let delivery = deliver(&mut router, &mut c, Event::Key { code, down });
            if let Some(bytes) = delivery.and_then(|d| term.deliver(d)) {
                read.extend_from_slice(bytes.as_bytes());
                let shown = echo(bytes.as_bytes());
                sent.extend_from_slice(&shown);
                term.write(&mut c, &shown).unwrap();
            }
            compose(&mut c, &mut screen);
        }
        assert_eq!(read, "Işık lss\x7f\r".as_bytes());
        // The program read UTF-8; the terminal keeps Latin-5 and draws the
        // Turkish letters.
        assert_eq!(
            term.terminal().row_text(0).trim_ascii_end(),
            b"$ I\xfe\xfdk ls"
        );
        assert_eq!(term.terminal().cursor(), (1, 0));
        // What the screen shows is the terminal's own rendering, unchanged
        // by the trip through the compositor.
        assert_eq!(region(&screen, tx as u32, ty as u32), reference(&sent));
        // And the incremental repaints add up to a full one.
        let mut full = vec![0u32; (W * H) as usize];
        c.damage_all();
        compose(&mut c, &mut full);
        assert_eq!(screen, full);
    }

    #[test]
    fn dead_circumflex_reaches_the_program_as_utf8() {
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        let mut term = Term::open(&mut c, 3, 0, 0, &mut pixels, Layout::TurkishQ).unwrap();
        let send = |term: &mut Term, code: u32, down: bool| {
            term.deliver(Delivery::Key { id: 3, code, down })
        };
        let dead = |term: &mut Term| {
            assert_eq!(send(term, 0xe1, true), None);
            assert_eq!(send(term, 0x20, true), None, "dead key sends nothing yet");
            send(term, 0x20, false);
            send(term, 0xe1, false);
        };
        dead(&mut term);
        assert_eq!(
            send(&mut term, 0x04, true).unwrap().as_bytes(),
            "â".as_bytes()
        );
        send(&mut term, 0x04, false);
        dead(&mut term);
        assert_eq!(send(&mut term, 0x28, true).unwrap().as_bytes(), b"^\r");
        // Every key after the dead key arrives whole, behind the `^`,
        // with every modifier mix and both cursor modes.
        for app in [false, true] {
            term.write(&mut c, if app { b"\x1b[?1h" } else { b"\x1b[?1l" })
                .unwrap();
            for held in 0u8..8 {
                for usage in (0x04u32..=0x65).filter(|u| ![0x20, 0x29, 0x2a, 0x2c].contains(u)) {
                    let mods: Vec<u32> = [0xe0, 0xe1, 0xe2]
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| held & (1 << i) != 0)
                        .map(|(_, m)| m)
                        .collect();
                    // What the key sends on its own.
                    for &m in &mods {
                        send(&mut term, m, true);
                    }
                    let plain = send(&mut term, usage, true);
                    send(&mut term, usage, false);
                    for &m in &mods {
                        send(&mut term, m, false);
                    }
                    if usage == 0x39 || usage == 0x53 {
                        // Caps Lock and Num Lock toggle: put them back.
                        send(&mut term, usage, true);
                        send(&mut term, usage, false);
                        continue;
                    }
                    dead(&mut term);
                    for &m in &mods {
                        send(&mut term, m, true);
                    }
                    let after = send(&mut term, usage, true);
                    send(&mut term, usage, false);
                    for &m in &mods {
                        send(&mut term, m, false);
                    }
                    let typed = plain
                        .and_then(|e| core::str::from_utf8(e.as_bytes()).ok().map(String::from));
                    let vowel = typed
                        .as_deref()
                        .filter(|t| "aeiouAEIOUİ".contains(t) && t.chars().count() == 1);
                    if held & 0b101 == 0 && vowel.is_some() {
                        // Vowels typed without Ctrl or Alt compose instead.
                        let got = core::str::from_utf8(after.unwrap().as_bytes())
                            .unwrap()
                            .to_string();
                        assert!(
                            "âêîôûÂÊÎÔÛ".contains(got.as_str()) && got.chars().count() == 1,
                            "{got}"
                        );
                        continue;
                    }
                    let mut want = b"^".to_vec();
                    want.extend_from_slice(
                        plain
                            .map(|e| e.as_bytes().to_vec())
                            .unwrap_or_default()
                            .as_slice(),
                    );
                    assert_eq!(
                        after.unwrap().as_bytes(),
                        want.as_slice(),
                        "usage {usage:#x} held {held:#b} app {app}"
                    );
                }
            }
        }
    }

    #[test]
    fn desktop_session_matches_the_published_constants() {
        let mut screen = vec![0u32; scene::SCREEN_PIXELS];
        let mut panel = vec![0u32; scene::PANEL_PIXELS];
        let mut pixels = vec![0u32; scene::TERMINAL_PIXELS];
        let played = scene::play(&mut screen, &mut panel, &mut pixels).unwrap();
        assert_eq!(played.read_len as usize, scene::READ.len());
        assert_eq!(played.read_fnv, scene::bytes_fnv(scene::READ));
        assert_eq!(played.fnv, played.full_fnv, "incremental repaints add up");
        assert_eq!(played.fnv, scene::FNV);
        assert_eq!(played.written, scene::WRITTEN);
        assert_eq!(played.repaints, scene::REPAINTS);
        // Damage only: the steps together write under a quarter of what
        // a full repaint each time would.
        let full = u64::from(scene::WIDTH * scene::HEIGHT);
        assert!(played.repaints > 10);
        assert!(played.written < full * u64::from(played.repaints) / 4);
        // Short buffers are refused.
        assert!(scene::play(&mut screen[1..], &mut panel, &mut pixels).is_err());
        assert!(scene::play(&mut screen, &mut panel[1..], &mut pixels).is_err());
        assert!(scene::play(&mut screen, &mut panel, &mut pixels[1..]).is_err());
    }

    #[test]
    fn open_and_delivery_rules() {
        let mut short = vec![0u32; Term::PIXELS - 1];
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        assert!(matches!(
            Term::open(&mut c, 3, 0, 0, &mut short, Layout::Us),
            Err(Error::InvalidImage)
        ));
        let mut term = Term::open(&mut c, 3, 10, 20, &mut pixels, Layout::Us).unwrap();
        assert_eq!(term.id(), 3);
        let mut screen = vec![0u32; (W * H) as usize];
        compose(&mut c, &mut screen);
        let key = |id, code, down| Delivery::Key { id, code, down };
        assert_eq!(
            term.deliver(key(4, 0x04, true)),
            None,
            "another window's key"
        );
        assert_eq!(term.deliver(key(3, 0x04, false)), None, "a release");
        assert_eq!(
            term.deliver(key(3, 0x1_0004, true)),
            None,
            "not a HID usage"
        );
        let pointer = Delivery::Pointer {
            id: 3,
            x: 1,
            y: 1,
            buttons: 0,
        };
        assert_eq!(term.deliver(pointer), None);
        assert_eq!(term.deliver(key(3, 0x04, true)).unwrap().as_bytes(), b"a");
        // The program asks for application cursor keys.
        let up = key(3, 0x52, true);
        assert_eq!(term.deliver(up).unwrap().as_bytes(), b"\x1b[A");
        term.write(&mut c, b"\x1b[?1h").unwrap();
        assert_eq!(term.deliver(up).unwrap().as_bytes(), b"\x1bOA");
        // The layout can change while the window is open.
        term.keymap().set_layout(Layout::TurkishQ);
        assert_eq!(
            term.deliver(key(3, 0x0c, true)).unwrap().as_bytes(),
            "ı".as_bytes()
        );
        // Text on the third row repaints only that row of cells. The cursor
        // starts and ends on that row, so no other row changes.
        term.write(&mut c, b"\x1b[3;1H").unwrap();
        compose(&mut c, &mut screen);
        term.write(&mut c, b"hi").unwrap();
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut screen,
            depth: None,
        };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!(
            repaint.area,
            gfx_raster::Rect {
                x: 10,
                y: 20 + 2 * CELL_H as u32,
                width: Term::WIDTH,
                height: CELL_H as u32,
            }
        );
        // Nothing written, nothing repainted.
        term.write(&mut c, b"").unwrap();
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut screen,
            depth: None,
        };
        assert_eq!(c.compose(&mut target).unwrap(), None);
    }

    #[test]
    fn a_session_key_reports_the_bytes_the_program_read() {
        let mut screen = vec![0u32; scene::SCREEN_PIXELS];
        let mut panel = vec![0u32; scene::PANEL_PIXELS];
        let mut pixels = vec![0u32; scene::TERMINAL_PIXELS];
        let mut session = scene::Session::open(&mut panel, &mut pixels).unwrap();
        session.compose(&mut screen).unwrap();
        session.focus_terminal(&mut screen).unwrap();
        // Shift alone, then Shift+i on Turkish Q is the two bytes of "İ".
        assert_eq!(session.key(0xe1, true, &mut screen).unwrap(), 0);
        assert_eq!(session.key(0x34, true, &mut screen).unwrap(), 2);
        assert_eq!(session.key(0x34, false, &mut screen).unwrap(), 0);
        assert_eq!(session.read(), "İ".as_bytes());
        // A screen too small is refused rather than written past.
        let mut short = vec![0u32; scene::SCREEN_PIXELS - 1];
        assert!(session.compose(&mut short).is_err());
        assert!(session.finish(&mut short).is_err());
    }
}
