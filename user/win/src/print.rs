//! Printing (ADR-0587): winspool's printers, the device contexts of their pages, and
//! comdlg32's questions about them.
//!
//! The printers are those the person keeps with `print`, reached over the network by the
//! Internet Printing Protocol, and one that makes PDF files. A page is a picture, as printers
//! without a language of their own get it: whatever GDI and GDI+ can draw can be printed.

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec, vec::Vec};

use wolfos_ipp::{
    media,
    message::{self, Attribute, Message},
    pages::Pages,
    printer::{self, Errand, Known, Place, Step, World},
};
use wolfos_winpe::paper::{self, FINER, Mode, SHEETS};

use crate::ask::{self, add_line, checked, set_error as answers, text_of, units};
use crate::dialog::{end, frame, item, message_box, part, run_frame};
use crate::global::Global;
use crate::memory::{local_alloc, local_free, local_lock};
use crate::message::send;
use crate::raw::{bytes, get, give, maybe, put};
use crate::socket::{self, Line};
use crate::text::{maybe_narrow, maybe_wide};
use crate::thread::{self, set_error};
use crate::window::{wm, ws};
use crate::{Long, WORD, Word, either, files, gdi};

/// The one that makes files.
const TO_FILE: &str = "PDF file";
/// What the person keeps: one a line, the usual one first.
const LIST: &str = "/data/print/printers";
const CANCELLED: u32 = 1223;
const NO_SUCH_PRINTER: u32 = 1801;
const TOO_SMALL: u32 = 122;
const ACCESS: u32 = 5;
const NO_MEMORY: u32 = 8;
const WRONG_HANDLE: u32 = 6;
const WRONG: u32 = 87;
/// The printer can't be reached, does not take PDF, or gave up.
const NOT_READY: u32 = 21;

fn known() -> Vec<Known> {
    let mut all = Vec::new();
    if let Ok(mut file) = wolfos::File::open(LIST) {
        let mut part = [0; 1024];
        while let Ok(count @ 1..) = file.read(&mut part) {
            if all.len() > 64 * 1024 {
                break;
            }
            all.extend_from_slice(&part[..count]);
        }
    }
    printer::known(core::str::from_utf8(&all).unwrap_or(""))
}
/// All there are, the usual one first.
fn names() -> Vec<String> {
    let mut all: Vec<String> = known().into_iter().map(|one| one.name).collect();
    all.push(TO_FILE.into());
    all
}
fn named(name: &str) -> Option<String> {
    names().into_iter().find(|one| one.eq_ignore_ascii_case(name))
}

// Reaching a printer.

struct Far;
impl World for Far {
    type Link = Line;
    fn call(&mut self, host: &str, port: u16) -> Option<Line> {
        Line::name(wolfos::sys::NET_CONNECT, host, port).ok()
    }
    fn read(&mut self, line: &mut Line, to: &mut [u8]) -> Step {
        let room = to.len().min(1024);
        step(line, |line| line.receive(&mut to[..room]))
    }
    fn write(&mut self, line: &mut Line, from: &[u8]) -> Step {
        step(line, |line| line.send(&from[..from.len().min(1024)]))
    }
    fn now(&mut self) -> u64 {
        wolfos::ticks() * 10
    }
}
/// Neither end has anything now.
const LATER: u64 = 11;
fn step(line: &mut Line, moves: impl FnOnce(&mut Line) -> Result<usize, u64>) -> Step {
    match line.state() {
        Ok(0) => return Step::Later,
        Err(_) => return Step::Over,
        _ => {}
    }
    match moves(line) {
        Err(LATER) => Step::Later,
        Ok(0) | Err(_) => Step::Over,
        Ok(count) => Step::Bytes(count),
    }
}
/// Let it go on; the other threads do meanwhile.
fn goes(errand: &mut Errand<Line>) {
    if !errand.go(&mut Far) {
        thread::wait::<()>(thread::after(10), || None);
    }
}
fn done(errand: &mut Errand<Line>) -> Option<Message> {
    while errand.answer().is_none() {
        goes(errand);
    }
    errand.answer().flatten().cloned()
}

// Documents.

enum Goes {
    File(String, Vec<u8>),
    Printer(Box<Errand<Line>>),
}
struct Job {
    pages: Pages,
    goes: Goes,
}
struct Printer {
    name: String,
    mode: Mode,
    job: Option<Job>,
    /// `SetAbortProc`: asks between pages whether to go on.
    goes_on: Word,
}
/// By the handles of their device contexts.
static PRINTERS: Global<BTreeMap<Word, Printer>> = Global::new(BTreeMap::new());

/// A device context for a printer; 0 if there is none of this name.
pub fn create(name: &str, mode: Option<Mode>) -> Word {
    let Some(name) = named(name) else {
        set_error(NO_SUCH_PRINTER);
        return 0;
    };
    let mode = mode.unwrap_or_default();
    let hdc = gdi::paper_dc(&mode);
    PRINTERS.get().insert(hdc, Printer { name, mode, job: None, goes_on: 0 });
    hdc
}
/// It is deleted, with what was not finished.
pub fn forget(hdc: Word) {
    let gone = PRINTERS.get().remove(&hdc);
    if gone.is_some() {
        drop(gdi::end_page(hdc));
    }
}
fn mode_at(at: *const u8, wide: bool) -> Option<Mode> {
    (!at.is_null()).then(|| {
        let mut mode = Mode::default();
        // How long the program says it is, and never more than is known of it.
        let size = get(at.wrapping_add(letters(wide, 68, 36)).cast::<u16>()) as usize;
        mode.read(bytes(at, size.min(paper::length(wide))), wide);
        mode
    })
}
const fn letters(wide: bool, units: usize, bytes: usize) -> usize {
    if wide { units } else { bytes }
}
fn text_at(at: Word, wide: bool) -> Option<String> {
    if wide { maybe_wide(at as *const u16) } else { maybe_narrow(at as *const u8) }
}

