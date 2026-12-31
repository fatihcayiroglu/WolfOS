//! Property sheets: a window with a tab for each page, whose dialogs are the
//! program's (`PropertySheet`, ADR-0573).

use alloc::{collections::BTreeMap, string::String, vec::Vec};

use crate::{Long, WORD, Word, either};
use crate::common::measure;
use crate::dialog::{self, frame, part};
use crate::files::error::{INVALID_PARAMETER, NOT_SUPPORTED};
use crate::gdi;
use crate::global::Global;
use crate::message::{focus, focused, send};
use crate::raw::{get, put};
use crate::text::{maybe_narrow, maybe_wide};
use crate::thread::set_error;
use crate::window::{self, wm, ws};
use wolfos_winpe::draw::Place;
use wolfos_winpe::resource;

/// What pages are told: PSN_*
const SET_ACTIVE: i32 = -200;
const KILL_ACTIVE: i32 = -201;
const APPLY: i32 = -202;
const RESET: i32 = -203;
const ASK_CANCEL: i32 = -209;
/// Of the sheet itself: the tabs, and "Apply" beside IDOK and IDCANCEL.
const TABS: i32 = 0x3020;
const APPLY_NOW: i32 = 0x3021;

/// A PROPSHEETPAGE of the program's, copied, and its dialog once it was seen.
#[derive(Clone)]
struct Page {
    record: Vec<Word>,
    wide: bool,
    window: Word,
    changed: bool,
}
impl Page {
    fn read(at: *const u8, wide: bool) -> Self {
        let size = (get(at.cast::<u32>()) as usize).clamp(8 + 6 * WORD, 256);
        let mut record = alloc::vec![0; size.div_ceil(WORD).max(16)];
        // SAFETY: there is room for so many bytes; the record says how many it has.
        unsafe { record.as_mut_ptr().cast::<u8>().copy_from_nonoverlapping(at, size) };
        Self { record, wide, window: 0, changed: false }
    }
    fn at(&self) -> *const u8 {
        self.record.as_ptr().cast()
    }
    fn flags(&self) -> u32 {
        get(self.at().wrapping_add(4).cast())
    }
    /// Module 0, template 1, icon 2, title 3, procedure 4, parameter 5, callback 6.
    fn field(&self, n: usize) -> Word {
        get(self.at().wrapping_add(8 + n * WORD).cast())
    }
    fn template(&self) -> Option<*const u8> {
        // PSP_DLGINDIRECT
        if self.flags() & 1 != 0 { Some(self.field(1) as *const u8) } else { dialog::template_of(self.field(0), self.field(1), self.wide) }
    }
    fn dialog(&self) -> Option<resource::Dialog> {
        let template = self.template()?.cast::<u16>();
        resource::dialog(&|n| Some(get(template.wrapping_add(n))))
    }
    fn title(&self) -> String {
        // PSP_USETITLE
        let own = (self.flags() & 8 != 0).then(|| words(self.field(0), self.field(3), self.wide)).flatten();
        own.or_else(|| self.dialog().map(|dialog| dialog.title)).unwrap_or_default()
    }
    /// PSPCB_RELEASE 1, PSPCB_CREATE 2
    fn call(&mut self, what: u32) {
        // PSP_USECALLBACK
        if self.flags() & 0x80 != 0 && self.field(6) != 0 {
            // SAFETY: the program said that this is a function of this kind.
            let call: extern "win64" fn(Word, u32, *mut Word) -> u32 = unsafe { core::mem::transmute(self.field(6)) };
            call(0, what, self.record.as_mut_ptr());
        }
    }
}
/// A text, or its number among the module's.
fn words(module: Word, at: Word, wide: bool) -> Option<String> {
    if at != 0 && at >> 16 == 0 {
        return crate::sign::string(module, at as u32).map(|units| String::from_utf16_lossy(&units));
    }
    if wide { maybe_wide(at as *const u16) } else { maybe_narrow(at as *const u8) }
}

struct Sheet {
    pages: Vec<Page>,
    /// The page that is seen, and where pages are.
    now: usize,
    area: Place,
    tabs: Word,
    saved: bool,
}
#[derive(Default)]
struct State {
    last: Word,
    /// Pages made by themselves, until a sheet takes them.
    pages: BTreeMap<Word, Page>,
    sheets: BTreeMap<Word, Sheet>,
}
static STATE: Global<State> = Global::new(State { last: 0x5900_0000, pages: BTreeMap::new(), sheets: BTreeMap::new() });
fn with<R>(window: Word, f: impl FnOnce(&mut Sheet) -> R) -> Option<R> {
    STATE.get().sheets.get_mut(&window).map(f)
}

