//! The console: WolfTerminal, as a program for Windows knows one (ADR-0551). A
//! program that nobody types for has one to write lines to and no more.
//!
//! Windows' programs may ask for whole lines, for letters or for keys; a line is
//! the terminal's to change, the others are read from it key by key.

use alloc::{collections::VecDeque, string::String, vec::Vec};

use crate::files::error::*;
use crate::global::Global;
use crate::io::{self, answer};
use crate::object::{self, Kind};
use crate::text::{narrow, wide};
use crate::thread::{self, set_error};
use crate::{Word, crt, process};
use wolfos::terminal::{self, State};
use wolfos_winpe::keys::{self, Press};

mod input {
    pub const PROCESSED: u32 = 1;
    pub const LINES: u32 = 2;
    pub const ECHO: u32 = 4;
    pub const SEQUENCES: u32 = 0x200;
    /// Those that change nothing here: about the mouse and the window.
    pub const IDLE: u32 = 0x8 | 0x10 | 0x20 | 0x40 | 0x80 | 0x100;
    pub const FIRST: u32 = 0x1f7;
}
mod output {
    pub const PROCESSED: u32 = 1;
    pub const WRAPS: u32 = 2;
    pub const SEQUENCES: u32 = 4;
    pub const PLAIN: u32 = 8;
    pub const FIRST: u32 = 3;
}
/// Grey on black.
const COLOURS: u16 = 7;
const OPERATION_ABORTED: u32 = 995;
/// How a program ends that Ctrl-C ends.
const CONTROL_C: u32 = 0xc000_013a;

struct Console {
    there: bool,
    input: u32,
    output: u32,
    /// What was read of a line and not taken yet, or typed letters.
    held: VecDeque<u8>,
    /// Keys, and whether the next is one that goes up again.
    keys: VecDeque<Press>,
    rises: bool,
    /// Somebody waits for keys.
    asked: bool,
    /// The second half of a key for `_getch`.
    second: Option<u16>,
    /// How many Ctrl-C WolfTerminal counted when this one looked.
    stops: u8,
    /// How often one was heard here.
    heard: u32,
    deaf: bool,
    handlers: Vec<Word>,
    colours: u16,
    seen: bool,
    /// The last place filled with one letter: where, how much, which.
    filled: (i16, i16, u32, u16),
}
static CONSOLE: Global<Console> = Global::new(Console {
    there: false,
    input: input::FIRST,
    output: output::FIRST,
    held: VecDeque::new(),
    keys: VecDeque::new(),
    rises: false,
    asked: false,
    second: None,
    stops: 0,
    heard: 0,
    deaf: false,
    handlers: Vec::new(),
    colours: COLOURS,
    seen: true,
    filled: (0, 0, 0, 0),
});

/// Before the program begins. What Ctrl-C does is this one's to say.
pub fn begin() {
    let Ok(state) = terminal::state() else { return };
    let mut console = CONSOLE.get();
    (console.there, console.stops) = (true, state.stops);
    // One that a program of ours started shares the console's modes with it.
    if state.mode & (terminal::NOTICE | terminal::KEY) != 0 {
        for (flag, mode) in [(input::PROCESSED, terminal::NOTICE), (input::LINES, terminal::LINES), (input::ECHO, terminal::ECHO)] {
            if state.mode & mode == 0 {
                console.input &= !flag;
            }
        }
    }
    console.agree(&state, false);
}

/// Before another program begins: the modes are what this one asked for, also if
/// it reads keys right now.
pub fn lend() {
    if let Ok(state) = terminal::state() {
        CONSOLE.get().agree(&state, false);
    }
}

/// What a program is given to read from.
pub fn keys() -> Kind {
    if is_there() { Kind::Keys } else { Kind::Null }
}
pub fn is_there() -> bool {
    CONSOLE.get().there
}

pub fn is_deaf() -> bool {
    CONSOLE.get().deaf
}