fn dc(driver: Word, device: Word, mode: *const u8, wide: bool) -> Word {
    let (driver, device) = (text_at(driver, wide), text_at(device, wide));
    if [&driver, &device].into_iter().flatten().any(|name| name.eq_ignore_ascii_case("display")) {
        return gdi::window_dc(0, None);
    }
    match device {
        Some(device) => create(&device, mode_at(mode, wide)),
        None => {
            set_error(WRONG);
            0
        }
    }
}
pub extern "win64" fn create_dc_w(driver: Word, device: Word, _port: Word, mode: *const u8) -> Word {
    dc(driver, device, mode, true)
}
pub extern "win64" fn create_dc_a(driver: Word, device: Word, _port: Word, mode: *const u8) -> Word {
    dc(driver, device, mode, false)
}
fn reset(hdc: Word, mode: *const u8, wide: bool) -> Word {
    let Some(mode) = mode_at(mode, wide) else { return 0 };
    match PRINTERS.get().get_mut(&hdc) {
        Some(printer) => printer.mode = mode,
        None => return 0,
    }
    if gdi::set_paper(hdc, &mode) { hdc } else { 0 }
}
pub extern "win64" fn reset_dc_w(hdc: Word, mode: *const u8) -> Word {
    reset(hdc, mode, true)
}
pub extern "win64" fn reset_dc_a(hdc: Word, mode: *const u8) -> Word {
    reset(hdc, mode, false)
}

/// Ask the printer, and begin to tell it of the job.
fn call(name: &str, mode: &Mode, title: &str) -> Result<Box<Errand<Line>>, u32> {
    let place = known().into_iter().find(|one| one.name == name).ok_or(NO_SUCH_PRINTER)?.place;
    socket::permitted(false).map_err(|_| ACCESS)?;
    let mut asks = Errand::new(&mut Far, &place, &printer::what_it_is(&place, 1), false);
    let about = done(&mut asks).ok_or(NOT_READY)?;
    let about = printer::about(&about).ok_or(NOT_READY)?;
    if !printer::takes(about, "application/pdf") {
        return Err(NOT_READY);
    }
    Ok(Box::new(Errand::new(&mut Far, &place, &wished(&place, mode, title), true)))
}
fn wished(place: &Place, mode: &Mode, title: &str) -> Message {
    let mut ask = Message::ask(printer::PRINT_JOB, 2);
    let first = ask.group_mut(message::OPERATION);
    first.set(Attribute::text("printer-uri", message::URI, &place.address()));
    first.set(Attribute::text("requesting-user-name", message::NAME, "wolf"));
    first.set(Attribute::text("job-name", message::NAME, title));
    first.set(Attribute::text("document-format", message::FORMAT, "application/pdf"));
    let sides = match (mode.sides, mode.across) {
        (2, false) | (3, true) => "two-sided-long-edge",
        (2, true) | (3, false) => "two-sided-short-edge",
        _ => "one-sided",
    };
    let job = ask.group_mut(message::JOB);
    job.set(Attribute::number("copies", message::INTEGER, mode.copies.into()));
    job.set(Attribute::text("media", message::KEYWORD, &media::full(&mode.known()).unwrap_or_else(|| mode.known())));
    job.set(Attribute::text("sides", message::KEYWORD, sides));
    job.set(Attribute::text("print-color-mode", message::KEYWORD, if mode.colour { "color" } else { "monochrome" }));
    ask
}