fn new_page(at: *const u8, wide: bool) -> Word {
    let mut page = Page::read(at, wide);
    page.call(0);
    let mut state = STATE.get();
    state.last += 8;
    let handle = state.last;
    state.pages.insert(handle, page);
    handle
}
pub extern "win64" fn new_page_w(at: *const u8) -> Word {
    new_page(at, true)
}
pub extern "win64" fn new_page_a(at: *const u8) -> Word {
    new_page(at, false)
}
pub extern "win64" fn end_page(handle: Word) -> u32 {
    let page = STATE.get().pages.remove(&handle);
    page.map(|mut page| page.call(1)).is_some().into()
}

/// Tell a page something, as PSHNOTIFY: what it answers.
fn say(sheet: Word, page: Word, code: i32, more: Word) -> Long {
    #[repr(C)]
    struct Told {
        from: Word,
        id: Word,
        code: i32,
        more: Word,
    }
    let told = Told { from: sheet, id: 0, code, more };
    if page == 0 { 0 } else { send(page, wm::NOTIFY, 0, &raw const told as Long) }
}

/// See another page: false if the one that is seen does not let go.
fn turn(sheet: Word, to: usize) -> bool {
    let Some((now, count)) = with(sheet, |s| (s.now, s.pages.len())) else { return false };
    let window_of = |n: usize| with(sheet, |s| s.pages.get(n).map(|page| page.window)).flatten().unwrap_or(0);
    let old = window_of(now);
    if to >= count || old != 0 && now != to && say(sheet, old, KILL_ACTIVE, 0) != 0 {
        return false;
    }
    if window_of(to) == 0 {
        let Some((mut page, area)) = with(sheet, |s| (s.pages[to].clone(), s.area)) else { return false };
        page.call(2);
        // The dialog gets the record itself, which stays where it is.
        let at = with(sheet, |s| s.pages[to].at()).unwrap_or(core::ptr::null());
        let window = page.template().map_or(0, |template| dialog::make_page(page.field(0), template, sheet, page.field(4), at as Long, page.wide));
        if window == 0 {
            return false;
        }
        with(sheet, |s| s.pages[to].window = window);
        window::set_place(window, 0, area.left, area.top, area.width(), area.height(), window::NOACTIVATE);
    }
    let new = window_of(to);
    let had = focused();
    if old != 0 && old != new {
        window::show_window_as(old, 0);
    }
    with(sheet, |s| s.now = to);
    // TCM_SETCURSEL
    let tabs = with(sheet, |s| s.tabs).unwrap_or(0);
    send(tabs, 0x130c, to as Word, 0);
    // A page may ask for another one: 0 this, -1 the next, or a dialog's number.
    say(sheet, new, SET_ACTIVE, 0);
    window::show_window_as(new, 5);
    if had == 0 || window::is_child(old, had) != 0 {
        let first = dialog::next_tab_item(new, 0, 0);
        focus(if first != 0 { first } else { tabs });
    }
    true
}

/// Every page that was seen is asked to save: false if one does not want to.
fn save(sheet: Word, closes: bool) -> bool {
    let Some((now, pages)) = with(sheet, |s| (s.now, s.pages.iter().map(|page| page.window).collect::<Vec<_>>())) else { return false };
    if say(sheet, pages[now], KILL_ACTIVE, 0) != 0 {
        return false;
    }
    for (n, page) in pages.iter().enumerate().filter(|(_, page)| **page != 0) {
        // PSNRET_INVALID 1, PSNRET_INVALID_NOCHANGEPAGE 2
        let answer = say(sheet, *page, APPLY, closes.into());
        if answer == 1 || answer == 2 {
            if answer == 1 {
                turn(sheet, n);
            }
            return false;
        }
    }
    with(sheet, |s| {
        s.saved = true;
        s.pages.iter_mut().for_each(|page| page.changed = false);
    });
    mark(sheet);
    true
}
/// "Apply" is for changes that are not saved yet.
fn mark(sheet: Word) {
    let any = with(sheet, |s| s.pages.iter().any(|page| page.changed)).unwrap_or(false);
    let button = dialog::item(sheet, APPLY_NOW);
    if button != 0 {
        window::enable_window(button, any.into());
    }
}
fn cancel(sheet: Word) {
    let pages = with(sheet, |s| (s.pages[s.now].window, s.pages.iter().map(|page| page.window).collect::<Vec<_>>()));
    let Some((now, pages)) = pages else { return };
    if say(sheet, now, ASK_CANCEL, 0) == 0 {
        pages.into_iter().for_each(|page| {
            say(sheet, page, RESET, 0);
        });
        dialog::end(sheet, 0);
    }
}

