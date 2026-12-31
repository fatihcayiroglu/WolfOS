//! WolfEditor (ADR-0336): a text editor for the desktop.
//!
//! It edits UTF-8 text in a fixed buffer, driven by the bytes the
//! terminal's key encoding gives (so every keyboard layout types into it):
//! printable text, Enter, Backspace, Delete, the arrows, Home and End, with
//! Shift to select; Ctrl+C, Ctrl+X and Ctrl+V for its clipboard, Ctrl+Z and
//! Ctrl+Y to undo and redo, Ctrl+S to save, Escape to close. Closing with
//! unsaved changes asks first. Saving is the caller's: WolfEditor hands
//! over the path and the text, and the caller writes them in one WolfFS
//! transaction. Pure: no devices, no allocation.

use wolfos_model::line_edit::{self, Step};
use wolfos_model::speech::Language;
use wolfos_model::{carried::Carried, clipboard::Clipboard};
use wolfos_model::unicode_text;
use wolfos_model::desk_words as words;

/// The most text one file can hold in the editor.
pub const TEXT_BYTES: usize = 8192;
/// Edits kept for undo, and the most bytes one edit may remove or insert
/// and still be undone.
pub const UNDO: usize = 16;
pub const UNDO_BYTES: usize = 256;
/// The longest path the editor keeps.
pub const PATH_BYTES: usize = 263;

/// What the caller must do after an input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    None,
    /// Draw the editor again.
    Changed,
    /// Write `text()` to `path()`; then call `saved` or `save_failed`.
    Save,
    /// Close the editor.
    Close,
}

/// What the last row says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    None,
    Saved,
    /// WolfFS took it, and the disk is still writing it (ADR-0482).
    Saving,
    /// It did, and the disk then failed.
    Lost,
    SaveFailed,
    /// Escape with unsaved changes: Escape again closes without saving.
    ConfirmClose,
    /// The text is full; the input was refused.
    Full,
    /// The edit was too large to undo; history was cleared.
    NoUndo,
    /// The file is not UTF-8 or too large to edit.
    CannotOpen,
    /// The editor has no file to save to.
    NoPath,
    /// Another file was asked for while this one has unsaved changes.
    Unsaved,
}

/// What the pointer does where it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// Put the cursor there.
    At,
    /// Select from where the cursor was.
    To,
    /// Select the word there.
    Word,
}

#[derive(Clone, Copy)]
struct Bytes<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Bytes<N> {
    const EMPTY: Self = Self { bytes: [0; N], len: 0 };

    fn of(data: &[u8]) -> Option<Self> {
        let mut out = Self::EMPTY;
        out.bytes.get_mut(..data.len())?.copy_from_slice(data);
        out.len = data.len();
        Some(out)
    }