/// SP_ERROR, and why.
fn failed(why: u32) -> i32 {
    set_error(why);
    -1
}
fn start(hdc: Word, about: *const u8, wide: bool) -> i32 {
    let field = |n: usize| if about.is_null() { None } else { text_at(get(about.wrapping_add(n * WORD).cast()), wide) };
    let title: String = field(1).filter(|title| !title.is_empty()).unwrap_or_else(crate::load::program_name).chars().take(80).collect();
    let (name, mode) = match PRINTERS.get().get(&hdc) {
        Some(printer) if printer.job.is_none() => (printer.name.clone(), printer.mode),
        _ => return failed(WRONG_HANDLE),
    };
    // A program may name the file itself, or say that it should be asked for.
    let output = field(2).filter(|output| !output.is_empty());
    let goes = if name == TO_FILE || output.is_some() {
        let path = match output.filter(|output| !output.eq_ignore_ascii_case("FILE:")) {
            Some(path) => Some(files::full(&path)),
            None => ask::pdf_name(&title),
        };
        match path {
            Some(path) => Goes::File(path, Vec::new()),
            None => return failed(CANCELLED),
        }
    } else {
        match call(&name, &mode, &title) {
            Ok(errand) => Goes::Printer(errand),
            Err(why) => return failed(why),
        }
    };
    match PRINTERS.get().get_mut(&hdc) {
        Some(printer) => printer.job = Some(Job { pages: Pages::default(), goes }),
        None => return failed(WRONG_HANDLE),
    }
    static LAST: Global<i32> = Global::new(0);
    let mut last = LAST.get();
    *last += 1;
    *last
}
pub extern "win64" fn start_doc_w(hdc: Word, about: *const u8) -> i32 {
    start(hdc, about, true)
}
pub extern "win64" fn start_doc_a(hdc: Word, about: *const u8) -> i32 {
    start(hdc, about, false)
}
pub extern "win64" fn start_page(hdc: Word) -> i32 {
    if !PRINTERS.get().get(&hdc).is_some_and(|printer| printer.job.is_some()) {
        return failed(WRONG_HANDLE);
    }
    if gdi::begin_page(hdc) { 1 } else { failed(NO_MEMORY) }
}
/// The job, for as long as it is worked on: other threads may run meanwhile.
fn take(hdc: Word) -> Option<Job> {
    PRINTERS.get().get_mut(&hdc)?.job.take()
}
/// These bytes are its next ones. False if nobody takes them any more.
fn tell(job: &mut Job, told: &[u8]) -> bool {
    match &mut job.goes {
        Goes::File(_, all) => {
            let has_room = all.try_reserve(told.len()).is_ok();
            if has_room {
                all.extend_from_slice(told);
            }
            has_room
        }
        Goes::Printer(errand) => told.chunks(16 * 1024).all(|part| {
            while !errand.has_room() && errand.answer().is_none() {
                goes(errand);
            }
            errand.tell(part);
            errand.answer().is_none()
        }),
    }
}
pub extern "win64" fn end_page(hdc: Word) -> i32 {
    let Some(page) = gdi::end_page(hdc) else { return failed(WRONG_HANDLE) };
    let Some(mut job) = take(hdc) else { return failed(WRONG_HANDLE) };
    let (mode, goes_on) = PRINTERS.get().get(&hdc).map_or((Mode::default(), 0), |printer| (printer.mode, printer.goes_on));
    if goes_on != 0 {
        // SAFETY: the program gave this address as such a function.
        let call: extern "win64" fn(Word, i32) -> u32 = unsafe { core::mem::transmute(goes_on as *const ()) };
        if call(hdc, 0) == 0 {
            return failed(CANCELLED);
        }
    }
    let points = mode.points();
    let told = job.pages.page((points.0 as u32, points.1 as u32), &page.pixels, page.width as usize);
    drop(page);
    if !tell(&mut job, &told) {
        return failed(NOT_READY);
    }
    if let Some(printer) = PRINTERS.get().get_mut(&hdc) {
        printer.job = Some(job);
    }
    1
}
pub extern "win64" fn end_doc(hdc: Word) -> i32 {
    // A page that was not ended belongs to nobody.
    drop(gdi::end_page(hdc));
    let Some(mut job) = take(hdc) else { return failed(WRONG_HANDLE) };
    if job.pages.is_empty() {
        // Nothing was printed, and that is no failure.
        return 1;
    }
    let rest = core::mem::take(&mut job.pages).end();
    if !tell(&mut job, &rest) {
        return failed(NOT_READY);
    }
    match job.goes {
        Goes::File(path, all) => match files::replace(&path, &all) {
            Ok(()) => 1,
            Err(why) => failed(why),
        },
        Goes::Printer(mut errand) => {
            errand.told();
            if done(&mut errand).is_some_and(|answer| answer.code < 0x100) { 1 } else { failed(NOT_READY) }
        }
    }
}
pub extern "win64" fn abort_doc(hdc: Word) -> i32 {
    drop(gdi::end_page(hdc));
    if take(hdc).is_some() { 1 } else { failed(WRONG_HANDLE) }
}
pub extern "win64" fn set_abort(hdc: Word, call: Word) -> i32 {
    match PRINTERS.get().get_mut(&hdc) {
        Some(printer) => {
            printer.goes_on = call;
            1
        }
        None => failed(WRONG_HANDLE),
    }
}
/// The older way to ask what a printer can: QUERYESCSUPPORT, and the page's size and place.
pub extern "win64" fn escape(hdc: Word, what: i32, _count: i32, from: *const i32, to: *mut (i32, i32)) -> i32 {
    let Some(mode) = PRINTERS.get().get(&hdc).map(|printer| printer.mode) else { return 0 };
    match what {
        8 if !from.is_null() => matches!(get(from), 8 | 12..=14).into(),
        12 | 13 | 14 => {
            maybe(to, if what == 12 { mode.pixels() } else if what == 13 { (0, 0) } else { (100, 100) });
            1
        }
        _ => 0,
    }
}

// winspool.