extern "win64" fn sheet_proc(window: Word, what: u32, w: Word, l: Long) -> Long {
    let seen = |s: &mut Sheet| s.pages[s.now].window;
    let mut answer = 1;
    match what {
        wm::COMMAND => match w as i32 & 0xffff {
            1 => {
                if save(window, true) {
                    dialog::end(window, 1);
                }
            }
            2 => cancel(window),
            APPLY_NOW => {
                if save(window, false) {
                    let now = with(window, seen).unwrap_or(0);
                    say(window, now, SET_ACTIVE, 0);
                }
            }
            _ => return 0,
        },
        wm::NOTIFY => {
            let [from, _, code] = get(l as *const [Word; 3]);
            let tabs = with(window, |s| s.tabs).unwrap_or(0);
            // TCN_SELCHANGE
            if from != tabs || code as i32 != -551 {
                return 0;
            }
            let to = send(tabs, 0x130b, 0, 0).max(0) as usize;
            if !turn(window, to) {
                let now = with(window, |s| s.now).unwrap_or(0);
                send(tabs, 0x130c, now as Word, 0);
            }
        }
        // PSM_SETCURSEL: by its place, or by its handle, which nobody has here
        0x465 => answer = turn(window, w as usize).into(),
        // PSM_CHANGED, PSM_UNCHANGED
        0x468 | 0x46d => {
            with(window, |s| s.pages.iter_mut().filter(|page| page.window == w).for_each(|page| page.changed = what == 0x468));
            mark(window);
        }
        // PSM_CANCELTOCLOSE
        0x46b => {
            window::set_text(dialog::item(window, 1), "Close");
            window::enable_window(dialog::item(window, 2), 0);
        }
        // PSM_QUERYSIBLINGS: the first that answers something
        0x46c => {
            let pages = with(window, |s| s.pages.iter().map(|page| page.window).collect::<Vec<_>>()).unwrap_or_default();
            answer = pages.into_iter().filter(|&page| page != 0).map(|page| send(page, what, w, l)).find(|&answer| answer != 0).unwrap_or(0);
        }
        // PSM_APPLY
        0x46e => answer = save(window, false).into(),
        // PSM_PRESSBUTTON: PSBTN_OK 3, PSBTN_APPLYNOW 4, PSBTN_CANCEL 5
        0x471 => {
            let id = match w {
                3 => 1,
                4 => APPLY_NOW,
                5 => 2,
                _ => return 0,
            };
            send(window, wm::COMMAND, id as Word, 0);
        }
        // PSM_GETTABCONTROL, PSM_GETCURRENTPAGEHWND
        0x474 => answer = with(window, |s| s.tabs).unwrap_or(0) as Long,
        0x476 => answer = with(window, seen).unwrap_or(0) as Long,
        // PSM_SETTITLEA, PSM_SETTITLEW
        0x46f | 0x478 => {
            let title = words(0, l as Word, what == 0x478).unwrap_or_default();
            window::set_text(window, &title);
        }
        _ => return 0,
    }
    dialog::set_answer(window, answer);
    1
}