impl Console {
    /// Have the terminal do what is asked: lines, or, for `keys`, none.
    fn agree(&mut self, now: &State, keys: bool) {
        let when = |is: bool, mode| if is { mode } else { 0 };
        let lines = self.input & input::LINES != 0 && !keys;
        let mode = when(lines, terminal::LINES)
            | when(lines && self.input & input::ECHO != 0, terminal::ECHO)
            | if self.input & input::PROCESSED != 0 { terminal::NOTICE } else { terminal::KEY }
            | when(self.output & output::PLAIN != 0, terminal::PLAIN);
        if now.mode != mode {
            let _ = terminal::set(mode);
        }
    }

    /// Take the keys that were typed.
    fn listen(&mut self) {
        let Ok(state) = terminal::state() else { return };
        self.agree(&state, true);
        let mut bytes = [0; 256];
        while let Ok(count @ 1..) = terminal::read(&mut bytes, 0) {
            self.keys.extend(keys::presses(&bytes[..count], self.input & input::SEQUENCES != 0));
        }
    }

    /// Have something in `held`, a line or letters: nothing yet, or whether the
    /// input goes on.
    fn fill(&mut self) -> Option<bool> {
        self.asked = true;
        if !self.held.is_empty() {
            return Some(true);
        }
        let lines = self.input & input::LINES != 0;
        if !lines {
            self.listen();
        }
        // Keys that were only looked at come first.
        let units: Vec<u16> = self.keys.drain(..).map(|key| key.unit).filter(|&unit| unit != 0).collect();
        self.rises = false;
        self.held.extend(String::from_utf16_lossy(&units).bytes());
        if self.held.is_empty() && lines {
            let state = terminal::state().ok()?;
            self.agree(&state, false);
            let mut line = [0; 1024];
            let count = terminal::read(&mut line, 0).ok()?;
            match line[..count].strip_suffix(b"\n") {
                Some(line) => self.held.extend(line.iter().chain(b"\r\n")),
                None => self.held.extend(&line[..count]),
            }
            if count == 0 {
                return Some(false);
            }
        }
        (!self.held.is_empty()).then_some(true)
    }
}

/// Nothing yet, or how many bytes; 0 at the end.
pub fn read_now(to: &mut [u8]) -> Option<usize> {
    if to.is_empty() {
        return Some(0);
    }
    let mut console = CONSOLE.get();
    if !console.fill()? {
        return Some(0);
    }
    let count = to.len().min(console.held.len());
    for (to, from) in to.iter_mut().zip(console.held.drain(..count)) {
        *to = from;
    }
    Some(count)
}
/// Whether somebody asked for keys since this was asked last: then every tick
/// counts.
pub fn is_asked() -> bool {
    core::mem::take(&mut CONSOLE.get().asked)
}
/// Whether there is a key to be read (`WaitForSingleObject`).
pub fn is_ready() -> bool {
    let mut console = CONSOLE.get();
    console.asked = true;
    console.listen();
    !console.keys.is_empty()
}

/// Text for the terminal. Without one, or without `PROCESSED`'s sequences, what
/// would move the cursor is no more than a mark.
pub fn say(bytes: &[u8]) {
    let (there, sequences) = {
        let console = CONSOLE.get();
        (console.there, console.output & output::SEQUENCES != 0)
    };
    if !there {
        for &byte in bytes.iter().filter(|&&byte| byte != b'\r') {
            wolfos::call(wolfos::sys::PUTC, byte.into(), 0, 0);
        }
    } else if sequences || !bytes.contains(&0x1b) {
        terminal::write(bytes);
    } else {
        terminal::write(&bytes.iter().map(|&b| if b == 0x1b { b'?' } else { b }).collect::<Vec<u8>>());
    }
}

/// Once a tick, and before every wait: was Ctrl-C pressed? A thread of its own
/// says so to the program, as with Windows.
pub fn hear() {
    if !is_there() {
        return;
    }
    let state = terminal::state();
    let mut console = CONSOLE.get();
    let Ok(state) = state else {
        console.there = false;
        return;
    };
    if core::mem::replace(&mut console.stops, state.stops) == state.stops || console.deaf {
        return;
    }
    console.heard += 1;
    console.held.clear();
    console.keys.clear();
    drop(console);
    if let Some(id) = thread::create(0, stopped as *const () as Word, 0) {
        thread::with(id, |t| t.suspended = 0);
        thread::changed();
    }
}