/// One word of a structure that is told in one piece with what it points at.
enum Told {
    Text(Option<String>),
    Number(u32),
    Mode(Box<(String, Mode)>),
}
/// The structures, one behind the other, then what they point at. Also how much there is of
/// it, if it does not fit.
fn told(all: &[Vec<Told>], to: Word, most: u32, needed: *mut u32, wide: bool) -> Result<(), u32> {
    let size = |one: &Told| if matches!(one, Told::Number(_)) { 4 } else { WORD };
    let mut heads: Vec<u8> = Vec::new();
    let mut points: Vec<(usize, Vec<u8>)> = Vec::new();
    for one in all {
        for field in one {
            heads.resize(heads.len().next_multiple_of(size(field)), 0);
            match field {
                Told::Number(number) => heads.extend_from_slice(&number.to_le_bytes()),
                Told::Text(None) => heads.resize(heads.len() + WORD, 0),
                Told::Text(Some(text)) => {
                    let text = if wide { units(text).into_iter().chain([0]).flat_map(u16::to_le_bytes).collect() } else { text.bytes().chain([0]).collect() };
                    points.push((heads.len(), text));
                    heads.resize(heads.len() + WORD, 0);
                }
                Told::Mode(mode) => {
                    points.push((heads.len(), mode.1.write(&mode.0, wide)));
                    heads.resize(heads.len() + WORD, 0);
                }
            }
        }
        heads.resize(heads.len().next_multiple_of(WORD), 0);
    }
    for (at, bytes) in points {
        heads.resize(heads.len().next_multiple_of(4), 0);
        let place = to.wrapping_add(heads.len() as Word);
        heads[at..at + WORD].copy_from_slice(&place.to_le_bytes()[..WORD]);
        heads.extend_from_slice(&bytes);
    }
    maybe(needed, heads.len() as u32);
    if heads.is_empty() {
        return Ok(());
    }
    if to == 0 || (most as usize) < heads.len() {
        return Err(TOO_SMALL);
    }
    give(to as *mut u8, &heads);
    Ok(())
}
fn port(name: &str) -> &'static str {
    if name == TO_FILE { "FILE:" } else { "IPP" }
}
/// PRINTER_INFO_1, 2, 4 and 5.
fn described(name: &str, level: u32, is_usual: bool) -> Option<Vec<Told>> {
    let text = |text: &str| Told::Text(Some(text.into()));
    // PRINTER_ATTRIBUTE_LOCAL, _DEFAULT
    let kind = 0x40 | if is_usual { 4 } else { 0 };
    Some(match level {
        // PRINTER_ENUM_ICON8
        1 => vec![Told::Number(0x80_0000), text(name), text(name), text("")],
        2 => {
            let mut all = vec![Told::Text(None), text(name), text(""), text(port(name)), text("WolfOS"), text(""), text("")];
            all.extend([Told::Mode(Box::new((name.into(), Mode::default()))), text(""), text("winprint"), text("EMF"), text(""), Told::Text(None)]);
            all.extend([kind, 1, 0, 0, 0, 0, 0, 0].map(Told::Number));
            all
        }
        4 => vec![text(name), Told::Text(None), Told::Number(kind)],
        5 => vec![text(name), text(port(name)), Told::Number(kind), Told::Number(0), Told::Number(0)],
        _ => return None,
    })
}
fn printers(flags: u32, level: u32, to: Word, most: u32, needed: *mut u32, count: *mut u32, wide: bool) -> u32 {
    maybe(count, 0);
    // PRINTER_ENUM_DEFAULT and _LOCAL; others are of a server's.
    let all = if flags & 3 != 0 { names() } else { Vec::new() };
    let all: Option<Vec<_>> = all.iter().enumerate().filter(|(n, _)| flags & 2 != 0 || *n == 0).map(|(n, name)| described(name, level, n == 0)).collect();
    let Some(all) = all else { return no(124) };
    match told(&all, to, most, needed, wide) {
        Ok(()) => {
            maybe(count, all.len() as u32);
            1
        }
        Err(why) => no(why),
    }
}
fn no(why: u32) -> u32 {
    set_error(why);
    0
}
pub extern "win64" fn printers_w(flags: u32, _name: Word, level: u32, to: Word, most: u32, needed: *mut u32, count: *mut u32) -> u32 {
    printers(flags, level, to, most, needed, count, true)
}
pub extern "win64" fn printers_a(flags: u32, _name: Word, level: u32, to: Word, most: u32, needed: *mut u32, count: *mut u32) -> u32 {
    printers(flags, level, to, most, needed, count, false)
}
fn give_text(text: &str, to: Word, wide: bool) {
    if wide {
        give(to as *mut u16, &units(text).into_iter().chain([0]).collect::<Vec<_>>());
    } else {
        give(to as *mut u8, &text.bytes().chain([0]).collect::<Vec<_>>());
    }
}
fn usual(to: Word, count: *mut u32, wide: bool) -> u32 {
    if count.is_null() {
        return no(WRONG);
    }
    let name = names().remove(0);
    let needed = if wide { units(&name).len() } else { name.len() } as u32 + 1;
    let most = get(count);
    put(count, needed);
    if to == 0 || most < needed {
        return no(TOO_SMALL);
    }
    give_text(&name, to, wide);
    1
}
pub extern "win64" fn usual_w(to: Word, count: *mut u32) -> u32 {
    usual(to, count, true)
}
pub extern "win64" fn usual_a(to: Word, count: *mut u32) -> u32 {
    usual(to, count, false)
}