/// PROPSHEETHEADER: flags at 4, then by words: owner 0, module 1, icon 2,
/// title 3; how many pages and the first one; the pages; a function.
fn run(at: *const u8, wide: bool) -> Long {
    let flags = get(at.wrapping_add(4).cast::<u32>());
    let field = |n: usize| get(at.wrapping_add(8 + n * WORD).cast::<Word>());
    let count = get(at.wrapping_add(8 + 4 * WORD).cast::<u32>()) as usize;
    let first = get(at.wrapping_add(either(48, 28)).cast::<Word>());
    let there = get(at.wrapping_add(either(56, 32)).cast::<Word>());
    // PSH_WIZARD and its newer kinds go from page to page; PSH_MODELESS
    if flags & 0x0100_2020 != 0 || flags & 0x400 != 0 {
        set_error(NOT_SUPPORTED);
        return -1;
    }
    if count == 0 || count > 100 || there == 0 {
        set_error(INVALID_PARAMETER);
        return -1;
    }
    let mut pages = Vec::new();
    let mut next = there as *const u8;
    for _ in 0..count {
        // PSH_PROPSHEETPAGE: the records one after the other, else handles.
        if flags & 8 != 0 {
            pages.push(Page::read(next, wide));
            next = next.wrapping_add(get(next.cast::<u32>()) as usize);
        } else {
            let page = STATE.get().pages.remove(&get(next.cast::<Word>()));
            pages.extend(page);
            next = next.wrapping_add(WORD);
        }
    }
    if pages.len() != count {
        set_error(INVALID_PARAMETER);
        return -1;
    }
    // As large as the largest page, which counts in units of the font.
    let (across, down) = pages.iter().filter_map(Page::dialog).fold((180, 100), |(x, y), dialog| (x.max(i32::from(dialog.place[2])), y.max(i32::from(dialog.place[3]))));
    let unit = dialog::units_of_text();
    let titles: Vec<String> = pages.iter().map(Page::title).collect();
    let row: i32 = titles.iter().map(|title| measure(gdi::GUI_FONT, &title.encode_utf16().collect::<Vec<_>>()).0 + 20).sum();
    let (wide_, tall) = ((across * unit.0 / 4 + 12).max(row.min(700)), down * unit.1 / 8 + 34);
    let title = words(field(1), field(3), wide).unwrap_or_default();
    // PSH_PROPTITLE
    let title = if flags & 1 != 0 { title + " Properties" } else { title };
    let (sheet, owner) = frame(field(0), &title, (wide_ + 16, tall + 54), sheet_proc);
    if sheet == 0 {
        return -1;
    }
    let tabs = part(sheet, "SysTabControl32", &[], ws::TABSTOP | ws::CLIPSIBLINGS, (8, 8, wide_, tall), TABS as Word);
    for (n, title) in titles.iter().enumerate() {
        let units: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // TCITEM: TCIF_TEXT and where the text is.
        let mut item = [0 as Word; 6];
        put(item.as_mut_ptr().cast::<u32>(), 1);
        put(item.as_mut_ptr().cast::<u8>().wrapping_add(either(16, 12)).cast(), units.as_ptr());
        send(tabs, 0x133e, n as Word, item.as_ptr() as Long);
    }
    let mut area = Place::new(0, 0, wide_, tall);
    send(tabs, 0x1328, 0, &raw mut area as Long);
    let area = Place::sized(area.left + 8, area.top + 8, area.width(), area.height());
    // PSH_NOAPPLYNOW
    let buttons: &[(&str, i32)] = if flags & 0x80 != 0 { &[("OK", 1), ("Cancel", 2)] } else { &[("OK", 1), ("Cancel", 2), ("&Apply", APPLY_NOW)] };
    let mut x = wide_ + 8 - buttons.len() as i32 * 86 + 6;
    for (text, id) in buttons {
        let units: Vec<u16> = text.encode_utf16().collect();
        part(sheet, "Button", &units, ws::TABSTOP | u32::from(*id == 1), (x, tall + 18, 80, 26), *id as Word);
        x += 86;
    }
    // PSH_USEPSTARTPAGE names it; else it is its number.
    let named = (flags & 0x40 != 0).then(|| words(field(1), first, wide)).flatten();
    let start = named.map_or(first as u32 as usize, |name| titles.iter().position(|title| *title == name).unwrap_or(0));
    let start = if start < count { start } else { 0 };
    STATE.get().sheets.insert(sheet, Sheet { pages, now: start, area, tabs, saved: false });
    mark(sheet);
    // PSH_USECALLBACK: PSCB_INITIALIZED
    if flags & 0x100 != 0 {
        let call = get(at.wrapping_add(either(64, 36)).cast::<Word>());
        if call != 0 {
            // SAFETY: the program said that this is a function of this kind.
            let call: extern "win64" fn(Word, u32, Long) -> i32 = unsafe { core::mem::transmute(call) };
            call(sheet, 1, 0);
        }
    }
    let answer = if turn(sheet, start) {
        dialog::run_frame((sheet, owner), focused(), 1);
        with(sheet, |s| Long::from(s.saved)).unwrap_or(0)
    } else {
        window::destroy(sheet);
        -1
    };
    let gone = STATE.get().sheets.remove(&sheet);
    gone.into_iter().flat_map(|s| s.pages).for_each(|mut page| page.call(1));
    answer
}
pub extern "win64" fn sheet_w(at: *const u8) -> Long {
    run(at, true)
}
pub extern "win64" fn sheet_a(at: *const u8) -> Long {
    run(at, false)
}