    fn get(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// One edit: at `at`, `removed` was replaced by `inserted`.
#[derive(Clone, Copy)]
struct Edit {
    at: usize,
    removed: Bytes<UNDO_BYTES>,
    inserted: Bytes<UNDO_BYTES>,
    /// The cursor before the edit.
    cursor: usize,
}

impl Edit {
    const EMPTY: Self = Self { at: 0, removed: Bytes::EMPTY, inserted: Bytes::EMPTY, cursor: 0 };
}

pub struct Editor {
    /// The language it writes (ADR-0533).
    pub words: Language,
    text: [u8; TEXT_BYTES],
    len: usize,
    /// Byte offset, always on a character boundary.
    cursor: usize,
    /// Where a Shift selection started, if one is active.
    anchor: Option<usize>,
    clip: Clipboard,
    /// What the person drags from one window to another (ADR-0585).
    pub carried: Carried,
    /// Undo history: `done` edits, of which the last `undone` were undone.
    history: [Edit; UNDO],
    done: usize,
    undone: usize,
    path: Bytes<PATH_BYTES>,
    dirty: bool,
    note: Note,
    /// The first line shown.
    top: usize,
}

const CTRL_A: u8 = 0x01;
const CTRL_C: u8 = 0x03;
const CTRL_S: u8 = 0x13;
const CTRL_V: u8 = 0x16;
const CTRL_X: u8 = 0x18;
const CTRL_Y: u8 = 0x19;
const CTRL_Z: u8 = 0x1a;

impl Editor {
    /// An empty editor, usable in a static.
    pub const fn new() -> Self {
        Self {
            words: Language::English,
            text: [0; TEXT_BYTES],
            len: 0,
            cursor: 0,
            anchor: None,
            clip: Clipboard::new(),
            carried: Carried::new(),
            history: [Edit::EMPTY; UNDO],
            done: 0,
            undone: 0,
            path: Bytes::EMPTY,
            dirty: false,
            note: Note::None,
            top: 0,
        }
    }

    /// Edit a file, saved back to `path`: `read` fills the editor's own
    /// buffer, so no copy of the file passes through the caller's stack,
    /// and returns the file's length, or `None` if it can't be read or
    /// doesn't fit. The clipboard stays. Refused when the text is not
    /// UTF-8; on a refusal the editor is left empty, with no file.
    pub fn load(&mut self, path: &str, read: impl FnOnce(&mut [u8]) -> Option<usize>) -> bool {
        let fits = Bytes::<PATH_BYTES>::of(path.as_bytes()).is_some();
        let len = if fits { read(&mut self.text) } else { None };
        match len {
            Some(len) if len <= TEXT_BYTES && core::str::from_utf8(&self.text[..len]).is_ok() => {
                self.clear();
                self.len = len;
                self.path = Bytes::of(path.as_bytes()).unwrap_or(Bytes::EMPTY);
                true
            }
            _ => {
                self.clear();
                self.note = Note::CannotOpen;
                false
            }
        }
    }

    /// The desktop's clipboard: what Ctrl+C or Ctrl+X last copied, here or
    /// in another application.
    pub fn clipboard(&self) -> &[u8] {
        self.clip.text().as_bytes()
    }

    /// The same for what programs do with it.
    pub fn clip(&mut self) -> &mut Clipboard {
        &mut self.clip
    }

    /// Another application copied `text`.
    pub fn set_clipboard(&mut self, text: &str) {
        self.clip.set(text.as_bytes());
    }

    /// An empty text with no file and no history; the clipboard stays.
    pub fn clear(&mut self) {
        self.len = 0;
        self.path = Bytes::EMPTY;
        self.cursor = 0;
        self.anchor = None;
        self.done = 0;
        self.undone = 0;
        self.dirty = false;
        self.note = Note::None;
        self.top = 0;
    }

    /// Save to `path` from now on (a new file named by the caller).
    /// False, with nothing changed, if the path is too long.
    pub fn set_path(&mut self, path: &str) -> bool {
        match Bytes::of(path.as_bytes()) {
            Some(path) => {
                self.path = path;
                true
            }
            None => false,
        }
    }

    /// Saving was asked for with no file, and the caller named none.
    pub fn unnamed(&mut self) {
        self.note = Note::NoPath;
    }

    /// Say why a file can't be opened here: unsaved changes come first.
    pub fn busy(&mut self) {
        self.note = Note::Unsaved;
    }

    pub fn text(&self) -> &[u8] {
        &self.text[..self.len]
    }

    pub fn path(&self) -> &str {
        core::str::from_utf8(self.path.get()).unwrap_or("")
    }

    pub const fn dirty(&self) -> bool {
        self.dirty
    }

    #[cfg(test)]
    pub const fn note(&self) -> Note {
        self.note
    }

    /// The caller wrote the text.
    pub fn saved(&mut self) {
        self.dirty = false;
        self.note = Note::Saved;
    }

    /// The caller wrote the text, but it is not on the disk yet: `kept` or
    /// `lost` follows.
    pub fn saving(&mut self) {
        self.dirty = false;
        self.note = Note::Saving;
    }

    /// What was being saved is on the disk.
    pub fn kept(&mut self) {
        if self.note == Note::Saving {
            self.note = Note::Saved;
        }
    }

    /// What was being saved will never be on the disk.
    pub fn lost(&mut self) {
        self.dirty = true;
        self.note = Note::Lost;
    }

    /// The caller could not write the text; it stays unsaved.
    pub fn save_failed(&mut self) {
        self.note = Note::SaveFailed;
    }

    /// The selected bytes, start to end, if a selection is active.
    fn selection(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor?;
        (anchor != self.cursor).then(|| (anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    /// The bytes of one key, as the terminal encodes it.
    pub fn input(&mut self, bytes: &[u8]) -> Request {
        if bytes.is_empty() {
            return Request::None;
        }
        // Escape twice in a row closes without saving.
        let confirming = self.note == Note::ConfirmClose;
        if bytes != b"\x1b" && confirming {
            self.note = Note::None;
        }
        match bytes {
            b"\x1b" => {
                if self.dirty && !confirming {
                    self.note = Note::ConfirmClose;
                    Request::Changed
                } else {
                    Request::Close
                }
            }
            // With no file yet, the caller names one (`set_path`) or
            // says it can't (`unnamed`).
            [CTRL_S] => Request::Save,
            [CTRL_A] => {
                (self.anchor, self.cursor) = (Some(0), self.len);
                Request::Changed
            }
            [CTRL_C] => {
                self.copy();
                Request::Changed
            }
            [CTRL_X] => {
                if self.copy() {
                    self.replace_selection(Some(b""));
                }
                Request::Changed
            }
            [CTRL_V] => {
                self.replace_selection(None);
                Request::Changed
            }
            [CTRL_Z] => {
                self.undo();
                Request::Changed
            }
            [CTRL_Y] => {
                self.redo();
                Request::Changed
            }
            b"\r" => {
                self.replace_selection(Some(b"\n"));
                Request::Changed
            }
            [0x7f] | [0x08] => {
                if self.selection().is_none() {
                    self.anchor = None;
                    let start = self.previous(self.cursor);
                    if start < self.cursor {
                        self.anchor = Some(start);
                    }
                }
                self.replace_selection(Some(b""));
                Request::Changed
            }
            b"\x1b[3~" => {
                if self.selection().is_none() {
                    let end = self.next(self.cursor);
                    self.anchor = (end > self.cursor).then_some(end);
                }
                self.replace_selection(Some(b""));
                Request::Changed
            }
            [0x1b, b'[', rest @ ..] | [0x1b, b'O', rest @ ..] => self.movement(rest),
            _ if bytes[0] >= 0x20 && bytes[0] != 0x7f && core::str::from_utf8(bytes).is_ok() => {
                self.replace_selection(Some(bytes));
                Request::Changed
            }
            _ => Request::None,
        }
    }

    /// Arrows, Home and End, with Shift (`1;2`) extending the selection and
    /// Ctrl (`1;5`) going by words.
    fn movement(&mut self, rest: &[u8]) -> Request {
        let (shift, word, key) = match rest {
            [b'1', b';', b'2', key] => (true, false, *key),
            [b'1', b';', b'5', key] => (false, true, *key),
            [b'1', b';', b'6', key] => (true, true, *key),
            [key] => (false, false, *key),
            _ => return Request::None,
        };
        let to = match key {
            b'C' | b'D' => self.beside(key == b'C', word),
            b'A' => self.vertical(false),
            b'B' => self.vertical(true),
            b'H' => self.line_start(self.cursor),
            b'F' => self.line_end(self.cursor),
            _ => return Request::None,
        };
        if shift {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = to;
        Request::Changed
    }

    fn copy(&mut self) -> bool {
        let Some((start, end)) = self.selection() else { return false };
        let kept = self.clip.set(&self.text[start..end]);
        if !kept {
            self.note = Note::Full;
        }
        kept
    }

    /// Replace the selection (or nothing, at the cursor) with `with`,
    /// or with what the clipboard holds.
    fn replace_selection(&mut self, with: Option<&[u8]>) {
        let from = with.unwrap_or(self.clip.text().as_bytes());
        let len = from.len();
        let (start, end) = self.selection().unwrap_or((self.cursor, self.cursor));
        self.anchor = None;
        if start == end && len == 0 {
            return;
        }
        if self.len - (end - start) + len > TEXT_BYTES {
            self.note = Note::Full;
            return;
        }
        let before = self.cursor;
        let removed = Bytes::<UNDO_BYTES>::of(&self.text[start..end]);
        let inserted = Bytes::<UNDO_BYTES>::of(from);
        self.make_room(start, end, len);
        self.text[start..start + len].copy_from_slice(with.unwrap_or(self.clip.text().as_bytes()));
        self.cursor = start + len;
        self.dirty = true;
        self.undone = 0;
        match (removed, inserted) {
            (Some(removed), Some(inserted)) => self.remember(Edit { at: start, removed, inserted, cursor: before }),
            _ => {
                self.done = 0;
                self.note = Note::NoUndo;
            }
        }
    }

    fn splice(&mut self, start: usize, end: usize, with: &[u8]) {
        self.make_room(start, end, with.len());
        self.text[start..start + with.len()].copy_from_slice(with);
    }

    /// Room for `len` bytes where `start..end` was.
    fn make_room(&mut self, start: usize, end: usize, len: usize) {
        self.text.copy_within(end..self.len, start + len);
        self.len = start + len + self.len - end;
    }

    fn remember(&mut self, edit: Edit) {
        if self.done == UNDO {
            self.history.copy_within(1.., 0);
            self.done -= 1;
        }
        self.history[self.done] = edit;
        self.done += 1;
    }

    fn undo(&mut self) {
        if self.undone == self.done {
            return;
        }
        self.undone += 1;
        let edit = self.history[self.done - self.undone];
        self.splice(edit.at, edit.at + edit.inserted.len, edit.removed.get());
        self.cursor = edit.cursor;
        self.anchor = None;
        self.dirty = true;
    }

    fn redo(&mut self) {
        if self.undone == 0 {
            return;
        }
        let edit = self.history[self.done - self.undone];
        self.undone -= 1;
        self.splice(edit.at, edit.at + edit.removed.len, edit.inserted.get());
        self.cursor = edit.at + edit.inserted.len;
        self.anchor = None;
        self.dirty = true;
    }

    /// Where the cursor goes by one letter, or word, to the right or the left
    /// as the line is seen; from a line's end to the next line.
    fn beside(&self, right: bool, word: bool) -> usize {
        let (start, end) = (self.line_start(self.cursor), self.line_end(self.cursor));
        let line = core::str::from_utf8(&self.text[start..end]).unwrap_or("");
        match line_edit::step("", line, self.cursor - start, right) {
            Step::To(to) if word => start + line_edit::word(line, self.cursor - start, to > self.cursor - start),
            Step::To(to) => start + to,
            Step::Next => (end + 1).min(self.len),
            Step::Previous => start.saturating_sub(1),
        }
    }

    /// The start of what shows as one letter before `at`.
    fn previous(&self, at: usize) -> usize {
        let start = self.line_start(at);
        if start == at {
            return at.saturating_sub(1);
        }
        core::str::from_utf8(&self.text[start..at]).map_or(at, |line| start + unicode_text::previous_cluster(line, at - start))
    }

    /// The end of what shows as one letter at `at`.
    fn next(&self, at: usize) -> usize {
        if at >= self.len || self.text[at] == b'\n' {
            return (at + 1).min(self.len);
        }
        let mut clusters = unicode_text::Clusters::new();
        let mut end = at;
        while end < self.len {
            let Some(ch) = self.scalar_at(end) else { return end + 1 };
            if clusters.begins(ch) && end != at {
                break;
            }
            end += ch.len_utf8();
        }
        end
    }

    /// The scalar starting at byte `at`.
    fn scalar_at(&self, at: usize) -> Option<char> {
        let end = (at + 4).min(self.len);
        self.text.get(at..end)?.utf8_chunks().next()?.valid().chars().next()
    }

    fn line_start(&self, at: usize) -> usize {
        self.text[..at].iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, at: usize) -> usize {
        self.text[at..self.len].iter().position(|&b| b == b'\n').map_or(self.len, |i| at + i)
    }

    /// Characters from the line's start to `at`.
    fn column(&self, at: usize) -> usize {
        chars(&self.text[self.line_start(at)..at])
    }

    /// The place in the line that begins at `start` where cell `column` is,
    /// or its end.
    fn at_column(&self, start: usize, column: usize) -> usize {
        let end = self.line_end(start);
        let (mut at, mut cells) = (start, 0);
        while at < end {
            let next = self.next(at);
            cells += chars(&self.text[at..next]);
            if cells > column {
                break;
            }
            at = next;
        }
        at
    }

    /// The pointer is at a row and column of the window as it is shown: put
    /// the cursor there (ADR-0491). Above and below the text it goes on by a
    /// line, so a selection reaches what is not shown.
    pub fn point(&mut self, (row, column): (i32, i32), reach: Reach) {
        if reach != Reach::To && row < 1 {
            return;
        }
        if self.note == Note::ConfirmClose {
            self.note = Note::None;
        }
        let mut line = (self.top as i64 + i64::from(row) - 1).max(self.top as i64 - 1).max(0);
        let mut start = 0;
        while line > 0 {
            let end = self.line_end(start);
            if end == self.len {
                break;
            }
            (start, line) = (end + 1, line - 1);
        }
        let at = self.at_column(start, column.max(0) as usize);
        match reach {
            Reach::At => (self.anchor, self.cursor) = (None, at),
            Reach::To => {
                self.anchor.get_or_insert(self.cursor);
                self.cursor = at;
            }
            Reach::Word => {
                let text = core::str::from_utf8(&self.text[start..self.line_end(start)]).unwrap_or("");
                let (from, to) = line_edit::word_at(text, at - start);
                (self.anchor, self.cursor) = (Some(start + from), start + to);
            }
        }
    }

    /// `text` was let go over the window at a row and column: it goes there, selected.
    pub fn drop_text(&mut self, at: (i32, i32), text: &str) {
        self.point((at.0.max(1), at.1), Reach::At);
        let start = self.cursor;
        self.replace_selection(Some(text.as_bytes()));
        self.anchor = (self.cursor > start).then_some(start);
    }

    /// Up or down one line, keeping the column where the line allows.
    fn vertical(&self, down: bool) -> usize {
        let column = self.column(self.cursor);
        let start = self.line_start(self.cursor);
        let target = if down {
            let end = self.line_end(self.cursor);
            if end == self.len {
                return self.cursor;
            }
            end + 1
        } else {
            if start == 0 {
                return self.cursor;
            }
            self.line_start(start - 1)
        };
        self.at_column(target, column)
    }

    /// The window's text: a title row, the lines from the first one shown,
    /// each cut at the window's width, the selection in inverse video, a
    /// note row, and the cursor left where the next character goes.
    /// `cols` x `rows` is the window's grid. Returns the bytes written, or
    /// `None` if `out` is too small.
    #[cfg(test)]
    pub fn render(&mut self, cols: usize, rows: usize, out: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        self.render_to(cols, rows, &mut |bytes| {
            out.get_mut(n..n + bytes.len())?.copy_from_slice(bytes);
            n += bytes.len();
            Some(())
        })
    }

    /// Like `render`, handing the text to `sink` piece by piece, so a
    /// window of any size needs no buffer for all of it; `sink` returns
    /// `None` to stop.
    pub fn render_to(&mut self, cols: usize, rows: usize, sink: &mut dyn FnMut(&[u8]) -> Option<()>) -> Option<usize> {
        let body = rows.saturating_sub(2).max(1);
        let line = self.text[..self.cursor].iter().filter(|&&b| b == b'\n').count();
        if line < self.top {
            self.top = line;
        } else if line >= self.top + body {
            self.top = line + 1 - body;
        }
        let mut w = Writer { sink, n: 0 };
        w.put(b"\x1b[?25l\x1b[H\x1b[2J\x1b[7m ")?;
        let mut used = 1;
        let none = if self.path.len == 0 { words::own("(no file)", self.words) } else { "" };
        for part in [self.path(), none, if self.dirty { " *" } else { "" }] {
            let (take, cells) = unicode_text::fit(part, cols.saturating_sub(used));
            w.put(&part.as_bytes()[..take])?;
            used += cells;
        }
        for _ in used..cols {
            w.put(b" ")?;
        }
        w.put(b"\x1b[m")?;
        let selection = self.selection();
        let (mut cursor_row, mut cursor_col) = (2, 1);
        let mut start = 0;
        for (index, text) in self.text[..self.len].split(|&b| b == b'\n').enumerate() {
            let end = start + text.len();
            if index >= self.top && index < self.top + body {
                let row = 2 + index - self.top;
                w.put(b"\x1b[")?;
                w.number(row)?;
                w.put(b";1H")?;
                let mut shown = 0;
                let mut at = start;
                let mut inverse = false;
                while at < end {
                    let next = self.next(at);
                    // A wide character that would not fit ends the row.
                    let width = chars(&self.text[at..next]);
                    if shown + width > cols {
                        break;
                    }
                    let selected = selection.is_some_and(|(s, e)| at >= s && at < e);
                    if selected != inverse {
                        w.put(if selected { b"\x1b[7m" } else { b"\x1b[m" })?;
                        inverse = selected;
                    }
                    w.put(&self.text[at..next])?;
                    shown += width;
                    at = next;
                }
                if inverse {
                    w.put(b"\x1b[m")?;
                }
                if (start..=end).contains(&self.cursor) {
                    cursor_row = row;
                    cursor_col = (self.column(self.cursor) + 1).min(cols);
                }
            }
            start = end + 1;
        }
        let note: &[u8] = match self.note {
            Note::None => b"",
            Note::Saved => b" Saved.",
            Note::Saving => b" Saving: not on the disk yet.",
            Note::Lost => b" NOT saved: the disk failed.",
            Note::SaveFailed => b" Not saved: WolfFS refused the write.",
            Note::ConfirmClose => b" Unsaved changes: Ctrl+S saves, Escape again closes.",
            Note::Full => b" Not done: the text is full.",
            Note::NoUndo => b" That edit was too large to undo.",
            Note::CannotOpen => b" Not opened: not UTF-8 text, or too large.",
            Note::NoPath => b" No file to save to.",
            Note::Unsaved => b" Save (Ctrl+S) or close this file first.",
        };
        if !note.is_empty() {
            w.put(b"\x1b[")?;
            w.number(rows)?;
            w.put(b";1H\x1b[7m")?;
            let mut left = cols;
            for part in words::parts(note, self.words) {
                let part = core::str::from_utf8(part).unwrap_or("");
                let (take, cells) = unicode_text::fit(part, left);
                w.put(&part.as_bytes()[..take])?;
                left -= cells;
            }
            w.put(b"\x1b[m")?;
        }
        w.put(b"\x1b[")?;
        w.number(cursor_row)?;
        w.put(b";")?;
        w.number(cursor_col)?;
        w.put(b"H\x1b[?25h")?;
        Some(w.n)
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self::new()
    }
}

/// Cells `bytes` take in the terminal.
fn chars(bytes: &[u8]) -> usize {
    core::str::from_utf8(bytes).map_or(0, unicode_text::text_width)
}

struct Writer<'o> {
    sink: &'o mut dyn FnMut(&[u8]) -> Option<()>,
    n: usize,
}

impl Writer<'_> {
    fn put(&mut self, bytes: &[u8]) -> Option<()> {
        (self.sink)(bytes)?;
        self.n += bytes.len();
        Some(())
    }

    fn number(&mut self, value: usize) -> Option<()> {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut value = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.put(&digits[at..])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Load `text` as the file at `path`.
    fn open(e: &mut Editor, path: &str, text: &[u8]) -> bool {
        e.load(path, |buf| {
            buf.get_mut(..text.len())?.copy_from_slice(text);
            Some(text.len())
        })
    }

    fn editor(text: &str) -> Box<Editor> {
        let mut e = Box::new(Editor::new());
        assert!(open(&mut e, "notes/a.txt", text.as_bytes()));
        e
    }

    fn typed(e: &mut Editor, keys: &[&[u8]]) {
        for key in keys {
            e.input(key);
        }
    }

    fn text(e: &Editor) -> &str {
        core::str::from_utf8(e.text()).unwrap()
    }

    #[test]
    fn the_pointer_puts_the_cursor_and_selects() {
        let mut e = editor("one two\n日本 x\nthree\nlast");
        let mut out = vec![0; 4096];
        // The first row is the title.
        e.point((0, 3), Reach::At);
        assert_eq!(e.cursor, 0);
        e.point((1, 4), Reach::At);
        assert_eq!((e.cursor, e.selection()), (4, None));
        e.point((1, 99), Reach::To);
        assert_eq!(e.selection(), Some((4, 7)));
        // Each half of a wide letter is that letter.
        for (column, at) in [(0, 8), (1, 8), (2, 11), (3, 11), (4, 14), (5, 15), (9, 16)] {
            e.point((2, column), Reach::At);
            assert_eq!(e.cursor, at, "{column}");
        }
        e.point((1, 5), Reach::Word);
        assert_eq!(e.selection(), Some((4, 7)));
        e.point((1, 3), Reach::Word);
        assert_eq!(e.selection(), Some((3, 4)));
        e.point((9, 0), Reach::Word);
        assert_eq!((e.cursor, e.selection()), (27, Some((23, 27))));
        // Held below or above the text it goes on by a line.
        e.point((1, 0), Reach::At);
        e.render(20, 4, &mut out).unwrap();
        e.point((3, 0), Reach::To);
        assert_eq!(e.selection(), Some((0, 17)));
        e.render(20, 4, &mut out).unwrap();
        assert_eq!(e.top, 1);
        e.point((0, 0), Reach::To);
        assert_eq!(e.cursor, 0);
        e.point((-5, 0), Reach::To);
        e.render(20, 4, &mut out).unwrap();
        assert_eq!((e.cursor, e.top), (0, 0));
        // What is typed replaces what was selected.
        e.point((1, 0), Reach::Word);
        e.input(b"1");
        assert!(text(&e).starts_with("1 two\n"));
        let mut e = editor("");
        for reach in [Reach::At, Reach::To, Reach::Word] {
            e.point((3, 3), reach);
        }
        assert_eq!((e.cursor, e.selection()), (0, None));
    }

    const LEFT: &[u8] = b"\x1b[D";
    const RIGHT: &[u8] = b"\x1b[C";
    const UP: &[u8] = b"\x1b[A";
    const DOWN: &[u8] = b"\x1b[B";
    const HOME: &[u8] = b"\x1b[H";
    const END: &[u8] = b"\x1b[F";
    const SHIFT_RIGHT: &[u8] = b"\x1b[1;2C";
    const SHIFT_LEFT: &[u8] = b"\x1b[1;2D";

    #[test]
    fn typing_moving_and_deleting_keep_utf8_whole() {
        let mut e = editor("");
        typed(&mut e, &[b"a", "ğ".as_bytes(), "€".as_bytes(), b"b"]);
        assert_eq!(text(&e), "ağ€b");
        assert!(e.dirty());
        typed(&mut e, &[LEFT, LEFT, &[0x7f]]);
        assert_eq!(text(&e), "a€b");
        typed(&mut e, &[b"\x1b[3~"]);
        assert_eq!(text(&e), "ab");
        typed(&mut e, &[b"\r", b"x"]);
        assert_eq!(text(&e), "a\nxb");
        typed(&mut e, &[HOME, b"[", END, b"]"]);
        assert_eq!(text(&e), "a\n[xb]");
        // Backspace and Delete at the ends do nothing.
        typed(&mut e, &[UP, HOME, &[0x7f]]);
        assert_eq!(text(&e), "a\n[xb]");
        typed(&mut e, &[DOWN, END, b"\x1b[3~"]);
        assert_eq!(text(&e), "a\n[xb]");
        // Control bytes and unknown sequences are not text.
        assert_eq!(e.input(&[0x02]), Request::None);
        assert_eq!(e.input(b"\x1b[5~"), Request::None);
        assert_eq!(e.input(&[0xff]), Request::None);
        assert_eq!(text(&e), "a\n[xb]");
    }

    #[test]
    fn up_and_down_keep_the_column_where_lines_allow() {
        let mut e = editor("héllo\nab\nworld");
        typed(&mut e, &[RIGHT, RIGHT, RIGHT, RIGHT, DOWN]);
        assert_eq!(e.cursor, "héllo\nab".len());
        typed(&mut e, &[DOWN]);
        assert_eq!(e.cursor, "héllo\nab\nwo".len());
        typed(&mut e, &[UP, UP]);
        assert_eq!(e.cursor, "hé".len());
        typed(&mut e, &[UP]);
        assert_eq!(e.cursor, "hé".len());
    }

    #[test]
    fn everything_is_selected_and_words_are_jumped() {
        let mut e = editor("bir iki\nüç");
        typed(&mut e, &[b"\x1b[1;5C", b"\x1b[1;6C", &[CTRL_C]]);
        assert_eq!(e.clipboard(), b" iki");
        typed(&mut e, &[&[CTRL_A], &[CTRL_C], b"x"]);
        assert_eq!((e.clipboard(), text(&e)), ("bir iki\nüç".as_bytes(), "x"));
        e.set_clipboard("日本");
        typed(&mut e, &[&[CTRL_V]]);
        assert_eq!(text(&e), "x日本");
    }

    #[test]
    fn arrows_go_the_way_they_point_in_text_from_the_right() {
        let mut e = editor("אבג\nab אבג cd");
        // The first line begins at its right side.
        typed(&mut e, &[LEFT, LEFT, LEFT]);
        assert_eq!(e.cursor, "אבג".len());
        // Past its left end the next line begins, and Right goes back.
        typed(&mut e, &[LEFT]);
        assert_eq!(e.cursor, "אבג\n".len());
        // Right from `ab ` comes to the word's left end, its last letter.
        typed(&mut e, &[HOME, RIGHT, RIGHT, RIGHT]);
        assert_eq!(e.cursor, "אבג\nab אב".len());
        // Deleting goes by the text's order in every script.
        typed(&mut e, &[&[0x7f]]);
        assert_eq!(text(&e), "אבג\nab אג cd");
    }

    #[test]
    fn selection_copy_cut_and_paste() {
        let mut e = editor("one two");
        typed(&mut e, &[SHIFT_RIGHT, SHIFT_RIGHT, SHIFT_RIGHT, &[CTRL_C], END, &[CTRL_V]]);
        assert_eq!(text(&e), "one twoone");
        typed(&mut e, &[HOME, SHIFT_RIGHT, SHIFT_RIGHT, SHIFT_RIGHT, SHIFT_RIGHT, &[CTRL_X]]);
        assert_eq!(text(&e), "twoone");
        // Typing over a selection replaces it; a backwards one works too.
        typed(&mut e, &[END, SHIFT_LEFT, SHIFT_LEFT, SHIFT_LEFT, b"!"]);
        assert_eq!(text(&e), "two!");
        typed(&mut e, &[HOME, &[CTRL_V]]);
        assert_eq!(text(&e), "one two!");
        // Copy with nothing selected keeps the clipboard.
        typed(&mut e, &[&[CTRL_C], END, &[CTRL_V]]);
        assert_eq!(text(&e), "one two!one ");
    }

    #[test]
    fn undo_and_redo_walk_the_history() {
        let mut e = editor("ab");
        typed(&mut e, &[END, b"c", b"d", &[0x7f]]);
        assert_eq!(text(&e), "abc");
        typed(&mut e, &[&[CTRL_Z]]);
        assert_eq!(text(&e), "abcd");
        typed(&mut e, &[&[CTRL_Z], &[CTRL_Z]]);
        assert_eq!(text(&e), "ab");
        assert_eq!(e.cursor, 2);
        typed(&mut e, &[&[CTRL_Z]]);
        assert_eq!(text(&e), "ab");
        typed(&mut e, &[&[CTRL_Y], &[CTRL_Y]]);
        assert_eq!(text(&e), "abcd");
        // A new edit drops what was undone.
        typed(&mut e, &[&[CTRL_Z], b"x", &[CTRL_Y]]);
        assert_eq!(text(&e), "abcx");
        // Only the last UNDO edits are kept.
        let mut e = editor("");
        for _ in 0..UNDO + 4 {
            e.input(b"z");
        }
        for _ in 0..UNDO + 4 {
            e.input(&[CTRL_Z]);
        }
        assert_eq!(e.text().len(), 4);
    }

    #[test]
    fn saving_and_closing_ask_when_they_should() {
        let mut e = editor("text");
        assert_eq!(e.input(b"\x1b"), Request::Close, "nothing to lose");
        e.input(b"!");
        assert_eq!(e.input(b"\x1b"), Request::Changed);
        assert_eq!(e.note(), Note::ConfirmClose);
        assert_eq!(e.input(b"x"), Request::Changed, "another key takes it back");
        assert_eq!(e.note(), Note::None);
        e.input(b"\x1b");
        assert_eq!(e.input(b"\x1b"), Request::Close);
        assert_eq!(e.input(&[CTRL_S]), Request::Save);
        e.save_failed();
        assert!(e.dirty());
        assert_eq!(e.note(), Note::SaveFailed);
        e.saved();
        assert!(!e.dirty());
        assert_eq!(e.input(b"\x1b"), Request::Close);
        let mut blank = Box::new(Editor::new());
        assert_eq!(blank.input(&[CTRL_S]), Request::Save);
        assert_eq!(blank.path(), "");
        blank.unnamed();
        assert_eq!(blank.note(), Note::NoPath);
    }

    #[test]
    fn opening_refuses_what_it_cannot_edit() {
        let mut e = editor("kept");
        assert!(!open(&mut e, "x", &[0xff, 0xfe]));
        assert_eq!(e.note(), Note::CannotOpen);
        // Nothing of the refused file, or of what was there, is edited.
        assert_eq!((text(&e), e.path()), ("", ""));
        assert!(!open(&mut e, "x", &vec![b'a'; TEXT_BYTES + 1]));
        assert!(open(&mut e, "x", &vec![b'a'; TEXT_BYTES]));
        assert_eq!(e.input(b"b"), Request::Changed);
        assert_eq!(e.note(), Note::Full);
        assert_eq!(e.text().len(), TEXT_BYTES);
    }

    #[test]
    fn the_window_shows_the_lines_the_selection_and_the_cursor() {
        let mut e = editor("first\nsecond line\nthird");
        typed(&mut e, &[DOWN, SHIFT_RIGHT, SHIFT_RIGHT]);
        let mut out = [0u8; 2048];
        let n = e.render(20, 6, &mut out).unwrap();
        let shown = core::str::from_utf8(&out[..n]).unwrap();
        assert!(shown.starts_with("\x1b[?25l\x1b[H\x1b[2J\x1b[7m notes/a.txt"), "{shown}");
        assert!(shown.contains("\x1b[2;1Hfirst"));
        assert!(shown.contains("\x1b[3;1H\x1b[7mse\x1b[mcond line"), "{shown}");
        assert!(shown.ends_with("\x1b[3;3H\x1b[?25h"), "{shown}");
        // A long document scrolls to keep the cursor in view.
        let mut e = editor("1\n2\n3\n4\n5\n6\n7\n8");
        typed(&mut e, &[DOWN, DOWN, DOWN, DOWN, DOWN, DOWN]);
        let n = e.render(20, 6, &mut out).unwrap();
        let shown = core::str::from_utf8(&out[..n]).unwrap();
        assert!(shown.contains("\x1b[2;1H4") && shown.contains("\x1b[5;1H7"), "{shown}");
        assert!(shown.ends_with("\x1b[5;1H\x1b[?25h"), "{shown}");
        e.input(b"\x1b");
        e.input(b"x");
        e.input(b"\x1b");
        let n = e.render(60, 6, &mut out).unwrap();
        let shown = core::str::from_utf8(&out[..n]).unwrap();
        assert!(shown.contains("\x1b[6;1H\x1b[7m Unsaved changes"), "{shown}");
        assert!(shown.contains(" *"));
        assert_eq!(e.render(20, 6, &mut out[..10]), None);
    }

    #[test]
    fn load_fills_in_place_and_refuses_bad_text_leaving_it_empty() {
        let mut e = Box::new(Editor::new());
        assert!(e.load("docs/a.txt", |buf| {
            buf[..6].copy_from_slice(b"\xc5\x9fi\xc5\x9f!");
            Some(6)
        }));
        assert_eq!(text(&e), "şiş!");
        assert_eq!(e.path(), "docs/a.txt");
        assert!(!e.dirty());
        // Not UTF-8: refused, and nothing of it stays.
        assert!(!e.load("docs/b.bin", |buf| {
            buf[..2].copy_from_slice(&[0xff, 0xfe]);
            Some(2)
        }));
        assert_eq!(e.note(), Note::CannotOpen);
        assert_eq!((e.text(), e.path()), (&b""[..], ""));
        // Unreadable, or a path too long: refused before reading.
        assert!(!e.load("docs/c.txt", |_| None));
        let long = "x".repeat(PATH_BYTES + 1);
        assert!(!e.load(&long, |_| panic!("not read")));
    }

    #[test]
    fn a_new_text_takes_a_path_and_busy_says_save_first() {
        let mut e = Box::new(Editor::new());
        typed(&mut e, &[b"a", b"b"]);
        assert!(e.dirty());
        assert_eq!(e.input(&[CTRL_S]), Request::Save);
        assert!(e.set_path("untitled.txt"));
        assert!(!e.set_path(&"y".repeat(PATH_BYTES + 1)));
        assert_eq!(e.path(), "untitled.txt");
        e.saved();
        assert!(!e.dirty());
        typed(&mut e, &[b"c"]);
        e.busy();
        assert_eq!(e.note(), Note::Unsaved);
        let mut out = [0u8; 4096];
        let n = e.render(40, 6, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("Save (Ctrl+S) or close"));
        // Clearing keeps the clipboard.
        typed(&mut e, &[HOME, SHIFT_RIGHT, &[CTRL_C]]);
        e.clear();
        assert_eq!((e.text(), e.path(), e.dirty()), (&b""[..], "", false));
        typed(&mut e, &[&[CTRL_V]]);
        assert_eq!(text(&e), "a");
    }

    #[test]
    fn a_letter_and_its_combining_marks_move_and_delete_together() {
        // "e" + U+0301, then "x": two letters, three scalars.
        let mut e = editor("e\u{301}x");
        typed(&mut e, &[RIGHT]);
        typed(&mut e, &[b"!"]);
        assert_eq!(text(&e), "e\u{301}!x");
        // The cursor is in the terminal's second cell, not its third.
        let mut out = [0u8; 4096];
        let n = e.render(20, 4, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().ends_with("\x1b[2;3H\x1b[?25h"));
        typed(&mut e, &[LEFT, LEFT]);
        typed(&mut e, &[b"\x1b[3~"]);
        assert_eq!(text(&e), "!x");
        typed(&mut e, &[END, b"a\xcc\x88", b"\x7f"]);
        assert_eq!(text(&e), "!x");
    }

    #[test]
    fn wide_characters_take_two_columns_and_never_split_at_the_edge() {
        let mut e = editor("漢字x");
        typed(&mut e, &[END]);
        let mut out = [0u8; 4096];
        let n = e.render(20, 4, &mut out).unwrap();
        // Two wide characters and x: the cursor is in column 6.
        assert!(core::str::from_utf8(&out[..n]).unwrap().ends_with("\x1b[2;6H\x1b[?25h"));
        // Five columns hold 漢字x, four only 漢字, three only 漢.
        let n = e.render(5, 4, &mut out).unwrap();
        assert!(core::str::from_utf8(&out[..n]).unwrap().contains("\x1b[2;1H漢字x"));
        let n = e.render(4, 4, &mut out).unwrap();
        let shown = core::str::from_utf8(&out[..n]).unwrap();
        assert!(shown.contains("\x1b[2;1H漢字\x1b[") && !shown.contains("漢字x"), "{shown:?}");
        let n = e.render(3, 4, &mut out).unwrap();
        let shown = core::str::from_utf8(&out[..n]).unwrap();
        assert!(shown.contains("\x1b[2;1H漢\x1b[") && !shown.contains("字"), "{shown:?}");
    }
}