/// Handles of opened printers: which of the names.
static OPEN: Global<(Word, BTreeMap<Word, String>)> = Global::new((0x50_0000, BTreeMap::new()));
fn open(name: Word, to: *mut Word, wide: bool) -> u32 {
    maybe(to, 0);
    let Some(name) = text_at(name, wide).and_then(|name| named(&name)) else { return no(NO_SUCH_PRINTER) };
    let mut open = OPEN.get();
    open.0 += 4;
    let handle = open.0;
    open.1.insert(handle, name);
    maybe(to, handle);
    1
}
pub extern "win64" fn open_w(name: Word, to: *mut Word, _defaults: Word) -> u32 {
    open(name, to, true)
}
pub extern "win64" fn open_a(name: Word, to: *mut Word, _defaults: Word) -> u32 {
    open(name, to, false)
}
pub extern "win64" fn close(handle: Word) -> u32 {
    if OPEN.get().1.remove(&handle).is_some() { 1 } else { no(WRONG_HANDLE) }
}
fn about(handle: Word, level: u32, to: Word, most: u32, needed: *mut u32, wide: bool) -> u32 {
    let Some(name) = OPEN.get().1.get(&handle).cloned() else { return no(WRONG_HANDLE) };
    let Some(one) = described(&name, level, names()[0] == name) else { return no(124) };
    match told(&[one], to, most, needed, wide) {
        Ok(()) => 1,
        Err(why) => no(why),
    }
}
pub extern "win64" fn about_w(handle: Word, level: u32, to: Word, most: u32, needed: *mut u32) -> u32 {
    about(handle, level, to, most, needed, true)
}
pub extern "win64" fn about_a(handle: Word, level: u32, to: Word, most: u32, needed: *mut u32) -> u32 {
    about(handle, level, to, most, needed, false)
}
/// `StartDocPrinter`: bytes of a printer's own language, which none of these takes.
pub extern "win64" fn no_raw(_handle: Word, _level: u32, _about: Word) -> u32 {
    // ERROR_INVALID_DATATYPE
    no(1804)
}

/// `DocumentProperties`: DM_OUT_BUFFER 2, DM_IN_PROMPT 4, DM_IN_BUFFER 8.
fn properties(owner: Word, handle: Word, name: Word, to: *mut u8, from: *const u8, how: u32, wide: bool) -> i32 {
    let opened = OPEN.get().1.get(&handle).cloned();
    let Some(name) = opened.or_else(|| named(&text_at(name, wide)?)) else { return failed(NO_SUCH_PRINTER) };
    if how == 0 {
        return paper::length(wide) as i32;
    }
    let mut mode = if how & 8 != 0 { mode_at(from, wide) } else { None }.unwrap_or_default();
    if how & 4 != 0 {
        match question(owner, "Printer", Asked { name: name.clone(), mode, ..Asked::default() }, false) {
            Some(asked) => mode = asked.mode,
            None => return 2,
        }
    }
    if how & 2 != 0 && !to.is_null() {
        give(to, &mode.write(&name, wide));
    }
    1
}
pub extern "win64" fn properties_w(owner: Word, handle: Word, name: Word, to: *mut u8, from: *const u8, how: u32) -> i32 {
    properties(owner, handle, name, to, from, how, true)
}
pub extern "win64" fn properties_a(owner: Word, handle: Word, name: Word, to: *mut u8, from: *const u8, how: u32) -> i32 {
    properties(owner, handle, name, to, from, how, false)
}
/// `DeviceCapabilities`: DC_*.
fn can(name: Word, what: u16, to: Word, wide: bool) -> i32 {
    if text_at(name, wide).and_then(|name| named(&name)).is_none() {
        return failed(NO_SUCH_PRINTER);
    }
    let texts = |most: usize, all: &[&str]| {
        if to != 0 {
            let each = most * if wide { 2 } else { 1 };
            all.iter().enumerate().for_each(|(n, text)| give_text(text, to + (n * each) as Word, wide));
        }
        all.len() as i32
    };
    let count = SHEETS.len() as i32;
    match what {
        1 => paper::FIELDS as i32,
        2 => {
            if to != 0 {
                give(to as *mut u16, &SHEETS.map(|sheet| sheet.number as u16));
            }
            count
        }
        3 => {
            if to != 0 {
                give(to as *mut (i32, i32), &SHEETS.map(|sheet| sheet.size));
            }
            count
        }
        // The smallest and the largest, the width below the height.
        4 => 900 | 1200 << 16,
        5 => 2970 | 4200 << 16,
        6 => {
            if to != 0 {
                put(to as *mut u16, 7);
            }
            1
        }
        12 => texts(24, &["Automatic"]),
        7 | 22 | 32 => 1,
        8 => paper::length(wide) as i32,
        9 => 0,
        10 => 0x401,
        11 => 0x600,
        13 => {
            if to != 0 {
                give(to as *mut (i32, i32), &FINER.map(|dpi| (dpi.into(), dpi.into())));
            }
            FINER.len() as i32
        }
        16 => texts(64, &SHEETS.map(|sheet| sheet.name)),
        // It turns the page by this much.
        17 => 90,
        18 => 999,
        _ => -1,
    }
}
pub extern "win64" fn can_w(name: Word, _port: Word, what: u16, to: Word, _mode: Word) -> i32 {
    can(name, what, to, true)
}
pub extern "win64" fn can_a(name: Word, _port: Word, what: u16, to: Word, _mode: Word) -> i32 {
    can(name, what, to, false)
}

// The question before printing.

#[derive(Clone, Default)]
struct Asked {
    name: String,
    mode: Mode,
    /// 0 all, 1 what is marked, 2 the pages `pages`.
    range: u32,
    pages: (u32, u32),
    /// What of `range` can't be chosen.
    never: [bool; 3],
    first_and_last: (u32, u32),
}
static ASKED: Global<Vec<(Word, Asked)>> = Global::new(Vec::new());
const PRINTER: i32 = 10;
const SHEET: i32 = 11;
const ACROSS: i32 = 12;
const COPIES: i32 = 13;
const BOTH: i32 = 14;
const GRAY: i32 = 15;
const RANGE: i32 = 20;
const FROM: i32 = 23;
const TO: i32 = 24;