/// The last handler is asked first, until one says that it did something.
extern "win64" fn stopped(event: Word) -> u32 {
    let handlers = CONSOLE.get().handlers.clone();
    for &handler in handlers.iter().rev() {
        // SAFETY: the program gave it as such a function.
        let handler: extern "win64" fn(u32) -> u32 = unsafe { core::mem::transmute(handler) };
        if handler(event as u32) != 0 {
            return 0;
        }
    }
    // Ctrl-C and Ctrl-Break are signals for C.
    if crt::is_told(if event == 0 { 2 } else { 21 }) {
        return 0;
    }
    process::exit(CONTROL_C)
}

/// Wait for what `read` gives; None if Ctrl-C came instead.
fn wait<R>(mut read: impl FnMut() -> Option<R>) -> Option<R> {
    let before = CONSOLE.get().heard;
    thread::wait(thread::FOREVER, || if CONSOLE.get().heard != before { Some(None) } else { read().map(Some) }).flatten()
}
/// `ReadFile` from the console: a Ctrl-C gives nothing, and says so.
pub fn read(to: &mut [u8]) -> usize {
    wait(|| read_now(to)).unwrap_or_else(|| {
        set_error(OPERATION_ABORTED);
        0
    })
}

// What programs call.

fn is(handle: Word, wanted: fn(&Kind) -> bool) -> Result<(), u32> {
    object::get(handle).filter(|object| wanted(&object.kind)).map(|_| ()).ok_or(INVALID_HANDLE)
}
fn reads(kind: &Kind) -> bool {
    matches!(kind, Kind::Keys)
}
/// Only a console one can move about in.
fn shows(handle: Word) -> Result<State, u32> {
    is(handle, |kind| matches!(kind, Kind::Console))?;
    terminal::state().map_err(|_| INVALID_HANDLE)
}

pub extern "win64" fn mode(handle: Word, to: *mut u32) -> u32 {
    let console = CONSOLE.get();
    let mode = match object::get(handle).as_deref().map(|o| &o.kind) {
        Some(Kind::Keys) => Ok(console.input),
        Some(Kind::Console) => Ok(console.output),
        _ => Err(INVALID_HANDLE),
    };
    drop(console);
    // SAFETY: the program's.
    answer(mode.map(|mode| unsafe { to.write(mode) }))
}
pub extern "win64" fn set_mode(handle: Word, to: u32) -> u32 {
    let mut console = CONSOLE.get();
    let known = input::PROCESSED | input::LINES | input::ECHO | input::SEQUENCES | input::IDLE;
    let done = match object::get(handle).as_deref().map(|o| &o.kind) {
        // Letters are only shown where lines are read.
        Some(Kind::Keys) if to & !known != 0 || to & (input::ECHO | input::LINES) == input::ECHO => Err(INVALID_PARAMETER),
        Some(Kind::Keys) => {
            console.input = to;
            Ok(())
        }
        // Without a terminal nothing but lines is shown.
        Some(Kind::Console) if to & !(output::PROCESSED | output::WRAPS | output::SEQUENCES | output::PLAIN) != 0 || !console.there && to > output::FIRST => {
            Err(INVALID_PARAMETER)
        }
        Some(Kind::Console) => {
            console.output = to;
            Ok(())
        }
        _ => Err(INVALID_HANDLE),
    };
    if done.is_ok()
        && let Ok(state) = terminal::state()
    {
        console.agree(&state, false);
    }
    drop(console);
    answer(done)
}