/// What stands in the window now; None if a number is none.
fn read(window: Word, asked: &Asked) -> Option<Asked> {
    let chosen = |id: i32| send(item(window, id), 0x147, 0, 0) as usize;
    let number = |id: i32| text_of(window, id).trim().parse::<u32>().ok();
    let mut asked = asked.clone();
    asked.name = names().get(chosen(PRINTER)).cloned().unwrap_or(asked.name);
    if let Some(sheet) = SHEETS.get(chosen(SHEET)) {
        (asked.mode.sheet, asked.mode.size) = (sheet.number, sheet.size);
    }
    asked.mode.across = chosen(ACROSS) == 1;
    asked.mode.copies = number(COPIES).filter(|count| (1..=999).contains(count))? as i16;
    if checked(window, BOTH) != (asked.mode.sides != 1) {
        asked.mode.sides = if checked(window, BOTH) { 2 } else { 1 };
    }
    asked.mode.colour = !checked(window, GRAY);
    if item(window, RANGE) != 0 {
        asked.range = (0..3).find(|n| checked(window, RANGE + *n as i32)).unwrap_or(0);
        if asked.range == 2 {
            let (first, last) = asked.first_and_last;
            let inside = |page: &u32| last == 0 || (first..=last).contains(page);
            asked.pages = (number(FROM).filter(inside)?, number(TO).filter(inside)?);
            if asked.pages.0 > asked.pages.1 {
                return None;
            }
        }
    }
    Some(asked)
}
extern "win64" fn question_proc(window: Word, what: u32, w: Word, _l: Long) -> Long {
    if what != wm::COMMAND {
        return 0;
    }
    match ((w & 0xffff) as i32, w >> 16 & 0xffff) {
        (1, _) => {
            let before = ASKED.get().iter().find(|one| one.0 == window).map(|one| one.1.clone());
            match before.and_then(|before| read(window, &before)) {
                Some(asked) => {
                    if let Some(one) = ASKED.get().iter_mut().find(|one| one.0 == window) {
                        one.1 = asked;
                    }
                    end(window, 1);
                }
                None => {
                    message_box(window, "Copies go from 1 to 999, and pages from the first to the last there is.", "Print", 0x30);
                }
            }
        }
        (2, _) => {
            end(window, 0);
        }
        // Whoever types a page means it.
        (FROM | TO, 0x300) => (0..3).for_each(|n| {
            send(item(window, RANGE + n), 0xf1, Word::from(n == 2), 0);
        }),
        _ => return 0,
    }
    1
}
/// Ask for the printer, the sheet and, if `ranges`, for the pages.
fn question(owner: Word, title: &str, asked: Asked, ranges: bool) -> Option<Asked> {
    let high = if ranges { 312 } else { 216 };
    let made = frame(owner, title, (380, high), question_proc);
    let window = made.0;
    if window == 0 {
        return None;
    }
    let label = |text: &str, y: i32| part(window, "Static", &units(text), 0x200, (12, y, 90, 22), 0xffff);
    let combo = |all: &[&str], now: usize, y: i32, id: i32| {
        let combo = part(window, "ComboBox", &[], ws::TABSTOP | 3 | ws::VSCROLL, (106, y, 260, 200), id as Word);
        all.iter().for_each(|text| add_line(combo, text));
        send(combo, 0x14e, now as Word, 0);
        combo
    };
    let check = |text: &str, on: bool, x: i32, id: i32| {
        let check = part(window, "Button", &units(text), ws::TABSTOP | 3, (x, 134, 130, 20), id as Word);
        send(check, 0xf1, on.into(), 0);
    };
    let (mode, names) = (asked.mode, names());
    label("&Printer:", 12);
    let first = combo(&names.iter().map(String::as_str).collect::<Vec<_>>(), names.iter().position(|name| *name == asked.name).unwrap_or(0), 12, PRINTER);
    label("&Sheet:", 42);
    // One of the program's own size stays if none is chosen.
    combo(&SHEETS.map(|sheet| sheet.name), SHEETS.iter().position(|sheet| sheet.number == mode.sheet).unwrap_or(usize::MAX), 42, SHEET);
    label("&Orientation:", 72);
    combo(&["Upright", "Across"], mode.across.into(), 72, ACROSS);
    label("&Copies:", 102);
    // ES_NUMBER
    part(window, "Edit", &units(&alloc::format!("{}", mode.copies)), ws::TABSTOP | 0x2000, (106, 102, 50, 22), COPIES as Word);
    check("On &both sides", mode.sides != 1, 106, BOTH);
    check("In &gray", !mode.colour, 240, GRAY);
    if ranges {
        for (n, text) in ["&All pages", "What is &marked", "Pages &from"].into_iter().enumerate() {
            let style = 9 | if n == 0 { ws::TABSTOP | ws::GROUP } else { 0 } | if asked.never[n] { ws::DISABLED } else { 0 };
            let one = part(window, "Button", &units(text), style, (12, 166 + 26 * n as i32, 110, 20), (RANGE + n as i32) as Word);
            send(one, 0xf1, Word::from(asked.range == n as u32), 0);
        }
        let field = |page: u32, x: i32, id: i32| {
            let off = if asked.never[2] { ws::DISABLED } else { 0 };
            part(window, "Edit", &units(&alloc::format!("{page}")), ws::TABSTOP | ws::GROUP | 0x2000 | off, (x, 216, 50, 22), id as Word);
        };
        field(asked.pages.0, 126, FROM);
        part(window, "Static", &units("to"), 0x200 | 1, (180, 216, 26, 22), 0xffff);
        field(asked.pages.1, 210, TO);
        // Setting the texts has chosen the last one.
        (0..3).for_each(|n| {
            send(item(window, RANGE + n), 0xf1, Word::from(asked.range == n as u32), 0);
        });
    }
    part(window, "Button", &units(if ranges { "Print" } else { "OK" }), ws::TABSTOP | ws::GROUP | 1, (190, high - 38, 84, 26), 1);
    part(window, "Button", &units("Cancel"), ws::TABSTOP, (282, high - 38, 84, 26), 2);
    ASKED.get().push((window, asked));
    let answer = run_frame(made, first, 1);
    let mut all = ASKED.get();
    let at = all.iter().position(|one| one.0 == window)?;
    let asked = all.remove(at).1;
    (answer == 1).then_some(asked)
}