pub extern "win64" fn read_w(handle: Word, to: *mut u16, most: u32, count: *mut u32, _control: Word) -> u32 {
    if let Err(code) = is(handle, reads) {
        return answer(Err(code));
    }
    set_error(0);
    let mut units = 0;
    let done = wait(|| {
        let mut console = CONSOLE.get();
        if most != 0 && !console.fill()? {
            return Some(());
        }
        while units < most as usize {
            let bytes: Vec<u8> = console.held.iter().take(4).copied().collect();
            let Some(letter) = first(&bytes) else { break };
            if units + letter.len_utf16() > most as usize {
                break;
            }
            for unit in letter.encode_utf16(&mut [0; 2]) {
                // SAFETY: the program says that there is so much room.
                unsafe { to.add(units).write_unaligned(*unit) };
                units += 1;
            }
            let taken = if bytes.starts_with(letter.encode_utf8(&mut [0; 4]).as_bytes()) { letter.len_utf8() } else { 1 };
            console.held.drain(..taken);
        }
        Some(())
    });
    if done.is_none() {
        set_error(OPERATION_ABORTED);
    }
    if !count.is_null() {
        // SAFETY: the program's.
        unsafe { count.write(units as u32) };
    }
    1
}
fn first(bytes: &[u8]) -> Option<char> {
    let valid = match core::str::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if error.valid_up_to() == 0 => return Some(char::REPLACEMENT_CHARACTER),
        Err(error) => core::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
    };
    valid.chars().next()
}
pub extern "win64" fn read_a(handle: Word, to: *mut u8, most: u32, count: *mut u32, _control: Word) -> u32 {
    match is(handle, reads) {
        Ok(()) => io::read(handle, to, most, count, core::ptr::null_mut()),
        code => answer(code),
    }
}

/// Events there are, into `to`; each key goes down and up. Whether they are
/// taken.
fn events(to: *mut [u8; 20], most: u32, take: bool) -> u32 {
    let mut console = CONSOLE.get();
    let rises = usize::from(console.rises);
    let count = (console.keys.len() * 2 - rises.min(console.keys.len() * 2)).min(most as usize);
    for n in 0..count {
        let at = n + rises;
        // SAFETY: the program says that there is so much room.
        unsafe { to.add(n).write_unaligned(console.keys[at / 2].record(at % 2 == 0)) };
    }
    if take {
        let end = count + rises;
        console.keys.drain(..end / 2);
        console.rises = end % 2 != 0;
    }
    count as u32
}
fn read_events(handle: Word, to: *mut [u8; 20], most: u32, count: *mut u32, take: bool) -> u32 {
    if let Err(code) = is(handle, reads) {
        return answer(Err(code));
    }
    if take {
        let _ = thread::wait(thread::FOREVER, || is_ready().then_some(()));
    } else {
        is_ready();
    }
    let done = events(to, most, take);
    // SAFETY: the program's.
    unsafe { count.write(done) };
    1
}
pub extern "win64" fn read_input(handle: Word, to: *mut [u8; 20], most: u32, count: *mut u32) -> u32 {
    read_events(handle, to, most, count, true)
}
pub extern "win64" fn peek_input(handle: Word, to: *mut [u8; 20], most: u32, count: *mut u32) -> u32 {
    read_events(handle, to, most, count, false)
}
pub extern "win64" fn input_count(handle: Word, to: *mut u32) -> u32 {
    if let Err(code) = is(handle, reads) {
        return answer(Err(code));
    }
    is_ready();
    let console = CONSOLE.get();
    let count = console.keys.len() * 2 - usize::from(console.rises);
    // SAFETY: the program's.
    unsafe { to.write(count as u32) };
    1
}
pub extern "win64" fn flush_input(handle: Word) -> u32 {
    if let Err(code) = is(handle, reads) {
        return answer(Err(code));
    }
    is_ready();
    let mut console = CONSOLE.get();
    console.keys.clear();
    console.held.clear();
    console.rises = false;
    1
}

pub extern "win64" fn screen(handle: Word, to: *mut [i16; 11]) -> u32 {
    let state = match shows(handle) {
        Ok(state) => state,
        Err(code) => return answer(Err(code)),
    };
    let (columns, rows) = (state.columns as i16, state.rows as i16);
    let (column, row) = terminal::place();
    let colours = CONSOLE.get().colours as i16;
    // Its size, the cursor, the colours, what is seen of it, and the most.
    // SAFETY: the program's.
    unsafe { to.write_unaligned([columns, rows, column as i16, row as i16, colours, 0, 0, columns - 1, rows - 1, columns, rows]) };
    1
}
/// A `COORD` in one word: the column, and above it the row.
fn place(at: u32) -> (i16, i16) {
    (at as i16, (at >> 16) as i16)
}
fn go(column: i16, row: i16) -> String {
    alloc::format!("\x1b[{};{}H", row + 1, column + 1)
}
pub extern "win64" fn largest(handle: Word) -> u32 {
    match shows(handle) {
        Ok(state) => u32::from(state.columns) | u32::from(state.rows) << 16,
        Err(code) => answer(Err(code)),
    }
}
fn inside(state: &State, at: u32) -> Result<(i16, i16), u32> {
    let (column, row) = place(at);
    let is = (0..state.columns as i16).contains(&column) && (0..state.rows as i16).contains(&row);
    is.then_some((column, row)).ok_or(INVALID_PARAMETER)
}
pub extern "win64" fn set_place(handle: Word, at: u32) -> u32 {
    answer(shows(handle).and_then(|state| inside(&state, at)).map(|(column, row)| {
        terminal::write(go(column, row).as_bytes());
    }))
}

/// Windows' colours, blue first, as sequences.
fn colours(attributes: u16) -> String {
    let own = |four: u16| [0, 4, 2, 6, 1, 5, 3, 7][usize::from(four & 7)];
    let (letter, ground) = (attributes & 15, attributes >> 4 & 15);
    let mut text = String::from("\x1b[0");
    if letter != COLOURS {
        text += &alloc::format!(";{}", own(letter) + if letter & 8 != 0 { 90 } else { 30 });
    }
    if ground != 0 {
        text += &alloc::format!(";{}", own(ground) + if ground & 8 != 0 { 100 } else { 40 });
    }
    // COMMON_LVB_REVERSE_VIDEO, and _UNDERSCORE
    text += if attributes & 0x4000 != 0 { ";7" } else { "" };
    text += if attributes & 0x8000 != 0 { ";4" } else { "" };
    text + "m"
}
pub extern "win64" fn set_colours(handle: Word, attributes: u32) -> u32 {
    answer(shows(handle).map(|_| {
        let attributes = attributes as u16;
        CONSOLE.get().colours = attributes;
        terminal::write(colours(attributes).as_bytes());
    }))
}

/// One letter so many times from a place on, in these colours; the cursor stays.
fn fill(state: &State, (column, row): (i16, i16), length: u32, unit: u16, attributes: u16) -> u32 {
    let room = (i32::from(state.rows) - i32::from(row)) * i32::from(state.columns) - i32::from(column);
    let length = length.min(room as u32);
    let own = CONSOLE.get().colours;
    let back = terminal::place();
    let letter = char::from_u32(unit.into()).filter(|c| !c.is_control()).unwrap_or(' ');
    let mut text = colours(attributes);
    // Line by line: the last letter of a line leaves the cursor on it.
    let (mut left, mut column, mut row) = (length, column, row);
    while left != 0 {
        let count = left.min((state.columns as i16 - column) as u32);
        text += &go(column, row);
        text.extend(core::iter::repeat_n(letter, count as usize));
        (left, column, row) = (left - count, 0, row + 1);
    }
    text += &go(back.0 as i16, back.1 as i16);
    text += &colours(own);
    terminal::write(text.as_bytes());
    length
}
pub extern "win64" fn fill_letters(handle: Word, unit: u32, length: u32, at: u32, count: *mut u32) -> u32 {
    let done = shows(handle).and_then(|state| {
        let place = inside(&state, at)?;
        let own = CONSOLE.get().colours;
        let done = fill(&state, place, length, unit as u16, own);
        CONSOLE.get().filled = (place.0, place.1, done, unit as u16);
        Ok(done)
    });
    // SAFETY: the program's.
    answer(done.map(|done| unsafe { count.write(done) }))
}
/// Colours alone can only be given to what was just filled, whose letters are
/// known: that is how a screen is cleared.
pub extern "win64" fn fill_colours(handle: Word, attributes: u32, length: u32, at: u32, count: *mut u32) -> u32 {
    let done = shows(handle).and_then(|state| {
        let place = inside(&state, at)?;
        let (column, row, filled, unit) = CONSOLE.get().filled;
        if (column, row) != place || filled == 0 || length < filled {
            return Err(NOT_SUPPORTED);
        }
        Ok(fill(&state, place, filled, unit, attributes as u16))
    });
    // SAFETY: the program's.
    answer(done.map(|done| unsafe { count.write(done) }))
}