/// What a program gives and gets by the handles of `hDevMode` and `hDevNames`.
fn read_handles(mode: Word, names_: Word, wide: bool) -> (String, Mode) {
    let mut name = None;
    if names_ != 0 {
        let at = local_lock(names_);
        let device = get((at as *const u16).wrapping_add(1)) as usize;
        name = text_at(at + (device * letters(wide, 2, 1)) as Word, wide).and_then(|name| named(&name));
    }
    let given = mode_at(local_lock(mode) as *const u8, wide);
    // Without `hDevNames` it is the mode that names the printer.
    if name.is_none() && given.is_some() {
        name = text_at(local_lock(mode), wide).and_then(|name| named(&name));
    }
    (name.unwrap_or_else(|| names().remove(0)), given.unwrap_or_default())
}
fn new_handles(at: *mut u8, name: &str, mode: &Mode, wide: bool) {
    let places = [2, 3].map(|n| at.wrapping_add(n * WORD).cast::<Word>());
    places.into_iter().map(|at| get(at)).filter(|old| *old != 0).for_each(|old| {
        local_free(old);
    });
    let mode = mode.write(name, wide);
    let handle = local_alloc(0x42, mode.len() as Word);
    if handle != 0 {
        give(local_lock(handle) as *mut u8, &mode);
    }
    put(places[0], handle);
    let parts = ["winspool", name, port(name)];
    // Counted in letters, from where the offsets themselves begin.
    let mut offset = letters(wide, 4, 8);
    let mut offsets = [0u16; 4];
    let mut text = String::new();
    for (n, one) in parts.into_iter().enumerate() {
        offsets[n] = offset as u16;
        offset += if wide { units(one).len() } else { one.len() } + 1;
        text.push_str(one);
        text.push('\0');
    }
    // DN_DEFAULTPRN
    offsets[3] = (names()[0] == name).into();
    let handle = local_alloc(0x42, 8 + 2 * (text.len() as Word + 1));
    if handle != 0 {
        let to = local_lock(handle);
        give(to as *mut u16, &offsets);
        if wide {
            give((to + 8) as *mut u16, &units(&text));
        } else {
            give((to + 8) as *mut u8, text.as_bytes());
        }
    }
    put(places[1], handle);
}

// PD_*
const MARKED: u32 = 1;
const PAGES: u32 = 2;
const NO_MARKED: u32 = 4;
const NO_PAGES: u32 = 8;
const COLLATE: u32 = 0x10;
const TO_A_FILE: u32 = 0x20;
const SETUP: u32 = 0x40;
const RETURN_DC: u32 = 0x100;
const RETURN_IC: u32 = 0x200;
const RETURN_DEFAULT: u32 = 0x400;
const MODE_COPIES: u32 = 0x4_0000;

/// PRINTDLG: the owner, hDevMode, hDevNames, the device context, the flags at 40 or 20, then
/// the pages and copies in words of 16 bits.
fn print(at: *mut u8, wide: bool) -> u32 {
    answers(0);
    let flags_at = at.wrapping_add(either(40, 20)).cast::<u32>();
    let word = |n: usize| at.wrapping_add(either(44, 24) + 2 * n).cast::<u16>();
    let handles = [2, 3].map(|n| get(at.wrapping_add(n * WORD).cast::<Word>()));
    let flags = get(flags_at);
    if flags & RETURN_DEFAULT != 0 && handles != [0; 2] {
        // PDERR_RETDEFFAILURE
        answers(0x1003);
        return 0;
    }
    let (name, mut mode) = read_handles(handles[0], handles[1], wide);
    if handles[0] == 0 {
        mode.copies = (get(word(4)) as i16).clamp(1, 999);
        mode.collate = flags & COLLATE != 0;
    }
    let mut asked = Asked {
        name,
        mode,
        range: if flags & PAGES != 0 { 2 } else { flags & MARKED },
        pages: (get(word(0)).into(), get(word(1)).into()),
        never: [false, flags & NO_MARKED != 0, flags & NO_PAGES != 0],
        first_and_last: (get(word(2)).into(), get(word(3)).into()),
    };
    if flags & RETURN_DEFAULT == 0 {
        let is_setup = flags & SETUP != 0;
        match question(get(at.wrapping_add(WORD).cast()), if is_setup { "Print Setup" } else { "Print" }, asked, !is_setup) {
            Some(new) => asked = new,
            None => return 0,
        }
    }
    let mut new = flags & !(MARKED | PAGES | COLLATE | TO_A_FILE);
    new |= [0, MARKED, PAGES][asked.range as usize % 3] | if asked.mode.collate { COLLATE } else { 0 };
    if asked.range == 2 {
        put(word(0), asked.pages.0 as u16);
        put(word(1), asked.pages.1 as u16);
    }
    // The copies are either the program's to make, or stand in the mode.
    let copies = asked.mode.copies;
    if flags & MODE_COPIES != 0 {
        put(word(4), 1);
    } else {
        put(word(4), copies as u16);
        asked.mode.copies = 1;
    }
    put(flags_at, new);
    new_handles(at, &asked.name, &asked.mode, wide);
    if flags & (RETURN_DC | RETURN_IC) != 0 {
        put(at.wrapping_add(4 * WORD).cast(), create(&asked.name, Some(asked.mode)));
    }
    1
}
pub extern "win64" fn print_w(at: *mut u8) -> u32 {
    print(at, true)
}
pub extern "win64" fn print_a(at: *mut u8) -> u32 {
    print(at, false)
}
/// PRINTDLGEX: as above, but with a list of ranges and more flags; it answers what was
/// pressed: PD_RESULT_CANCEL 0, PD_RESULT_PRINT 1.
pub extern "win64" fn print_ex(at: *mut u8) -> u32 {
    answers(0);
    let place = |long: usize, short: usize| at.wrapping_add(either(long, short));
    let handles = [2, 3].map(|n| get(at.wrapping_add(n * WORD).cast::<Word>()));
    let flags_at = place(40, 20).cast::<u32>();
    let flags = get(flags_at);
    let ranges = get(place(64, 40).cast::<*mut (u32, u32)>());
    let has_ranges = get(place(56, 36).cast::<u32>()) != 0 && !ranges.is_null();
    let (name, mut mode) = read_handles(handles[0], handles[1], true);
    let copies_at = place(80, 52).cast::<u32>();
    if handles[0] == 0 {
        mode.copies = get(copies_at).clamp(1, 999) as i16;
    }
    let mut asked = Asked {
        name,
        mode,
        range: if flags & PAGES != 0 { 2 } else { flags & MARKED },
        pages: if has_ranges && get(place(52, 32).cast::<u32>()) != 0 { get(ranges) } else { (1, 1) },
        never: [false, flags & NO_MARKED != 0, flags & NO_PAGES != 0 || !has_ranges],
        first_and_last: (get(place(72, 44).cast()), get(place(76, 48).cast())),
    };
    let result = place(132, 80).cast::<u32>();
    put(result, 1);
    if flags & RETURN_DEFAULT == 0 {
        match question(get(at.wrapping_add(WORD).cast()), "Print", asked, true) {
            Some(new) => asked = new,
            None => {
                put(result, 0);
                return 0;
            }
        }
    }
    if asked.range == 2 && has_ranges {
        put(place(52, 32).cast::<u32>(), 1);
        put(ranges, asked.pages);
    }
    put(flags_at, flags & !(MARKED | PAGES | COLLATE | TO_A_FILE) | [0, MARKED, PAGES][asked.range as usize % 3] | if asked.mode.collate { COLLATE } else { 0 });
    if flags & MODE_COPIES != 0 {
        put(copies_at, 1);
    } else {
        put(copies_at, asked.mode.copies as u32);
        asked.mode.copies = 1;
    }
    new_handles(at, &asked.name, &asked.mode, true);
    if flags & (RETURN_DC | RETURN_IC) != 0 {
        put(at.wrapping_add(4 * WORD).cast(), create(&asked.name, Some(asked.mode)));
    }
    0
}
/// PAGESETUPDLG: the flags at 32 or 16, the sheet's size, the least margins and the margins.
fn page(at: *mut u8, wide: bool) -> u32 {
    answers(0);
    let place = |n: usize| at.wrapping_add(either(32, 16) + 4 * n).cast::<i32>();
    let flags = get(place(0));
    let handles = [2, 3].map(|n| get(at.wrapping_add(n * WORD).cast::<Word>()));
    if flags & 0x400 != 0 && handles != [0; 2] {
        answers(0x1003);
        return 0;
    }
    let (name, mode) = read_handles(handles[0], handles[1], wide);
    let mut asked = Asked { name, mode, ..Asked::default() };
    if flags & 0x400 == 0 {
        match question(get(at.wrapping_add(WORD).cast()), "Page Setup", asked, false) {
            Some(new) => asked = new,
            None => return 0,
        }
    }
    // PSD_INTHOUSANDTHSOFINCHES, or hundredths of a millimetre.
    let inches = flags & 4 != 0;
    let (wide_, high) = asked.mode.size;
    let (across, down) = if asked.mode.across { (high, wide_) } else { (wide_, high) };
    let of = |tenths: i32| if inches { (tenths * 1000 + 127) / 254 } else { tenths * 10 };
    put(place(1), of(across));
    put(place(2), of(down));
    // PSD_MARGINS: the program's; else an inch.
    if flags & 2 == 0 {
        (7..11).for_each(|n| put(place(n), of(254)));
    }
    new_handles(at, &asked.name, &asked.mode, wide);
    1
}
pub extern "win64" fn page_w(at: *mut u8) -> u32 {
    page(at, true)
}
pub extern "win64" fn page_a(at: *mut u8) -> u32 {
    page(at, false)
}