/// `CONSOLE_CURSOR_INFO`: how much of its cell it fills, and whether it is seen.
pub extern "win64" fn cursor(handle: Word, to: *mut [u32; 2]) -> u32 {
    let seen = CONSOLE.get().seen;
    // SAFETY: the program's.
    answer(shows(handle).map(|_| unsafe { to.write_unaligned([25, seen.into()]) }))
}
pub extern "win64" fn set_cursor(handle: Word, from: *const [u32; 2]) -> u32 {
    // SAFETY: the program's.
    let [size, seen] = unsafe { from.read_unaligned() };
    answer(shows(handle).and_then(|_| if (1..=100).contains(&size) { Ok(()) } else { Err(INVALID_PARAMETER) }).map(|()| {
        CONSOLE.get().seen = seen != 0;
        terminal::write(if seen != 0 { b"\x1b[?25h" } else { b"\x1b[?25l" });
    }))
}

pub extern "win64" fn set_handler(handler: Word, add: u32) -> u32 {
    let mut console = CONSOLE.get();
    if handler == 0 {
        console.deaf = add != 0;
    } else if add != 0 {
        console.handlers.push(handler);
    } else if let Some(at) = console.handlers.iter().rposition(|&h| h == handler) {
        console.handlers.remove(at);
    } else {
        drop(console);
        return answer(Err(INVALID_PARAMETER));
    }
    1
}
/// Ctrl-C or Ctrl-Break for this program itself; others can't be told apart.
pub extern "win64" fn generate(event: u32, group: u32) -> u32 {
    if event > 1 {
        return answer(Err(INVALID_PARAMETER));
    }
    if group != 0 && u64::from(group) != wolfos::pid() || process::has_children() {
        return answer(Err(NOT_SUPPORTED));
    }
    if event == 0 && CONSOLE.get().deaf {
        return 1;
    }
    let id = thread::create(0, stopped as *const () as Word, event as Word);
    if let Some(id) = id {
        thread::with(id, |t| t.suspended = 0);
        thread::changed();
    }
    answer(id.map(|_| ()).ok_or(NOT_ENOUGH_MEMORY))
}

// C's `conio.h`.

fn code() -> Option<u16> {
    let mut console = CONSOLE.get();
    if let Some(second) = console.second.take() {
        return Some(second);
    }
    console.asked = true;
    if console.keys.is_empty() {
        console.listen();
    }
    while let Some(key) = console.keys.pop_front() {
        console.rises = false;
        if let Some((first, second)) = key.code() {
            console.second = second;
            return Some(first);
        }
    }
    None
}
/// The next key, unseen; -1 where there are none.
pub extern "efiapi" fn getch() -> i32 {
    if !is_there() {
        return -1;
    }
    thread::wait(thread::FOREVER, code).map_or(-1, i32::from)
}
/// The next `_getch` is this one, if none waits already.
pub extern "efiapi" fn ungetch(key: i32) -> i32 {
    let console = &mut CONSOLE.get();
    match u16::try_from(key) {
        Ok(unit) if console.second.is_none() => {
            console.second = Some(unit);
            key
        }
        _ => -1,
    }
}
pub extern "efiapi" fn getche() -> i32 {
    let key = getch();
    if let Some(letter) = u32::try_from(key).ok().and_then(char::from_u32).filter(|_| CONSOLE.get().second.is_none()) {
        say(letter.encode_utf8(&mut [0; 4]).as_bytes());
    }
    key
}
pub extern "efiapi" fn kbhit() -> i32 {
    if !is_there() {
        return 0;
    }
    is_ready();
    let console = CONSOLE.get();
    (console.second.is_some() || console.keys.iter().any(|key| key.code().is_some())).into()
}
pub extern "efiapi" fn putch(letter: i32) -> i32 {
    say(char::from_u32(letter as u32).unwrap_or('?').encode_utf8(&mut [0; 4]).as_bytes());
    letter
}
pub extern "efiapi" fn cputs(text: *const u8) -> i32 {
    say(narrow(text).as_bytes());
    0
}
pub extern "efiapi" fn cputws(text: *const u16) -> i32 {
    say(wide(text).as_bytes());
    0
}
