//! user32's windows (ADR-0518): their classes, places, order, what of them has
//! to be painted, and what a window does that its program does not say.
//!
//! An outermost window of the program is a window of the desktop's: the desktop
//! draws its title and frame, moves it and sizes it. All that is inside, down
//! to the last button, is drawn by this process into one picture (`gdi`), whose
//! changed parts `show` sends. A menu or list that opens over a window is drawn
//! into the picture of that window.

use alloc::{boxed::Box, collections::BTreeMap, string::String, vec, vec::Vec};
use core::any::Any;
use core::mem;

use crate::{WORD, Long, Unread, Word};
use crate::files::error::*;
use crate::gdi::{self, Where};
use crate::global::Global;
use crate::message::{self, post, send};
use crate::raw::{get, maybe, put};
use crate::text::{self, wide};
use crate::thread::{self, set_error};
use crate::{control, load, mdi, menu, scroll, user};
use wolfos::Gfx;
use wolfos_winpe::draw::{Place, Point, Region};

pub mod wm {
    #![allow(dead_code)]
    pub const CREATE: u32 = 1;
    pub const DESTROY: u32 = 2;
    pub const MOVE: u32 = 3;
    pub const SIZE: u32 = 5;
    pub const ACTIVATE: u32 = 6;
    pub const SETFOCUS: u32 = 7;
    pub const KILLFOCUS: u32 = 8;
    pub const ENABLE: u32 = 0xa;
    pub const SETREDRAW: u32 = 0xb;
    pub const SETTEXT: u32 = 0xc;
    pub const GETTEXT: u32 = 0xd;
    pub const GETTEXTLENGTH: u32 = 0xe;
    pub const PAINT: u32 = 0xf;
    pub const CLOSE: u32 = 0x10;
    pub const QUIT: u32 = 0x12;
    pub const ERASEBKGND: u32 = 0x14;
    pub const SHOWWINDOW: u32 = 0x18;
    pub const ACTIVATEAPP: u32 = 0x1c;
    pub const CANCELMODE: u32 = 0x1f;
    pub const SETCURSOR: u32 = 0x20;
    pub const MOUSEACTIVATE: u32 = 0x21;
    pub const GETMINMAXINFO: u32 = 0x24;
    pub const NEXTDLGCTL: u32 = 0x28;
    pub const DRAWITEM: u32 = 0x2b;
    pub const MEASUREITEM: u32 = 0x2c;
    pub const DELETEITEM: u32 = 0x2d;
    pub const COMPAREITEM: u32 = 0x39;
    pub const SETFONT: u32 = 0x30;
    pub const GETFONT: u32 = 0x31;
    pub const WINDOWPOSCHANGING: u32 = 0x46;
    pub const WINDOWPOSCHANGED: u32 = 0x47;
    pub const NOTIFY: u32 = 0x4e;
    pub const CONTEXTMENU: u32 = 0x7b;
    pub const STYLECHANGING: u32 = 0x7c;
    pub const STYLECHANGED: u32 = 0x7d;
    pub const GETICON: u32 = 0x7f;
    pub const SETICON: u32 = 0x80;
    pub const NCCREATE: u32 = 0x81;
    pub const NCDESTROY: u32 = 0x82;
    pub const NCCALCSIZE: u32 = 0x83;
    pub const NCHITTEST: u32 = 0x84;
    pub const NCPAINT: u32 = 0x85;
    pub const NCACTIVATE: u32 = 0x86;
    pub const GETDLGCODE: u32 = 0x87;
    pub const NCMOUSEMOVE: u32 = 0xa0;
    pub const NCLBUTTONDOWN: u32 = 0xa1;
    pub const KEYDOWN: u32 = 0x100;
    pub const KEYUP: u32 = 0x101;
    pub const CHAR: u32 = 0x102;
    pub const SYSKEYDOWN: u32 = 0x104;
    pub const SYSKEYUP: u32 = 0x105;
    pub const SYSCHAR: u32 = 0x106;
    pub const INITDIALOG: u32 = 0x110;
    pub const COMMAND: u32 = 0x111;
    pub const SYSCOMMAND: u32 = 0x112;
    pub const TIMER: u32 = 0x113;
    pub const HSCROLL: u32 = 0x114;
    pub const VSCROLL: u32 = 0x115;
    pub const INITMENU: u32 = 0x116;
    pub const INITMENUPOPUP: u32 = 0x117;
    pub const MENUSELECT: u32 = 0x11f;
    pub const MENUCHAR: u32 = 0x120;
    pub const ENTERIDLE: u32 = 0x121;
    pub const UNINITMENUPOPUP: u32 = 0x125;
    pub const CTLCOLORMSGBOX: u32 = 0x132;
    pub const CTLCOLOREDIT: u32 = 0x133;
    pub const CTLCOLORLISTBOX: u32 = 0x134;
    pub const CTLCOLORBTN: u32 = 0x135;
    pub const CTLCOLORDLG: u32 = 0x136;
    pub const CTLCOLORSCROLLBAR: u32 = 0x137;
    pub const CTLCOLORSTATIC: u32 = 0x138;
    pub const MOUSEMOVE: u32 = 0x200;
    pub const LBUTTONDOWN: u32 = 0x201;
    pub const LBUTTONUP: u32 = 0x202;
    pub const LBUTTONDBLCLK: u32 = 0x203;
    pub const RBUTTONDOWN: u32 = 0x204;
    pub const RBUTTONUP: u32 = 0x205;
    pub const MOUSEWHEEL: u32 = 0x20a;
    pub const PARENTNOTIFY: u32 = 0x210;
    pub const ENTERMENULOOP: u32 = 0x211;
    pub const EXITMENULOOP: u32 = 0x212;
    pub const CAPTURECHANGED: u32 = 0x215;
    pub const MOUSELEAVE: u32 = 0x2a3;
    pub const CUT: u32 = 0x300;
    pub const COPY: u32 = 0x301;
    pub const PASTE: u32 = 0x302;
    pub const CLEAR: u32 = 0x303;
    pub const UNDO: u32 = 0x304;
    pub const PRINT: u32 = 0x317;
    pub const PRINTCLIENT: u32 = 0x318;
}
pub mod ws {
    #![allow(dead_code)]
    pub const TABSTOP: u32 = 0x1_0000;
    pub const GROUP: u32 = 0x2_0000;
    pub const THICKFRAME: u32 = 0x4_0000;
    pub const SYSMENU: u32 = 0x8_0000;
    pub const HSCROLL: u32 = 0x10_0000;
    pub const VSCROLL: u32 = 0x20_0000;
    pub const DLGFRAME: u32 = 0x40_0000;
    pub const BORDER: u32 = 0x80_0000;
    pub const CAPTION: u32 = 0xc0_0000;
    pub const MAXIMIZE: u32 = 0x100_0000;
    pub const CLIPCHILDREN: u32 = 0x200_0000;
    pub const CLIPSIBLINGS: u32 = 0x400_0000;
    pub const DISABLED: u32 = 0x800_0000;
    pub const VISIBLE: u32 = 0x1000_0000;
    pub const MINIMIZE: u32 = 0x2000_0000;
    pub const CHILD: u32 = 0x4000_0000;
    pub const POPUP: u32 = 0x8000_0000;
    // Of the extended ones.
    pub const EX_ACCEPTFILES: u32 = 0x10;
    pub const EX_DLGMODALFRAME: u32 = 1;
    pub const EX_NOPARENTNOTIFY: u32 = 4;
    pub const EX_TRANSPARENT: u32 = 0x20;
    pub const EX_CLIENTEDGE: u32 = 0x200;
    pub const EX_WINDOWEDGE: u32 = 0x100;
    pub const EX_CONTROLPARENT: u32 = 0x1_0000;
    pub const EX_STATICEDGE: u32 = 0x2_0000;
}

pub type Call = extern "win64" fn(Word, u32, Word, Long) -> Long;

/// A window procedure, and whether its texts are UTF-16.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proc {
    pub at: Word,
    pub wide: bool,
}
impl Proc {
    pub fn own(call: Call) -> Self {
        Self { at: call as usize as Word, wide: true }
    }
}

pub struct Class {
    /// As the program wrote it.
    pub name: String,
    pub atom: u16,
    pub style: u32,
    pub proc: Proc,
    extra: Vec<u8>,
    window_extra: usize,
    pub instance: Word,
    pub icon: Word,
    pub small_icon: Word,
    pub cursor: Word,
    pub background: Word,
    pub menu: Word,
    menu_name: String,
}

/// The desktop's window that shows an outermost one of the program.
struct Shown {
    window: wolfos::Window,
    size: (i32, i32),
    title: String,
    /// The pixels the desktop has; none after it cleared them.
    pixels: Vec<u32>,
}

pub struct Window {
    pub class: usize,
    pub proc: Proc,
    pub style: u32,
    pub ex: u32,
    /// The menu of an outermost window, the number of a child.
    pub menu: Word,
    pub parent: Word,
    pub owner: Word,
    /// In its parent's client area, or on the screen.
    pub place: Place,
    /// Its client area in the window.
    pub client: Place,
    /// The topmost first.
    pub children: Vec<Word>,
    pub text: Vec<u16>,
    pub data: Long,
    pub extra: Vec<u8>,
    pub instance: Word,
    pub thread: u32,
    /// What is to be painted, from the window's corner.
    update: Region,
    erase: bool,
    frame: bool,
    pub scrolls: [scroll::Bar; 2],
    props: Vec<(String, Word)>,
    shape: Option<Region>,
    shown: Option<Shown>,
    /// The window of the program in whose picture it is drawn, if it has none
    /// of its own.
    over: Word,
    own_dc: Word,
    pub state: Option<Box<dyn Any>>,
    pub icons: [Word; 2],
    still: bool,
    before: Option<Place>,
    /// Told how large it is. An outermost window is when it is first shown.
    sized: bool,
    going: bool,
}

pub struct Windows {
    pub all: BTreeMap<Word, Window>,
    pub classes: Vec<Class>,
    /// Outermost windows, the topmost first.
    pub top: Vec<Word>,
    last: Word,
    last_atom: u16,
    atoms: Vec<(String, u16)>,
    caret: Caret,
    shown_at: u64,
}
#[derive(Clone, Copy, Default)]
struct Caret {
    window: Word,
    size: Point,
    at: Point,
    hidden: i32,
    since: u64,
}
static WINDOWS: Global<Windows> = Global::new(Windows {
    all: BTreeMap::new(),
    classes: Vec::new(),
    top: Vec::new(),
    last: 0x1_0000,
    last_atom: 0xc000,
    atoms: Vec::new(),
    caret: Caret { window: 0, size: (0, 0), at: (0, 0), hidden: 0, since: 0 },
    shown_at: 0,
});

/// GetDesktopWindow: the screen, which is no window of the program's.
pub const DESKTOP: Word = 0x1_0000;
const NO_WINDOW: u32 = 1400;

#[track_caller]
pub fn all() -> core::cell::RefMut<'static, Windows> {
    let mut windows = WINDOWS.get();
    if windows.classes.is_empty() {
        control::classes(&mut windows);
        mdi::classes(&mut windows);
        crate::common::classes(&mut windows);
    }
    windows
}
#[track_caller]
pub fn with<R>(window: Word, f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    all().all.get_mut(&window).map(f)
}
/// As a program asks: the error says when there is none.
fn asked<R>(window: Word, f: impl FnOnce(&mut Window) -> R) -> Option<R> {
    let answer = with(window, f);
    if answer.is_none() {
        set_error(NO_WINDOW);
    }
    answer
}
/// What a control keeps.
#[track_caller]
pub fn state<T: 'static, R>(window: Word, f: impl FnOnce(&mut T) -> R) -> Option<R> {
    with(window, |w| w.state.as_mut()?.downcast_mut::<T>().map(f))?
}
#[track_caller]
pub fn style(window: Word) -> u32 {
    with(window, |w| w.style).unwrap_or(0)
}

// Classes and atoms.

impl Windows {
    pub fn known_atom(&self, name: &str) -> Option<u16> {
        self.atoms.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, atom)| *atom)
    }
    pub fn atom(&mut self, name: &str) -> u16 {
        if let Some(atom) = self.known_atom(name) {
            return atom;
        }
        self.last_atom += 1;
        self.atoms.push((name.into(), self.last_atom));
        self.last_atom
    }
    pub fn add_class(&mut self, name: &str, style: u32, proc: Proc, window_extra: usize, cursor: Word, background: Word) -> usize {
        let atom = self.atom(name);
        self.classes.push(Class {
            name: name.into(),
            atom,
            style,
            proc,
            extra: Vec::new(),
            window_extra,
            instance: 0,
            icon: 0,
            small_icon: 0,
            cursor,
            background,
            menu: 0,
            menu_name: String::new(),
        });
        self.classes.len() - 1
    }
    fn class(&self, name: &ClassName) -> Option<usize> {
        // The program's own first.
        self.classes.iter().rposition(|class| match name {
            ClassName::Atom(atom) => class.atom == *atom,
            ClassName::Text(text) => class.name.eq_ignore_ascii_case(text),
        })
    }
}
enum ClassName {
    Atom(u16),
    Text(String),
}
fn class_name(at: Word, is_wide: bool) -> ClassName {
    if at >> 16 == 0 { ClassName::Atom(at as u16) } else { ClassName::Text(name_at(at, is_wide)) }
}
pub fn name_at(at: Word, is_wide: bool) -> String {
    if is_wide { wide(at as *const u16) } else { text::narrow(at as *const u8) }
}
pub extern "win64" fn register_message_w(name: *const u16) -> u32 {
    all().atom(&wide(name)).into()
}
pub extern "win64" fn register_message_a(name: *const u8) -> u32 {
    all().atom(&text::narrow(name)).into()
}
fn atom_text(atom: u32) -> Option<String> {
    all().atoms.iter().find(|(_, a)| u32::from(*a) == atom).map(|(name, _)| name.clone())
}
pub extern "win64" fn format_name_w(format: u32, to: *mut u16, room: i32) -> i32 {
    atom_text(format).map_or(0, |name| message::give_text(&name.encode_utf16().collect::<Vec<_>>(), to, room.max(0) as usize) as i32)
}
fn register(at: *const u8, size_first: bool, is_wide: bool) -> u16 {
    // WNDCLASS, and WNDCLASSEX with its size before and an icon more.
    let at = if size_first { at.wrapping_add(4) } else { at };
    let style = get(at.cast::<u32>());
    // The numbers after the procedure.
    let base = if size_first { 4 } else { WORD };
    let proc = get(at.wrapping_add(base).cast::<Word>());
    let extra = |n: usize| get(at.wrapping_add(base + WORD + 4 * n).cast::<i32>()).max(0) as usize;
    let field = |n: usize| get(at.wrapping_add(base + WORD + 8 + WORD * n).cast::<Word>());
    let name_at_ = field(5);
    let name = match class_name(name_at_, is_wide) {
        ClassName::Text(name) => name,
        ClassName::Atom(atom) => match atom_text(atom.into()) {
            Some(name) => name,
            None => return 0,
        },
    };
    let mut windows = all();
    let instance = field(0);
    if name.is_empty() || windows.classes.iter().any(|c| c.instance != 0 && c.instance == instance && c.name.eq_ignore_ascii_case(&name)) {
        // ERROR_CLASS_ALREADY_EXISTS
        set_error(if name.is_empty() { INVALID_PARAMETER } else { 1410 });
        return 0;
    }
    let n = windows.add_class(&name, style, Proc { at: proc, wide: is_wide }, extra(1), field(2), field(3));
    let class = &mut windows.classes[n];
    class.extra = vec![0; extra(0)];
    class.instance = if instance == 0 { load::program() } else { instance };
    class.icon = field(1);
    class.small_icon = if size_first { field(6) } else { 0 };
    let menu = field(4);
    class.menu = menu;
    if menu >> 16 != 0 {
        class.menu_name = name_at(menu, is_wide);
    }
    class.atom
}
pub extern "win64" fn register_class_a(from: *const u8) -> u16 {
    register(from, false, false)
}
pub extern "win64" fn register_class_w(from: *const u8) -> u16 {
    register(from, false, true)
}
pub extern "win64" fn register_class_ex_a(from: *const u8) -> u16 {
    register(from, true, false)
}
pub extern "win64" fn register_class_ex_w(from: *const u8) -> u16 {
    register(from, true, true)
}
fn unregister(name: ClassName, instance: Word) -> u32 {
    let mut windows = all();
    let Some(n) = windows.class(&name).filter(|&n| windows.classes[n].instance != 0) else {
        set_error(1411);
        return 0;
    };
    if windows.all.values().any(|w| w.class == n) || instance != 0 && windows.classes[n].instance != instance {
        // ERROR_CLASS_HAS_WINDOWS
        set_error(1412);
        return 0;
    }
    // Its number stays, as those after it are in use.
    windows.classes[n].name.clear();
    windows.classes[n].atom = 0;
    1
}
pub extern "win64" fn unregister_class_a(name: Word, instance: Word) -> u32 {
    unregister(class_name(name, false), instance)
}
pub extern "win64" fn unregister_class_w(name: Word, instance: Word) -> u32 {
    unregister(class_name(name, true), instance)
}
fn class_info(name: Word, to: *mut u8, size_first: bool, is_wide: bool) -> u32 {
    let windows = all();
    let Some(n) = windows.class(&class_name(name, is_wide)) else {
        set_error(1411);
        return 0;
    };
    let class = &windows.classes[n];
    let to = if size_first { to.wrapping_add(4) } else { to };
    put(to.cast(), class.style);
    let base = if size_first { 4 } else { WORD };
    put(to.wrapping_add(base).cast(), class.proc.at);
    put(to.wrapping_add(base + WORD).cast(), class.extra.len() as u32);
    put(to.wrapping_add(base + WORD + 4).cast(), class.window_extra as u32);
    let menu = if class.menu >> 16 == 0 { class.menu } else { 0 };
    let words = [class.instance, class.icon, class.cursor, class.background, menu, name, class.small_icon];
    words.iter().take(if size_first { 7 } else { 6 }).enumerate().for_each(|(n, &v)| put(to.wrapping_add(base + WORD + 8 + WORD * n).cast(), v));
    class.atom.into()
}
pub extern "win64" fn class_info_a(_instance: Word, name: Word, to: *mut u8) -> u32 {
    class_info(name, to, false, false)
}
pub extern "win64" fn class_info_w(_instance: Word, name: Word, to: *mut u8) -> u32 {
    class_info(name, to, false, true)
}
pub extern "win64" fn class_info_ex_a(_instance: Word, name: Word, to: *mut u8) -> u32 {
    class_info(name, to, true, false)
}
pub extern "win64" fn class_info_ex_w(_instance: Word, name: Word, to: *mut u8) -> u32 {
    class_info(name, to, true, true)
}
fn class_text(window: Word) -> Option<String> {
    let class = asked(window, |w| w.class)?;
    Some(all().classes[class].name.clone())
}
pub extern "win64" fn class_name_a(window: Word, to: *mut u8, room: i32) -> i32 {
    class_text(window).map_or(0, |name| message::give_text(name.as_bytes(), to, room.max(0) as usize) as i32)
}
pub extern "win64" fn class_name_w(window: Word, to: *mut u16, room: i32) -> i32 {
    class_text(window).map_or(0, |name| message::give_text(&name.encode_utf16().collect::<Vec<_>>(), to, room.max(0) as usize) as i32)
}
fn number(bytes: &[u8], at: i32, size: usize) -> Option<Word> {
    let from = bytes.get(usize::try_from(at).ok()?..)?.get(..size)?;
    Some(from.iter().rev().fold(0, |all, &b| all << 8 | Word::from(b)))
}
fn set_number(bytes: &mut [u8], at: i32, size: usize, value: Word) -> Option<Word> {
    let old = number(bytes, at, size)?;
    bytes[at as usize..][..size].copy_from_slice(&value.to_le_bytes()[..size]);
    Some(old)
}
fn class_long(window: Word, at: i32, size: usize, to: Option<Word>) -> Word {
    let Some(class) = asked(window, |w| w.class) else { return 0 };
    let mut windows = all();
    let class = &mut windows.classes[class];
    let swap = |place: &mut Word| match to {
        Some(to) => mem::replace(place, to),
        None => *place,
    };
    match at {
        -8 => class.menu,
        -10 => swap(&mut class.background),
        -12 => swap(&mut class.cursor),
        -14 => swap(&mut class.icon),
        -16 => class.instance,
        -18 => class.window_extra as Word,
        -20 => class.extra.len() as Word,
        -24 => swap(&mut class.proc.at),
        -26 => {
            let mut style = Word::from(class.style);
            let old = swap(&mut style);
            class.style = style as u32;
            old
        }
        -32 => class.atom.into(),
        -34 => swap(&mut class.small_icon),
        _ => match to {
            Some(to) => set_number(&mut class.extra, at, size, to),
            None => number(&class.extra, at, size),
        }.unwrap_or_else(|| {
            set_error(1413);
            0
        }),
    }
}
pub extern "win64" fn get_class_long(window: Word, at: i32) -> u32 {
    class_long(window, at, 4, None) as u32
}
pub extern "win64" fn get_class_long_ptr(window: Word, at: i32) -> Word {
    class_long(window, at, 8, None)
}
pub extern "win64" fn set_class_long(window: Word, at: i32, to: u32) -> u32 {
    class_long(window, at, 4, Some(to.into())) as u32
}
pub extern "win64" fn set_class_long_ptr(window: Word, at: i32, to: Word) -> Word {
    class_long(window, at, 8, Some(to))
}

// Where windows are.

/// Widths of a frame: left, top, right, bottom.
type Frame = [i32; 4];
pub const CAPTION: i32 = 23;
pub const MENU_HEIGHT: i32 = 20;

/// The frame the desktop draws, which only counts, and the one drawn here.
fn frames(style: u32, ex: u32, own: bool) -> (Frame, Frame) {
    let mut drawn = [0; 4];
    let caption = style & ws::CAPTION == ws::CAPTION;
    if own {
        let wide = if caption || style & ws::THICKFRAME != 0 { 8 } else if style & ws::BORDER != 0 { 1 } else { 0 };
        let desktop = [wide, wide + if caption { CAPTION } else { 0 }, wide, wide];
        if ex & ws::EX_CLIENTEDGE != 0 {
            drawn = [2; 4];
        }
        return (desktop, drawn);
    }
    let mut wide = if style & ws::THICKFRAME != 0 || style & ws::DLGFRAME != 0 { 3 } else if style & ws::BORDER != 0 { 1 } else { 0 };
    if ex & ws::EX_CLIENTEDGE != 0 {
        wide = if style & (ws::THICKFRAME | ws::DLGFRAME) != 0 { wide + 2 } else { 2 };
    } else if ex & ws::EX_STATICEDGE != 0 {
        wide += 1;
    }
    drawn = [wide, wide + if caption { CAPTION } else { 0 }, wide, wide];
    ([0; 4], drawn)
}
fn less(place: Place, by: Frame) -> Place {
    Place { left: place.left + by[0], top: place.top + by[1], right: place.right - by[2], bottom: place.bottom - by[3] }
}
impl Window {
    /// It has, or will have, a window of the desktop's.
    fn own(&self) -> bool {
        self.parent == 0 && self.over == 0
    }
    fn child(&self) -> bool {
        self.style & (ws::CHILD | ws::POPUP) == ws::CHILD
    }
    pub fn seen(&self) -> bool {
        self.style & ws::VISIBLE != 0
    }
    pub fn whole(&self) -> Place {
        Place::new(0, 0, self.place.width(), self.place.height())
    }
    /// The part of it that is in a picture.
    fn drawn(&self) -> Place {
        let (whole, client) = (self.whole(), self.client);
        let usual = less(whole, frames(self.style, self.ex, self.own()).0);
        if client.width() <= 0 || client.height() <= 0 {
            return usual;
        }
        // Where the frame counts, some have more of their client area: tabs in the
        // title. They draw it themselves, so it is seen, below the desktop's title.
        Place {
            left: usual.left.min(client.left.max(0)),
            top: usual.top.min(client.top.max(0)),
            right: usual.right.max(client.right.min(whole.right)),
            bottom: usual.bottom.max(client.bottom.min(whole.bottom)),
        }
    }
    fn bars(&self) -> [bool; 2] {
        [self.style & ws::HSCROLL != 0, self.style & ws::VSCROLL != 0]
    }
    pub fn has_menu(&self) -> bool {
        !self.child() && self.menu != 0
    }
    /// The client area a window of this size has by its styles.
    pub fn usual_client(&self, place: Place) -> Place {
        let (desktop, drawn) = frames(self.style, self.ex, self.own());
        let mut client = less(less(place, desktop), drawn);
        if self.has_menu() {
            client.top += MENU_HEIGHT;
        }
        let [across, down] = self.bars();
        if down && client.width() >= scroll::WIDTH {
            client.right -= scroll::WIDTH;
        }
        if across && client.height() >= scroll::WIDTH {
            client.bottom -= scroll::WIDTH;
        }
        client.right = client.right.max(client.left);
        client.bottom = client.bottom.max(client.top);
        client
    }
}
/// What is around the client area, by what is there: menu, bars, corner.
pub struct Edges {
    pub menu: Option<Place>,
    pub bars: [Option<Place>; 2],
    pub corner: Option<Place>,
    pub caption: Option<Place>,
}
/// In the window.
pub fn edges(window: Word) -> Option<Edges> {
    with(window, |w| {
        let (desktop, drawn) = frames(w.style, w.ex, w.own());
        let inner = less(less(w.whole(), desktop), drawn);
        let c = w.client;
        let [across, down] = w.bars();
        let across = across && inner.height() >= scroll::WIDTH;
        let down = down && inner.width() >= scroll::WIDTH;
        Edges {
            menu: w.has_menu().then_some(Place { bottom: inner.top + MENU_HEIGHT, ..inner }),
            bars: [
                across.then_some(Place { left: c.left, top: inner.bottom - scroll::WIDTH, right: c.right, bottom: inner.bottom }),
                down.then_some(Place { left: inner.right - scroll::WIDTH, top: c.top, right: inner.right, bottom: c.bottom }),
            ],
            corner: (across && down).then_some(Place { left: inner.right - scroll::WIDTH, top: inner.bottom - scroll::WIDTH, right: inner.right, bottom: inner.bottom }),
            caption: (!w.own() && w.style & ws::CAPTION == ws::CAPTION).then_some(Place { top: inner.top - CAPTION, bottom: inner.top, ..inner }),
        }
    })
}
impl Windows {
    fn get(&self, window: Word) -> Option<&Window> {
        self.all.get(&window)
    }
    /// Where a window's corner is on the screen.
    fn corner(&self, window: Word) -> Point {
        let (mut x, mut y) = (0, 0);
        let mut at = window;
        while let Some(w) = self.get(at) {
            x += w.place.left;
            y += w.place.top;
            at = w.parent;
            if let Some(parent) = self.get(at) {
                x += parent.client.left;
                y += parent.client.top;
            }
        }
        (x, y)
    }
    fn client_corner(&self, window: Word) -> Point {
        let (x, y) = self.corner(window);
        self.get(window).map_or((0, 0), |w| (x + w.client.left, y + w.client.top))
    }
    pub fn outermost(&self, window: Word) -> Word {
        let mut at = window;
        while let Some(w) = self.get(at).filter(|w| w.parent != 0) {
            at = w.parent;
        }
        at
    }
    /// Whose picture it is in.
    fn surface(&self, window: Word) -> Word {
        let mut at = self.outermost(window);
        while let Some(w) = self.get(at).filter(|w| w.over != 0) {
            at = self.outermost(w.over);
        }
        at
    }
    /// What is added to a place on the screen for one in the picture.
    fn to_picture(&self, surface: Word) -> Point {
        self.get(surface).map_or((0, 0), |w| (-w.place.left - w.drawn().left, -w.place.top - w.drawn().top))
    }
    /// What is seen of a window: of all of it, or of its client area; in the
    /// picture's pixels.
    fn visible(&self, window: Word, client: bool, without_children: bool) -> Region {
        let surface = self.surface(window);
        let by = self.to_picture(surface);
        let Some(w) = self.get(window) else { return Region::none() };
        let corner = self.corner(window);
        let at = (corner.0 + by.0, corner.1 + by.1);
        let own = if client { w.client } else { w.drawn() };
        let mut region = Region::of(own.moved(at.0, at.1));
        if let Some(shape) = &w.shape {
            region = region.common(&shape.moved(at.0, at.1));
        }
        let children = without_children && client;
        if children {
            for child in &w.children {
                region = self.without(region, *child, by);
            }
        }
        let mut at = window;
        while let Some(w) = self.get(at) {
            if !w.seen() || w.still {
                return Region::none();
            }
            let above = match self.get(w.parent) {
                Some(parent) => {
                    let (x, y) = self.client_corner(w.parent);
                    let client = Place::sized(x + by.0, y + by.1, parent.client.width(), parent.client.height());
                    region = region.within(&client);
                    if w.style & ws::CLIPSIBLINGS == 0 { &[][..] } else { &parent.children }
                }
                None => &self.top,
            };
            for &other in above.iter().take_while(|&&other| other != at) {
                if w.parent != 0 || self.surface(other) == surface && other != surface {
                    region = self.without(region, other, by);
                }
            }
            at = w.parent;
        }
        region
    }
    fn without(&self, region: Region, window: Word, by: Point) -> Region {
        match self.get(window) {
            Some(w) if w.seen() && w.ex & ws::EX_TRANSPARENT == 0 => {
                let (x, y) = self.corner(window);
                let place = w.drawn().moved(x + by.0, y + by.1);
                match &w.shape {
                    Some(shape) => region.less(&shape.moved(x + by.0, y + by.1).within(&place)),
                    None => region.without(&place),
                }
            }
            _ => region,
        }
    }
    fn dc_place(&self, window: Word, client: bool, without_children: bool) -> Option<Where> {
        let w = self.get(window)?;
        let surface = self.surface(window);
        let by = self.to_picture(surface);
        let (x, y) = if client { self.client_corner(window) } else { self.corner(window) };
        let children = without_children || w.style & ws::CLIPCHILDREN != 0;
        Some(Where { surface, origin: (x + by.0, y + by.1), visible: self.visible(window, client, children) })
    }
    /// This window and all in it, each before those in it.
    fn tree(&self, window: Word) -> Vec<Word> {
        let mut all = vec![window];
        let mut at = 0;
        while at < all.len() {
            if let Some(w) = self.get(all[at]) {
                all.splice(at + 1..at + 1, w.children.iter().copied());
            }
            at += 1;
        }
        all
    }
    /// This part of a picture has to be painted again, by all it belongs to.
    fn expose(&mut self, surface: Word, area: &Region) {
        if area.is_empty() {
            return;
        }
        let by = self.to_picture(surface);
        let outermost: Vec<Word> = self.top.iter().copied().filter(|&w| self.surface(w) == surface).collect();
        let all: Vec<Word> = outermost.into_iter().flat_map(|w| self.tree(w)).collect();
        for window in all {
            let (x, y) = self.corner(window);
            let part = self.visible(window, false, false).common(area);
            if part.is_empty() {
                continue;
            }
            let from_corner = part.moved(-x - by.0, -y - by.1);
            if let Some(w) = self.all.get_mut(&window) {
                let inside = from_corner.within(&w.client);
                w.frame |= !from_corner.without(&w.client).is_empty();
                w.erase |= !inside.is_empty();
                w.update = w.update.with(&inside);
            }
        }
    }
}

pub fn client_to_screen(window: Word, at: Point) -> Point {
    let (x, y) = all().client_corner(window);
    (at.0 + x, at.1 + y)
}
pub fn screen_to_client(window: Word, at: Point) -> Point {
    let (x, y) = all().client_corner(window);
    (at.0 - x, at.1 - y)
}
/// On the screen.
pub fn place_of(window: Word) -> Place {
    let windows = all();
    let (x, y) = windows.corner(window);
    windows.get(window).map_or(Place::default(), |w| w.whole().moved(x, y))
}
/// Width and height.
pub fn client_size(window: Word) -> Point {
    with(window, |w| (w.client.width(), w.client.height())).unwrap_or((0, 0))
}

// Showing what was drawn.

/// Tiles of this side are compared with what the desktop has.
const TILE: i32 = 16;
/// The most pixels of a picture's part in one list.
const PIXELS: i32 = 1000;

/// Send what changed to the desktop.
pub fn show() {
    let shown: Vec<Word> = {
        let mut windows = WINDOWS.get();
        windows.shown_at = wolfos::ticks();
        windows.top.iter().copied().filter(|w| windows.all[w].shown.is_some()).collect()
    };
    for window in shown {
        show_window(window);
    }
}
/// In how many ticks there is something to show, or `u64::MAX`.
pub fn shows() -> u64 {
    let windows = WINDOWS.get();
    let changed = windows.all.iter().any(|(&id, w)| w.shown.is_some() && gdi::is_changed(id));
    if changed { (windows.shown_at + 2).saturating_sub(wolfos::ticks()).max(1) } else { u64::MAX }
}
/// The same, but not more often than people see.
pub fn show_soon() {
    let due = {
        let windows = WINDOWS.get();
        !windows.top.is_empty() && wolfos::ticks() >= windows.shown_at + 2
    };
    if due {
        show();
    }
}
fn show_window(window: Word) {
    let mut windows = WINDOWS.get();
    // The caret is only on what is sent, not in the picture.
    let caret = windows.caret;
    let on = caret.window != 0
        && caret.hidden <= 0
        && windows.surface(caret.window) == window
        && ((wolfos::ticks() - caret.since) / 53).is_multiple_of(2);
    let by = windows.to_picture(window);
    let (x, y) = windows.client_corner(caret.window);
    let seen = if caret.window != 0 { windows.visible(caret.window, true, false) } else { Region::none() };
    // Menus and dialogs may lie over it.
    let place = seen.within(&Place::sized(caret.at.0 + x + by.0, caret.at.1 + y + by.1, caret.size.0, caret.size.1)).bounds();
    let Some(shown) = windows.all.get_mut(&window).and_then(|w| w.shown.as_mut()) else { return };
    let (width, height) = shown.size;
    gdi::with_surface(window, |surface| {
        let picture = &mut surface.picture;
        let whole = Place::new(0, 0, width.min(picture.width), height.min(picture.height));
        let fresh = shown.pixels.is_empty();
        let mut area = mem::take(&mut surface.changed);
        if fresh {
            shown.pixels = vec![0; (width * height) as usize];
            area = whole;
        }
        let place = place.common(&whole);
        // Also where it was before is looked at again.
        let area = area.around(&place).common(&whole);
        if area.is_empty() {
            return;
        }
        let turn = |picture: &mut wolfos_winpe::draw::Picture| {
            if on {
                for y in place.top..place.bottom {
                    for x in place.left..place.right {
                        picture.pixels[(y * picture.width + x) as usize] ^= 0xff_ffff;
                    }
                }
            }
        };
        turn(picture);
        let (picture_width, pixels) = (picture.width, &picture.pixels);
        let at = |x: i32, y: i32| pixels[(y * picture_width + x) as usize] & 0xff_ffff;
        let mut list = Gfx::new();
        let mut count = 0;
        let send = |list: &mut Gfx, count: &mut usize, need: usize| {
            if *count == 250 || list.left() < need {
                let _ = shown.window.draw(list);
                list.reset();
                *count = 0;
            }
            *count += 1;
        };
        for top in (area.top / TILE * TILE..area.bottom).step_by(TILE as usize) {
            let bottom = (top + TILE).min(whole.bottom);
            // Neighbours of one colour go together, and so do others.
            let mut run: Option<(Place, Option<u32>)> = None;
            let end = |run: Option<(Place, Option<u32>)>, list: &mut Gfx, count: &mut usize| {
                let Some((place, plain)) = run else { return };
                let (w, h) = (place.width(), place.height());
                if let Some(colour) = plain {
                    send(list, count, 13);
                    list.rect(place.left as i16, place.top as i16, w as u16, h as u16, 0xff00_0000 | colour);
                    return;
                }
                send(list, count, 7 + 4 * (w * h) as usize);
                let colours: Vec<u32> = (place.top..place.bottom).flat_map(|y| (place.left..place.right).map(move |x| (x, y))).map(|(x, y)| 0xff00_0000 | at(x, y)).collect();
                list.bitmap(place.left as i16, place.top as i16, w as u8, colours.into_iter());
            };
            for left in (area.left / TILE * TILE..area.right).step_by(TILE as usize) {
                let right = (left + TILE).min(whole.right);
                let first = at(left, top);
                let (mut same, mut plain) = (!fresh, true);
                for y in top..bottom {
                    for x in left..right {
                        let new = at(x, y);
                        let old = &mut shown.pixels[(y * width + x) as usize];
                        same &= *old == new;
                        plain &= new == first;
                        *old = new;
                    }
                }
                if same {
                    end(run.take(), &mut list, &mut count);
                    continue;
                }
                let plain = plain.then_some(first);
                run = match run {
                    Some((place, was)) if was == plain && (plain.is_some() || (right - place.left) * (bottom - top) <= PIXELS && right - place.left < 256) => {
                        Some((Place { right, ..place }, was))
                    }
                    before => {
                        end(before, &mut list, &mut count);
                        Some((Place::new(left, top, right, bottom), plain))
                    }
                };
            }
            end(run.take(), &mut list, &mut count);
        }
        if count != 0 {
            let _ = shown.window.draw(&list);
        }
        turn(picture);
        // While it blinks its place is always looked at.
        surface.changed = place;
    });
}

/// The desktop's title for a window: up to 32 bytes of its text.
fn title(text: &[u16]) -> String {
    let mut title: String = char::decode_utf16(text.iter().copied()).map(|c| c.unwrap_or('?')).filter(|c| !c.is_control()).collect();
    if title.trim().is_empty() {
        let path = load::path(load::program()).unwrap_or_default();
        title = path.rsplit('\\').next().unwrap_or("Windows").into();
    }
    let end = (0..=title.len().min(32)).rfind(|&n| title.is_char_boundary(n)).unwrap_or(0);
    title.truncate(end);
    title
}

/// Give an outermost window what it is shown in: a window of the desktop's,
/// or a part of one of the program's others.
fn open(window: Word) -> bool {
    let (style, owner, size, text) = {
        let windows = all();
        let Some(w) = windows.get(window) else { return false };
        if w.parent != 0 || w.shown.is_some() || w.over != 0 {
            return true;
        }
        let owner = if w.owner != 0 { windows.outermost(w.owner) } else { 0 };
        (w.style, owner, w.drawn(), w.text.clone())
    };
    // Nothing of it is seen until it has a size.
    if style & ws::CAPTION != ws::CAPTION && (size.width() <= 0 || size.height() <= 0) {
        return true;
    }
    let other = {
        let windows = all();
        let shown = |w: &Word| windows.get(windows.surface(*w)).is_some_and(|w| w.shown.is_some());
        Some(owner).filter(|w| *w != 0 && shown(w)).or_else(|| Some(message::active()).filter(shown)).or_else(|| windows.top.iter().copied().find(|w| *w != window && shown(w)))
    };
    // Without a title it belongs to another window: a menu, a list, a hint.
    if style & ws::CAPTION != ws::CAPTION && style & ws::POPUP != 0
        && let Some(other) = other
    {
        with(window, |w| w.over = other);
        renew_client(window);
        return true;
    }
    let (width, height) = (size.width().clamp(64, 1024), size.height().clamp(48, 768));
    let title = title(&text);
    match wolfos::Window::new(width as u32, height as u32, &title) {
        Ok(native) => {
            gdi::set_surface(window, width, height);
            with(window, |w| {
                w.shown = Some(Shown { window: native, size: (width, height), title, pixels: Vec::new() });
                // Too small or large for the desktop: it has another size.
                let (dw, dh) = (width - size.width(), height - size.height());
                w.place.right += dw;
                w.place.bottom += dh;
            });
            if (width, height) != (size.width(), size.height()) {
                renew_client(window);
            }
            true
        }
        // The desktop has only so many windows for programs.
        Err(_) => match other {
            Some(other) => {
                with(window, |w| w.over = other);
                renew_client(window);
                true
            }
            None => false,
        },
    }
}
/// The other way around.
fn close(window: Word) {
    let shown = with(window, |w| (mem::take(&mut w.over), w.shown.take()));
    if let Some((_, Some(shown))) = shown {
        drop(shown);
        gdi::drop_surface(window);
        // What was drawn over it needs another place.
        let orphans: Vec<Word> = {
            let mut windows = all();
            let list: Vec<Word> = windows.top.iter().copied().filter(|w| windows.all[w].over == window).collect();
            list.iter().for_each(|w| windows.all.get_mut(w).expect("listed").over = 0);
            list
        };
        for orphan in orphans.into_iter().filter(|&w| style(w) & ws::VISIBLE != 0) {
            open(orphan);
            redraw_all(orphan);
        }
    }
}

/// Events of all windows of the desktop's.
pub fn events(mut each: impl FnMut(Word, u32, wolfos::Event)) {
    let mut windows = WINDOWS.get();
    let windows = &mut *windows;
    for &window in &windows.top {
        let Some(w) = windows.all.get_mut(&window) else { continue };
        let Some(shown) = &mut w.shown else { continue };
        while let Ok(Some(event)) = shown.window.event(0) {
            each(window, w.thread, event);
        }
    }
}
/// Put `text` on the desktop's clipboard, as from the desktop's window `window`.
pub fn copy(window: Word, text: &str) -> bool {
    with(window, |w| w.shown.as_ref().is_some_and(|shown| shown.window.copy(text).is_ok())).unwrap_or(false)
}
/// The desktop's text, if the person pasted in `window`.
pub fn paste(window: Word) -> Option<Vec<u8>> {
    let mut text = Vec::new();
    with(window, |w| w.shown.as_ref().is_some_and(|shown| shown.window.paste(|part| text.extend_from_slice(part)).is_ok())).filter(|&done| done).map(|_| text)
}
/// The person drags this out of the desktop's window `window` (ADR-0585).
pub fn drag(window: Word, files: bool, text: &str) -> bool {
    with(window, |w| w.shown.as_ref().is_some_and(|shown| shown.window.drag(files, text).is_ok())).unwrap_or(false)
}
/// What they let go over it.
pub fn dropped(window: Word) -> Option<String> {
    let mut text = Vec::new();
    with(window, |w| w.shown.as_ref().is_some_and(|shown| shown.window.dropped(|part| text.extend_from_slice(part)).is_ok())).filter(|&done| done)?;
    String::from_utf8(text).ok()
}
/// The desktop's window that a window is seen in.
pub fn shown_in(window: Word) -> Word {
    all().surface(window)
}
pub fn any_shown() -> bool {
    WINDOWS.get().all.values().any(|w| w.shown.is_some())
}
/// The person changed the size of the desktop's window.
pub fn resized(window: Word, width: i32, height: i32) {
    let place = with(window, |w| {
        let shown = w.shown.as_mut()?;
        shown.pixels.clear();
        shown.size = (width, height);
        let drawn = w.drawn();
        let old = (drawn.width(), drawn.height());
        (old != (width, height)).then(|| (w.place.width() + width - old.0, w.place.height() + height - old.1))
    }).flatten();
    gdi::set_surface(window, width, height);
    if let Some((width, height)) = place {
        set_place(window, 0, 0, 0, width, height, NOMOVE | NOZORDER | NOACTIVATE);
    }
}
/// A point of a desktop's window on the program's screen.
pub fn from_picture(window: Word, at: Point) -> Point {
    let by = all().to_picture(window);
    (at.0 - by.0, at.1 - by.1)
}

// Creating and destroying.

/// CREATESTRUCT
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Create {
    pub with: Word,
    pub instance: Word,
    pub menu: Word,
    pub parent: Word,
    pub height: i32,
    pub width: i32,
    pub y: i32,
    pub x: i32,
    pub style: u32,
    pub name: Word,
    pub class: Word,
    pub ex: u32,
}
as_large!(Create: 48, 80);
const DEFAULT: i32 = i32::MIN;

pub struct New<'a> {
    pub ex: u32,
    pub class: &'a str,
    pub text: &'a [u16],
    pub style: u32,
    pub place: (i32, i32, i32, i32),
    pub parent: Word,
    pub menu: Word,
    pub instance: Word,
    pub with: Word,
}
/// A window of one of our own classes or the program's.
pub fn make(new: New<'_>) -> Word {
    let class = all().class(&ClassName::Text(new.class.into()));
    let Some(class) = class else {
        // ERROR_CANNOT_FIND_WND_CLASS
        set_error(1407);
        return 0;
    };
    let name: Vec<u16> = new.text.iter().copied().chain([0]).collect();
    let class_text: Vec<u16> = new.class.encode_utf16().chain([0]).collect();
    make_with(class, new, name.as_ptr() as Word, class_text.as_ptr() as Word)
}
fn make_with(class: usize, new: New<'_>, name: Word, class_at: Word) -> Word {
    let (mut style, mut ex) = (new.style, new.ex);
    let child = style & (ws::CHILD | ws::POPUP) == ws::CHILD;
    if child && with(new.parent, |_| ()).is_none() {
        set_error(if new.parent == 0 { 1406 } else { NO_WINDOW });
        return 0;
    }
    if !child {
        style |= ws::CLIPSIBLINGS;
        if style & ws::POPUP == 0 {
            style |= ws::CAPTION;
        }
        if style & (ws::CAPTION | ws::THICKFRAME) != 0 {
            ex |= ws::EX_WINDOWEDGE;
        }
    }
    let (mut x, mut y, mut width, mut height) = new.place;
    if child || style & ws::POPUP != 0 {
        // CW_USEDEFAULT means nothing for these.
        [&mut x, &mut y, &mut width, &mut height].into_iter().filter(|v| **v == DEFAULT).for_each(|v| *v = 0);
    } else {
        if x == DEFAULT {
            (x, y) = (60, 60);
        }
        if y == DEFAULT {
            y = 60;
        }
        if width == DEFAULT {
            (width, height) = (720, 520);
        }
    }
    let place = Place::sized(x, y, width.max(0), height.max(0));
    let show = style & ws::VISIBLE != 0;
    let window = {
        let mut windows = all();
        windows.last += 0x12;
        let window = windows.last;
        let (owner, parent) = if child { (0, new.parent) } else { (windows.outermost(new.parent), 0) };
        let owner = if windows.get(owner).is_some() { owner } else { 0 };
        let (proc, extra) = (windows.classes[class].proc, windows.classes[class].window_extra);
        windows.all.insert(window, Window {
            class,
            proc,
            style: style & !ws::VISIBLE,
            ex,
            menu: if child { new.menu } else { 0 },
            parent,
            owner,
            place,
            client: Place::default(),
            children: Vec::new(),
            text: Vec::new(),
            data: 0,
            extra: vec![0; extra],
            instance: new.instance,
            thread: thread::id(),
            update: Region::none(),
            erase: false,
            frame: false,
            scrolls: Default::default(),
            props: Vec::new(),
            shape: None,
            shown: None,
            over: 0,
            own_dc: 0,
            state: None,
            icons: [0; 2],
            still: false,
            before: None,
            sized: child,
            going: false,
        });
        window
    };
    if !child {
        // The one the class names, if it is given none.
        let menu = if new.menu != 0 { new.menu } else { class_menu(class) };
        with(window, |w| w.menu = menu);
    }
    let create = Create {
        with: new.with,
        instance: new.instance,
        menu: new.menu,
        parent: new.parent,
        height: place.height(),
        width: place.width(),
        y,
        x,
        style,
        name,
        class: class_at,
        ex,
    };
    // HCBT_CREATEWND
    let hooked = [&raw const create as Word, 0];
    let stopped = message::hook(5, 3, window, hooked.as_ptr() as Long).unwrap_or(0) != 0;
    let at = &raw const create as Long;
    if !child || style & ws::THICKFRAME != 0 {
        let mut limits = limits();
        send(window, wm::GETMINMAXINFO, 0, limits.as_mut_ptr() as Long);
    }
    if stopped || send(window, wm::NCCREATE, 0, at) == 0 {
        forget(window);
        return 0;
    }
    renew_client(window);
    // Only now others find it: a parent may put its children in their places meanwhile,
    // and this one could not take that yet.
    {
        let mut windows = all();
        match windows.get(window).map(|w| w.parent) {
            None => return 0,
            Some(0) => windows.top.insert(0, window),
            Some(parent) => match windows.all.get_mut(&parent) {
                // New children are under the others.
                Some(parent) => parent.children.push(window),
                None => {
                    drop(windows);
                    forget(window);
                    return 0;
                }
            },
        }
    }
    if send(window, wm::CREATE, 0, at) == -1 {
        destroy(window);
        return 0;
    }
    if with(window, |_| ()).is_none() {
        return 0;
    }
    if child {
        tell_size(window);
    }
    if child && ex & ws::EX_NOPARENTNOTIFY == 0 {
        tell_parent(window, wm::CREATE);
    }
    if show {
        show_window_as(window, if child { 8 } else { 1 });
    }
    if with(window, |_| ()).is_some() { window } else { 0 }
}
fn class_menu(class: usize) -> Word {
    let (instance, menu, name) = {
        let windows = all();
        let class = &windows.classes[class];
        (class.instance, class.menu, class.menu_name.clone())
    };
    match menu {
        0 => 0,
        _ if menu >> 16 == 0 => menu::load(instance, wolfos_winpe::resource::Name::Number(menu as u16)),
        _ => menu::load(instance, wolfos_winpe::resource::Name::Text(name)),
    }
}
/// WM_PARENTNOTIFY goes up to the outermost.
pub fn tell_parent(window: Word, what: u32) {
    let id = with(window, |w| w.menu & 0xffff).unwrap_or(0);
    let mut at = window;
    while let Some((parent, true)) = with(at, |w| (w.parent, w.child() && w.ex & ws::EX_NOPARENTNOTIFY == 0)) {
        send(parent, wm::PARENTNOTIFY, Word::from(what) | id << 16, window as Long);
        at = parent;
    }
}
/// Two numbers of 16 bits as one parameter.
pub const fn pair(x: i32, y: i32) -> Long {
    ((y as u32) << 16 | x as u32 & 0xffff) as i32 as Long
}
/// And back, with their signs.
pub const fn unpair(l: Long) -> Point {
    (l as i16 as i32, (l >> 16) as i16 as i32)
}
fn limits() -> [Point; 5] {
    let whole = gdi::screen();
    [(0, 0), whole, (0, 0), (120, 38), whole]
}

#[allow(clippy::too_many_arguments)]
fn create(ex: u32, class: Word, name: Word, style: u32, place: (i32, i32, i32, i32), parent: Word, menu: Word, instance: Word, with: Word, is_wide: bool) -> Word {
    // HWND_MESSAGE: one that is never shown.
    let parent = if parent == (-3i64) as Word { 0 } else { parent };
    let class_text = class_name(class, is_wide);
    let Some(n) = all().class(&class_text) else {
        set_error(1407);
        return 0;
    };
    let text = if is_wide { text::units(name as *const u16) } else { gdi::units_of_a(name as *const u8, -1) };
    let known = all().classes[n].name.clone();
    // What a procedure of the other kind sees is turned over in `message`.
    let mut name_at = name;
    let own: Vec<u16> = text.iter().copied().chain([0]).collect();
    let class_own: Vec<u16> = known.encode_utf16().chain([0]).collect();
    let mut class_at = class;
    if !is_wide {
        name_at = if name == 0 { 0 } else { own.as_ptr() as Word };
        if class >> 16 != 0 {
            class_at = class_own.as_ptr() as Word;
        }
    }
    if ex & mdi::EX_CHILD == 0 || !mdi::is_client(parent) {
        return make_with(n, New { ex, class: &known, text: &text, style, place, parent, menu, instance, with }, name_at, class_at);
    }
    let (mut style, mut place, mut menu) = (style, place, menu);
    let document = mdi::prepare(parent, [class_at, name_at, instance, with], &mut style, &mut place, &mut menu);
    let window = make_with(n, New { ex, class: &known, text: &text, style, place, parent, menu, instance, with: &raw const document as Word }, name_at, class_at);
    if window != 0 {
        mdi::made(parent, window);
    }
    window
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_a(
    ex: u32, class: Word, name: Word, style: u32, x: i32, y: i32, width: i32, height: i32, parent: Word, menu: Word, instance: Word, with: Word,
) -> Word {
    create(ex, class, name, style, (x, y, width, height), parent, menu, instance, with, false)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn create_w(
    ex: u32, class: Word, name: Word, style: u32, x: i32, y: i32, width: i32, height: i32, parent: Word, menu: Word, instance: Word, with: Word,
) -> Word {
    create(ex, class, name, style, (x, y, width, height), parent, menu, instance, with, true)
}
/// It is not there any more.
fn forget(window: Word) {
    close(window);
    message::forget(window);
    let (own_dc, menu) = {
        let mut windows = all();
        let Some(w) = windows.all.remove(&window) else { return };
        let list = match windows.all.get_mut(&w.parent) {
            Some(parent) => &mut parent.children,
            None => &mut windows.top,
        };
        list.retain(|&other| other != window);
        if windows.caret.window == window {
            windows.caret = Caret::default();
        }
        (w.own_dc, if w.child() { 0 } else { w.menu })
    };
    if own_dc != 0 {
        gdi::end_dc(own_dc);
    }
    if menu != 0 {
        menu::destroy_menu(menu);
    }
}
pub fn destroy(window: Word) {
    if with(window, |w| mem::replace(&mut w.going, true)) != Some(false) {
        return;
    }
    // HCBT_DESTROYWND
    message::hook(5, 4, window, 0);
    let (child, own_child) = with(window, |w| (w.child(), w.parent != 0)).unwrap_or((false, false));
    if child {
        tell_parent(window, wm::DESTROY);
    }
    hide(window);
    if !own_child {
        // Windows that belong to this one go with it.
        let owned: Vec<Word> = all().all.iter().filter(|(_, w)| w.owner == window).map(|(&id, _)| id).collect();
        owned.into_iter().for_each(destroy);
    }
    destroy_tree(window);
}
fn destroy_tree(window: Word) {
    message::leave(window);
    send(window, wm::DESTROY, 0, 0);
    let children = with(window, |w| w.children.clone()).unwrap_or_default();
    children.into_iter().for_each(|child| {
        with(child, |w| w.going = true);
        destroy_tree(child);
    });
    send(window, wm::NCDESTROY, 0, 0);
    forget(window);
}
pub extern "win64" fn destroy_window(window: Word) -> u32 {
    if asked(window, |w| w.thread == thread::id()) != Some(true) {
        return 0;
    }
    destroy(window);
    1
}
/// A thread's windows go with it.
pub fn thread_ended(id: u32) {
    let left: Vec<Word> = WINDOWS.get().all.iter().filter(|(_, w)| w.thread == id && w.parent == 0).map(|(&w, _)| w).collect();
    left.into_iter().for_each(|window| {
        let inside = all().tree(window);
        inside.into_iter().rev().for_each(forget);
    });
}

// Moving, sizing and showing.

pub const NOSIZE: u32 = 1;
pub const NOMOVE: u32 = 2;
pub const NOZORDER: u32 = 4;
pub const NOREDRAW: u32 = 8;
pub const NOACTIVATE: u32 = 0x10;
pub const FRAMECHANGED: u32 = 0x20;
const SHOW: u32 = 0x40;
const HIDE: u32 = 0x80;
const NOSENDCHANGING: u32 = 0x400;
const NOCLIENTSIZE: u32 = 0x800;
const NOCLIENTMOVE: u32 = 0x1000;

/// WINDOWPOS
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Position {
    window: Word,
    after: Word,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    flags: u32,
}
as_large!(Position: 28, 40);

/// Ask the program for the window's client area; whether it changed.
fn renew_client(window: Word) -> bool {
    let Some(place) = with(window, |w| w.place) else { return false };
    let mut asked = [place, place, place];
    // NCCALCSIZE_PARAMS: three places and the WINDOWPOS.
    #[repr(C)]
    struct Parameters([Place; 3], *const Position);
    let position = Position { window, x: place.left, y: place.top, width: place.width(), height: place.height(), ..Position::default() };
    let mut parameters = Parameters(asked, &raw const position);
    send(window, wm::NCCALCSIZE, 1, &raw mut parameters as Long);
    asked[0] = parameters.0[0];
    with(window, |w| {
        let client = asked[0].moved(-place.left, -place.top);
        mem::replace(&mut w.client, client) != client
    }).unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
pub fn set_place(window: Word, after: Word, x: i32, y: i32, width: i32, height: i32, flags: u32) -> bool {
    let Some(old) = asked(window, |w| w.place) else { return false };
    let mut position = Position { window, after, x, y, width: width.max(0), height: height.max(0), flags };
    if flags & NOMOVE != 0 {
        (position.x, position.y) = (old.left, old.top);
    }
    if flags & NOSIZE != 0 {
        (position.width, position.height) = (old.width(), old.height());
    }
    if flags & NOSENDCHANGING == 0 {
        send(window, wm::WINDOWPOSCHANGING, 0, &raw mut position as Long);
    }
    let Position { after, x, y, width, height, mut flags, .. } = position;
    let new = Place::sized(
        if flags & NOMOVE != 0 { old.left } else { x },
        if flags & NOMOVE != 0 { old.top } else { y },
        if flags & NOSIZE != 0 { old.width() } else { width.clamp(0, 0x7fff) },
        if flags & NOSIZE != 0 { old.height() } else { height.clamp(0, 0x7fff) },
    );
    let sized = (new.width(), new.height()) != (old.width(), old.height());
    let moved = (new.left, new.top) != (old.left, old.top);
    let was_seen = style(window) & ws::VISIBLE != 0;
    let order = flags & NOZORDER == 0 && reorder(window, after);
    if !sized && !moved && !order && flags & (SHOW | HIDE | FRAMECHANGED) == 0 {
        return finish_place(window, flags);
    }
    let own = with(window, |w| w.own()).unwrap_or(false);
    // Where it was is to be painted by what is there then.
    let (surface, before) = {
        let windows = all();
        (windows.surface(window), windows.visible(window, false, false))
    };
    with(window, |w| w.place = new);
    let mut reclient = false;
    if sized || flags & FRAMECHANGED != 0 {
        reclient = renew_client(window);
        flags |= if reclient || sized { 0 } else { NOCLIENTSIZE };
    } else {
        flags |= NOCLIENTSIZE;
    }
    if own && sized {
        fit_shown(window);
        // It was empty until now.
        if was_seen && flags & HIDE == 0 && with(window, |w| w.shown.is_none()).unwrap_or(false) && open(window) {
            redraw_all(window);
        }
    }
    if flags & SHOW != 0 && !was_seen {
        with(window, |w| w.style |= ws::VISIBLE);
        if !open(window) {
            with(window, |w| w.style &= !ws::VISIBLE);
            return false;
        }
        redraw_all(window);
    }
    if flags & HIDE != 0 && was_seen {
        with(window, |w| w.style &= !ws::VISIBLE);
        if with(window, |w| w.parent == 0).unwrap_or(false) {
            let mut windows = all();
            windows.expose(surface, &before);
            drop(windows);
            close(window);
        } else {
            all().expose(surface, &before);
        }
        message::hidden(window);
    } else if was_seen && flags & NOREDRAW == 0 {
        if own {
            if sized || flags & FRAMECHANGED != 0 {
                let class = with(window, |w| w.class).unwrap_or(0);
                let whole = all().classes[class].style & 3 != 0 || reclient;
                if whole || sized {
                    redraw_all(window);
                } else {
                    with(window, |w| w.frame = true);
                }
            }
        } else {
            let mut windows = all();
            let now = windows.visible(window, false, false);
            windows.expose(surface, &before.with(&now));
        }
    }
    if !moved {
        flags |= NOMOVE | NOCLIENTMOVE;
    }
    if !sized {
        flags |= NOSIZE;
    }
    let mut position = Position { window, after, x: new.left, y: new.top, width: new.width(), height: new.height(), flags };
    send(window, wm::WINDOWPOSCHANGED, 0, &raw mut position as Long);
    finish_place(window, flags)
}
fn finish_place(window: Word, flags: u32) -> bool {
    if flags & (NOACTIVATE | HIDE) == 0 && style(window) & (ws::VISIBLE | ws::CHILD) == ws::VISIBLE {
        message::activate(window, 1);
    }
    true
}
/// The desktop's window and the picture take the size of the program's.
fn fit_shown(window: Word) {
    let size = with(window, |w| {
        let drawn = w.drawn();
        let size = (drawn.width().clamp(64, 1024), drawn.height().clamp(48, 768));
        let shown = w.shown.as_mut()?;
        if shown.size == size {
            return None;
        }
        // The desktop says with an event how large it really became.
        if shown.window.size(size.0 as u32, size.1 as u32).is_ok() {
            shown.size = size;
            shown.pixels.clear();
        }
        Some(size)
    }).flatten();
    if let Some((width, height)) = size {
        gdi::set_surface(window, width, height);
    }
}
/// HWND_TOP 0, HWND_BOTTOM 1, HWND_TOPMOST -1, HWND_NOTOPMOST -2, or behind
/// another. Whether the order changed.
fn reorder(window: Word, after: Word) -> bool {
    let mut windows = all();
    let Some(parent) = windows.get(window).map(|w| w.parent) else { return false };
    let list = match windows.all.get_mut(&parent) {
        Some(parent) => &mut parent.children,
        None => &mut windows.top,
    };
    let before = list.clone();
    list.retain(|&w| w != window);
    let at = match after as Long {
        0 | -1 | -2 => 0,
        1 => list.len(),
        _ => list.iter().position(|&w| w == after).map_or(0, |n| n + 1),
    };
    list.insert(at, window);
    *list != before
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn set_window_pos(window: Word, after: Word, x: i32, y: i32, width: i32, height: i32, flags: u32) -> u32 {
    set_place(window, after, x, y, width, height, flags).into()
}
pub extern "win64" fn move_window(window: Word, x: i32, y: i32, width: i32, height: i32, _repaint: u32) -> u32 {
    set_place(window, 0, x, y, width, height, NOZORDER | NOACTIVATE).into()
}
/// Places to be set together; here one after the other at the end.
static LATER: Global<Vec<(Word, Vec<(Word, Word, [i32; 4], u32)>)>> = Global::new(Vec::new());
pub extern "win64" fn begin_defer(_count: i32) -> Word {
    let mut later = LATER.get();
    let handle = later.last().map_or(0x100, |l| l.0) + 1;
    later.push((handle, Vec::new()));
    handle
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn defer_pos(handle: Word, window: Word, after: Word, x: i32, y: i32, width: i32, height: i32, flags: u32) -> Word {
    match LATER.get().iter_mut().find(|l| l.0 == handle) {
        Some((_, list)) => {
            list.push((window, after, [x, y, width, height], flags));
            handle
        }
        None => 0,
    }
}
pub extern "win64" fn end_defer(handle: Word) -> u32 {
    let list = {
        let mut later = LATER.get();
        match later.iter().position(|l| l.0 == handle) {
            Some(n) => later.remove(n).1,
            None => return 0,
        }
    };
    for (window, after, [x, y, width, height], flags) in list {
        set_place(window, after, x, y, width, height, flags);
    }
    1
}
pub fn hide(window: Word) {
    if style(window) & ws::VISIBLE != 0 {
        set_place(window, 0, 0, 0, 0, 0, HIDE | NOSIZE | NOMOVE | NOZORDER | NOACTIVATE);
    }
}
fn tell_size(window: Word) {
    let client = client_size(window);
    send(window, wm::SIZE, 0, pair(client.0, client.1));
    let (left, top) = with(window, |w| (w.place.left + w.client.left, w.place.top + w.client.top)).unwrap_or((0, 0));
    send(window, wm::MOVE, 0, pair(left, top));
}
/// SW_*; whether it was seen before.
pub fn show_window_as(window: Word, how: i32) -> bool {
    let Some((was, child)) = asked(window, |w| (w.seen(), w.child())) else { return false };
    if how == 0 {
        if was {
            send(window, wm::SHOWWINDOW, 0, 0);
            hide(window);
        }
        return was;
    }
    if !was {
        send(window, wm::SHOWWINDOW, 1, 0);
        let quiet = child || matches!(how, 4 | 7 | 8);
        set_place(window, 0, 0, 0, 0, 0, SHOW | NOSIZE | NOMOVE | if quiet { NOACTIVATE | NOZORDER } else { 0 });
        if with(window, |w| mem::replace(&mut w.sized, true)) == Some(false) {
            tell_size(window);
        }
    }
    let document = child && mdi::client_of(window).is_some();
    // SW_MAXIMIZE: as large as the desktop lets it be; back with SW_RESTORE.
    if how == 3 && document {
        with(window, |w| {
            w.style |= ws::MAXIMIZE;
            w.before.get_or_insert(w.place);
        });
        mdi::fill(window);
    } else if how == 3 && !child {
        let place = with(window, |w| {
            w.style |= ws::MAXIMIZE;
            let place = w.place;
            w.before.get_or_insert(place);
        });
        let _ = place;
        set_place(window, 0, 0, 0, gdi::screen().0, gdi::screen().1, NOZORDER | NOACTIVATE | FRAMECHANGED);
    } else if how == 9 || how == 1 {
        let before = with(window, |w| {
            w.style &= !(ws::MAXIMIZE | ws::MINIMIZE);
            w.before.take()
        }).flatten();
        if let Some(p) = before {
            set_place(window, 0, p.left, p.top, p.width(), p.height(), NOZORDER | NOACTIVATE | FRAMECHANGED);
        }
    }
    if document {
        mdi::changed(window);
    }
    was
}
pub extern "win64" fn show_window_call(window: Word, how: i32) -> u32 {
    show_window_as(window, how).into()
}
pub extern "win64" fn show_owned(window: Word, on: u32) -> u32 {
    let owned: Vec<Word> = all().all.iter().filter(|(_, w)| w.owner == window).map(|(&id, _)| id).collect();
    owned.into_iter().for_each(|w| {
        show_window_as(w, if on != 0 { 4 } else { 0 });
    });
    1
}

// Painting.

/// Everything of it, with all that is in it.
pub fn redraw_all(window: Word) {
    let mut windows = all();
    let surface = windows.surface(window);
    let area = windows.visible(window, false, false);
    windows.expose(surface, &area);
}
/// A part of the client area, or all of it.
pub fn invalidate(window: Word, area: Option<Region>, erase: bool) {
    let mut windows = all();
    let Some(w) = windows.all.get_mut(&window) else { return };
    let all = Region::of(w.client);
    let area = match area {
        Some(area) => area.moved(w.client.left, w.client.top).common(&all),
        None => all,
    };
    if area.is_empty() || !w.seen() {
        return;
    }
    w.update = w.update.with(&area);
    w.erase |= erase;
    // What it draws over is painted after it.
    if w.style & ws::CLIPCHILDREN == 0 && !w.children.is_empty() {
        let by = windows.to_picture(windows.surface(window));
        let (x, y) = windows.corner(window);
        let area = area.moved(x + by.0, y + by.1);
        for child in windows.tree(window).into_iter().skip(1) {
            let part = windows.visible(child, false, false).common(&area);
            if part.is_empty() {
                continue;
            }
            let (x, y) = windows.corner(child);
            let part = part.moved(-x - by.0, -y - by.1);
            if let Some(w) = windows.all.get_mut(&child) {
                w.frame |= !part.without(&w.client).is_empty();
                w.erase = true;
                w.update = w.update.with(&part.within(&w.client));
            }
        }
    }
}
fn needs_painting(windows: &Windows, w: Word) -> bool {
    windows.get(w).is_some_and(|w| w.frame || !w.update.is_empty()) && {
        let mut at = w;
        while let Some(w) = windows.get(at) {
            if !w.seen() || w.still {
                return false;
            }
            at = w.parent;
        }
        true
    }
}
/// The next window of a thread that has something to paint.
pub fn to_paint(thread: u32, only: Word) -> Option<Word> {
    let windows = all();
    let mine = |w: &Word| windows.all[w].thread == thread && needs_painting(&windows, *w);
    let tops = if only != 0 { vec![only] } else { windows.top.iter().rev().copied().collect() };
    tops.into_iter().filter(|w| windows.get(*w).is_some()).flat_map(|w| windows.tree(w)).find(mine)
}
/// Draw the frame if that has to be; whether the inside has to be painted.
pub fn paint_frame(window: Word) -> bool {
    if with(window, |w| mem::take(&mut w.frame)) == Some(true) {
        send(window, wm::NCPAINT, 1, 0);
    }
    with(window, |w| !w.update.is_empty()).unwrap_or(false)
}
pub fn update(window: Word) {
    let list = all().tree(window);
    for window in list {
        if needs_painting(&all(), window) && paint_frame(window) {
            send(window, wm::PAINT, 0, 0);
        }
    }
}
pub extern "win64" fn update_window(window: Word) -> u32 {
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    if needs_painting(&all(), window) && paint_frame(window) {
        send(window, wm::PAINT, 0, 0);
    }
    show_soon();
    1
}
/// PAINTSTRUCT
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Paint {
    pub dc: Word,
    pub erase: u32,
    pub place: Place,
    rest: [u32; 10],
}
as_large!(Paint: 64, 72);
pub extern "win64" fn begin_paint(window: Word, to: *mut Paint) -> Word {
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    paint_frame(window);
    let (at, erase, place) = {
        let mut windows = all();
        let Some(mut at) = windows.dc_place(window, true, false) else { return 0 };
        let Some(w) = windows.all.get_mut(&window) else { return 0 };
        let update = mem::take(&mut w.update).moved(at.origin.0 - w.client.left, at.origin.1 - w.client.top);
        at.visible = at.visible.common(&update);
        let place = at.visible.bounds().moved(-at.origin.0, -at.origin.1);
        (at, mem::take(&mut w.erase), if at_empty(&update) { Place::default() } else { place })
    };
    let own = own_dc(window);
    let dc = if own != 0 { own } else { gdi::window_dc(window, None) };
    gdi::place_dc(dc, Some(at));
    let left = erase && send(window, wm::ERASEBKGND, dc, 0) == 0;
    put(to, Paint { dc, erase: left.into(), place, ..Paint::default() });
    dc
}
fn at_empty(region: &Region) -> bool {
    region.is_empty()
}
pub extern "win64" fn end_paint(window: Word, paint: *const Paint) -> u32 {
    release(window, get(paint).dc);
    show_soon();
    1
}
fn own_dc(window: Word) -> Word {
    let Some((class, dc)) = with(window, |w| (w.class, w.own_dc)) else { return 0 };
    // CS_OWNDC
    if all().classes[class].style & 0x20 == 0 {
        return 0;
    }
    if dc != 0 {
        return dc;
    }
    let dc = gdi::window_dc(window, None);
    with(window, |w| w.own_dc = dc);
    dc
}
fn release(window: Word, dc: Word) -> bool {
    if with(window, |w| w.own_dc) == Some(dc) && dc != 0 {
        let at = all().dc_place(window, true, false);
        gdi::place_dc(dc, at);
        return true;
    }
    gdi::end_dc(dc)
}
pub extern "win64" fn get_dc(window: Word) -> Word {
    get_dc_ex(window, 0, 0)
}
/// DCX_WINDOW 1, CLIPCHILDREN 8, EXCLUDERGN 0x40, INTERSECTRGN 0x80
pub extern "win64" fn get_dc_ex(window: Word, region: Word, flags: u32) -> Word {
    if window == 0 || window == DESKTOP {
        return gdi::window_dc(0, None);
    }
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    let mut at = all().dc_place(window, flags & 1 == 0, flags & 8 != 0);
    if let (Some(at), Some(region)) = (&mut at, gdi::region_copy(region).filter(|_| region > 1)) {
        let corner = place_of(window);
        let by = { let windows = all(); windows.to_picture(windows.surface(window)) };
        let region = region.moved(by.0, by.1);
        let _ = corner;
        if flags & 0x80 != 0 {
            at.visible = at.visible.common(&region);
        } else if flags & 0x40 != 0 {
            at.visible = at.visible.less(&region);
        }
    }
    let own = if flags & 1 == 0 { own_dc(window) } else { 0 };
    if own != 0 {
        gdi::place_dc(own, at);
        return own;
    }
    gdi::window_dc(window, at)
}
pub extern "win64" fn get_window_dc(window: Word) -> Word {
    get_dc_ex(window, 0, 1)
}
pub extern "win64" fn release_dc(window: Word, dc: Word) -> u32 {
    release(window, dc).into()
}
pub extern "win64" fn window_from_dc(dc: Word) -> Word {
    gdi::dc_window(dc).unwrap_or(0)
}
pub extern "win64" fn invalidate_rect(window: Word, place: *const Place, erase: u32) -> u32 {
    if window == 0 {
        let tops = all().top.clone();
        tops.into_iter().for_each(redraw_all);
        return 1;
    }
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    invalidate(window, (!place.is_null()).then(|| Region::of(get(place))), erase != 0);
    1
}
pub extern "win64" fn invalidate_region(window: Word, region: Word, erase: u32) -> u32 {
    invalidate(window, if region == 0 { None } else { gdi::region_copy(region) }, erase != 0);
    1
}
fn validate(window: Word, area: Option<Region>) {
    with(window, |w| match area {
        Some(area) => w.update = w.update.less(&area.moved(w.client.left, w.client.top)),
        None => {
            w.update = Region::none();
            w.erase = false;
        }
    });
}
pub extern "win64" fn validate_rect(window: Word, place: *const Place) -> u32 {
    validate(window, (!place.is_null()).then(|| Region::of(get(place))));
    asked(window, |_| ()).is_some().into()
}
pub extern "win64" fn validate_region(window: Word, region: Word) -> u32 {
    validate(window, if region == 0 { None } else { gdi::region_copy(region) });
    1
}
pub extern "win64" fn redraw_window(window: Word, place: *const Place, region: Word, flags: u32) -> u32 {
    let window = if window == 0 { all().top.first().copied().unwrap_or(0) } else { window };
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    let area = if region != 0 { gdi::region_copy(region) } else { (!place.is_null()).then(|| Region::of(get(place))) };
    if flags & 1 != 0 {
        if flags & 0x80 != 0 || flags & 0x400 != 0 {
            if area.is_none() {
                redraw_all(window);
            } else {
                let mut windows = all();
                let surface = windows.surface(window);
                let by = windows.to_picture(surface);
                let (x, y) = windows.client_corner(window);
                let area = area.unwrap_or_default().moved(x + by.0, y + by.1).common(&windows.visible(window, false, false));
                windows.expose(surface, &area);
            }
        } else {
            invalidate(window, area, flags & 4 != 0);
        }
    } else if flags & 8 != 0 {
        validate(window, area);
    }
    if flags & 0x300 != 0 {
        update(window);
        show_soon();
    }
    1
}
pub extern "win64" fn get_update_rect(window: Word, to: *mut Place, erase: u32) -> u32 {
    let Some((place, any)) = with(window, |w| (w.update.bounds().moved(-w.client.left, -w.client.top), !w.update.is_empty())) else { return 0 };
    maybe(to, if any { place } else { Place::default() });
    if any && erase != 0 {
        erase_now(window);
    }
    any.into()
}
pub extern "win64" fn get_update_region(window: Word, region: Word, erase: u32) -> u32 {
    let Some(update) = with(window, |w| w.update.moved(-w.client.left, -w.client.top)) else { return 0 };
    let any = match update.places.len() {
        0 => 1,
        1 => 2,
        _ => 3,
    };
    gdi::set_region(region, update);
    if erase != 0 && any != 1 {
        erase_now(window);
    }
    any
}
fn erase_now(window: Word) {
    if with(window, |w| mem::take(&mut w.erase)) != Some(true) {
        return;
    }
    let dc = get_dc(window);
    let update = with(window, |w| w.update.moved(-w.client.left, -w.client.top)).unwrap_or_default();
    let region = gdi::new_region(update);
    gdi::select_clip(dc, region);
    gdi::delete_object(region);
    send(window, wm::ERASEBKGND, dc, 0);
    release(window, dc);
}
/// Move what the client area shows. SW_SCROLLCHILDREN 1, INVALIDATE 2, ERASE 4
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn scroll_window_ex(
    window: Word, x: i32, y: i32, part: *const Place, clip: *const Place, region: Word, to: *mut Place, flags: u32,
) -> u32 {
    let Some(at) = all().dc_place(window, true, false) else { return 0 };
    let (width, height) = client_size(window);
    let given = |p: *const Place| if p.is_null() { Place::new(0, 0, width, height) } else { get(p) };
    let clip = given(clip).common(&Place::new(0, 0, width, height)).moved(at.origin.0, at.origin.1);
    let within = at.visible.within(&clip);
    let from = given(part).moved(at.origin.0, at.origin.1);
    let left = gdi::scroll(at.surface, &within, from, (x, y)).moved(-at.origin.0, -at.origin.1);
    // What waits to be painted there moves, too.
    with(window, |w| {
        let part = from.moved(w.client.left - at.origin.0, w.client.top - at.origin.1);
        let waits = w.update.within(&part);
        w.update = w.update.without(&part).with(&waits.moved(x, y).within(&w.client));
    });
    if flags & 1 != 0 {
        let children = with(window, |w| w.children.clone()).unwrap_or_default();
        for child in children {
            let place = with(child, |w| w.place).unwrap_or_default();
            if !place.common(&given(part)).is_empty() {
                set_place(child, 0, place.left + x, place.top + y, 0, 0, NOSIZE | NOZORDER | NOACTIVATE);
            }
        }
    }
    if region != 0 {
        gdi::set_region(region, left.clone());
    }
    maybe(to, left.bounds());
    let shape = if left.is_empty() { 1 } else if left.places.len() == 1 { 2 } else { 3 };
    if flags & 2 != 0 {
        invalidate(window, Some(left), flags & 4 != 0);
    }
    shape
}
pub extern "win64" fn scroll_window(window: Word, x: i32, y: i32, part: *const Place, clip: *const Place) -> u32 {
    let children = if part.is_null() { 1 } else { 0 };
    (scroll_window_ex(window, x, y, part, clip, 0, core::ptr::null_mut(), children | 2 | 4) != 0).into()
}
pub extern "win64" fn scroll_dc(dc: Word, x: i32, y: i32, part: *const Place, clip: *const Place, region: Word, to: *mut Place) -> u32 {
    let mut whole = Place::default();
    gdi::clip_box(dc, &mut whole);
    let from = if part.is_null() { whole } else { get(part) };
    let clip = if clip.is_null() { whole } else { get(clip).common(&whole) };
    let target = from.moved(x, y).common(&clip);
    let done = gdi::bit_blt(dc, target.left, target.top, target.width(), target.height(), dc, target.left - x, target.top - y, 0xcc_0020);
    let left = Region::of(from.common(&clip)).less(&Region::of(target));
    maybe(to, left.bounds());
    if region != 0 {
        gdi::set_region(region, left);
    }
    done
}

// The caret.

/// Half a blink, in milliseconds.
pub extern "win64" fn caret_time() -> u32 {
    530
}
pub extern "win64" fn create_caret(window: Word, _bitmap: Word, width: i32, height: i32) -> u32 {
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    all().caret = Caret { window, size: (width.max(1), height), at: (0, 0), hidden: 1, since: wolfos::ticks() };
    1
}
pub extern "win64" fn destroy_caret() -> u32 {
    all().caret = Caret::default();
    1
}
pub extern "win64" fn set_caret(x: i32, y: i32) -> u32 {
    let mut windows = all();
    windows.caret.at = (x, y);
    windows.caret.since = wolfos::ticks();
    1
}
pub extern "win64" fn get_caret(to: *mut Point) -> u32 {
    put(to, all().caret.at);
    1
}
pub extern "win64" fn show_caret(window: Word) -> u32 {
    let mut windows = all();
    let caret = &mut windows.caret;
    let mine = caret.window != 0 && (window == 0 || window == caret.window);
    if mine {
        caret.hidden -= 1;
    }
    mine.into()
}
pub extern "win64" fn hide_caret(window: Word) -> u32 {
    let mut windows = all();
    let caret = &mut windows.caret;
    let mine = caret.window != 0 && (window == 0 || window == caret.window);
    if mine {
        caret.hidden = caret.hidden.max(0) + 1;
    }
    mine.into()
}

// Asking about windows, and changing them.

pub extern "win64" fn is_window(window: Word) -> u32 {
    with(window, |_| ()).is_some().into()
}
pub extern "win64" fn is_window_wide(window: Word) -> u32 {
    asked(window, |w| w.proc.wide).unwrap_or(false).into()
}
pub extern "win64" fn is_visible(window: Word) -> u32 {
    let windows = all();
    let mut at = window;
    let mut any = false;
    while let Some(w) = windows.get(at) {
        if !w.seen() {
            return 0;
        }
        any = true;
        at = w.parent;
    }
    any.into()
}
pub extern "win64" fn is_enabled(window: Word) -> u32 {
    asked(window, |w| w.style & ws::DISABLED == 0).unwrap_or(false).into()
}
pub extern "win64" fn is_child(parent: Word, window: Word) -> u32 {
    let windows = all();
    let mut at = windows.get(window).map_or(0, |w| w.parent);
    while at != 0 && at != parent {
        at = windows.get(at).map_or(0, |w| w.parent);
    }
    (at != 0).into()
}
pub extern "win64" fn is_minimized(window: Word) -> u32 {
    (style(window) & ws::MINIMIZE != 0).into()
}
pub extern "win64" fn is_maximized(window: Word) -> u32 {
    (style(window) & ws::MAXIMIZE != 0).into()
}
pub extern "win64" fn enable_window(window: Word, on: u32) -> u32 {
    let Some(was) = asked(window, |w| {
        let was = w.style & ws::DISABLED != 0;
        w.style = if on != 0 { w.style & !ws::DISABLED } else { w.style | ws::DISABLED };
        was
    }) else { return 0 };
    if was == (on != 0) {
        if on == 0 {
            message::disabled(window);
        }
        send(window, wm::ENABLE, Word::from(on != 0), 0);
    }
    was.into()
}
pub extern "win64" fn get_window_rect(window: Word, to: *mut Place) -> u32 {
    if window == DESKTOP {
        put(to, Place::new(0, 0, gdi::screen().0, gdi::screen().1));
        return 1;
    }
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    put(to, place_of(window));
    1
}
pub extern "win64" fn get_client_rect(window: Word, to: *mut Place) -> u32 {
    if window == DESKTOP {
        return get_window_rect(window, to);
    }
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    let (width, height) = client_size(window);
    put(to, Place::new(0, 0, width, height));
    1
}
pub extern "win64" fn client_to_screen_call(window: Word, at: *mut Point) -> u32 {
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    put(at, client_to_screen(window, get(at)));
    1
}
pub extern "win64" fn screen_to_client_call(window: Word, at: *mut Point) -> u32 {
    if asked(window, |_| ()).is_none() {
        return 0;
    }
    put(at, screen_to_client(window, get(at)));
    1
}
pub extern "win64" fn map_points(from: Word, to: Word, points: *mut Point, count: u32) -> i32 {
    let (a, b) = (client_to_screen(from, (0, 0)), client_to_screen(to, (0, 0)));
    let by = (a.0 - b.0, a.1 - b.1);
    for at in (0..count as usize).map(|n| points.wrapping_add(n)) {
        let (x, y) = get(at);
        put(at, (x + by.0, y + by.1));
    }
    pair(by.0, by.1) as i32
}
fn adjust(place: *mut Place, style: u32, menu: bool, ex: u32) -> u32 {
    let child = style & (ws::CHILD | ws::POPUP) == ws::CHILD;
    let (desktop, drawn) = frames(style, ex, !child);
    let p = get(place);
    let up = if menu { MENU_HEIGHT } else { 0 };
    put(place, Place {
        left: p.left - desktop[0] - drawn[0],
        top: p.top - desktop[1] - drawn[1] - up,
        right: p.right + desktop[2] + drawn[2],
        bottom: p.bottom + desktop[3] + drawn[3],
    });
    1
}
pub extern "win64" fn adjust_rect(place: *mut Place, style: u32, menu: u32) -> u32 {
    adjust(place, style, menu != 0, 0)
}
pub extern "win64" fn adjust_rect_ex(place: *mut Place, style: u32, menu: u32, ex: u32) -> u32 {
    adjust(place, style, menu != 0, ex)
}
pub extern "win64" fn get_placement(window: Word, to: *mut u32) -> u32 {
    let Some((style, place, before)) = asked(window, |w| (w.style, w.place, w.before)) else { return 0 };
    let show = if style & ws::MAXIMIZE != 0 { 3 } else { u32::from(style & ws::VISIBLE != 0) };
    [44, 0, show, u32::MAX, u32::MAX, u32::MAX, u32::MAX].into_iter().enumerate().for_each(|(n, v)| put(to.wrapping_add(n), v));
    put(to.wrapping_add(7).cast(), before.unwrap_or(place));
    1
}
pub extern "win64" fn set_placement(window: Word, from: *const u32) -> u32 {
    let place = get(from.wrapping_add(7).cast::<Place>());
    if !set_place(window, 0, place.left, place.top, place.width(), place.height(), NOZORDER | NOACTIVATE) {
        return 0;
    }
    show_window_as(window, get(from.wrapping_add(2)) as i32);
    1
}

pub extern "win64" fn get_parent(window: Word) -> Word {
    asked(window, |w| if w.parent != 0 { w.parent } else if w.style & ws::POPUP != 0 { w.owner } else { 0 }).unwrap_or(0)
}
/// GA_PARENT 1, GA_ROOT 2, GA_ROOTOWNER 3
pub extern "win64" fn get_ancestor(window: Word, which: u32) -> Word {
    match which {
        1 => with(window, |w| if w.parent == 0 { DESKTOP } else { w.parent }).unwrap_or(0),
        2 => all().outermost(window),
        3 => {
            let mut at = all().outermost(window);
            while let Some(owner) = with(at, |w| w.owner).filter(|&o| o != 0) {
                at = owner;
            }
            at
        }
        _ => 0,
    }
}
pub extern "win64" fn set_parent(window: Word, parent: Word) -> Word {
    let Some(old) = asked(window, |w| w.parent) else { return 0 };
    let seen = show_window_as(window, 0);
    {
        let mut windows = all();
        match windows.all.get_mut(&old) {
            Some(w) => w.children.retain(|&c| c != window),
            None => windows.top.retain(|&c| c != window),
        }
        let parent = if windows.get(parent).is_some() { parent } else { 0 };
        match windows.all.get_mut(&parent) {
            Some(w) => w.children.insert(0, window),
            None => windows.top.insert(0, window),
        }
        if let Some(w) = windows.all.get_mut(&window) {
            w.parent = parent;
        }
    }
    renew_client(window);
    if seen {
        show_window_as(window, 5);
    }
    if old == 0 { DESKTOP } else { old }
}
/// GW_*
pub extern "win64" fn get_window(window: Word, which: u32) -> Word {
    let windows = all();
    let Some(w) = windows.get(window) else { return 0 };
    let siblings = windows.get(w.parent).map_or(&windows.top, |p| &p.children);
    let at = siblings.iter().position(|&s| s == window).unwrap_or(0);
    match which {
        0 => siblings.first().copied(),
        1 => siblings.last().copied(),
        2 => siblings.get(at + 1).copied(),
        3 => at.checked_sub(1).and_then(|n| siblings.get(n).copied()),
        4 => Some(w.owner),
        5 => w.children.first().copied(),
        6 => windows.top.iter().copied().find(|&t| windows.all[&t].owner == window && windows.all[&t].seen()).or(Some(window)),
        _ => None,
    }.unwrap_or(0)
}
pub extern "win64" fn get_top_window(window: Word) -> Word {
    let windows = all();
    windows.get(window).map_or(windows.top.first(), |w| w.children.first()).copied().unwrap_or(0)
}
pub extern "win64" fn desktop_window() -> Word {
    DESKTOP
}
fn find(parent: Word, after: Word, class: Option<ClassName>, name: Option<String>) -> Word {
    let windows = all();
    let list = windows.get(parent).map_or(&windows.top, |w| &w.children);
    let from = list.iter().position(|&w| w == after).map_or(0, |n| n + 1);
    let found = list[from..].iter().find(|w| {
        let w = &windows.all[w];
        class.as_ref().is_none_or(|name| windows.class(name) == Some(w.class)) && name.as_ref().is_none_or(|name| String::from_utf16_lossy(&w.text) == *name)
    });
    found.copied().unwrap_or(0)
}
pub extern "win64" fn find_window_a(class: Word, name: *const u8) -> Word {
    find(0, 0, (class != 0).then(|| class_name(class, false)), text::maybe_narrow(name))
}
pub extern "win64" fn find_window_w(class: Word, name: *const u16) -> Word {
    find(0, 0, (class != 0).then(|| class_name(class, true)), text::maybe_wide(name))
}
pub extern "win64" fn find_window_ex_w(parent: Word, after: Word, class: Word, name: *const u16) -> Word {
    find(parent, after, (class != 0).then(|| class_name(class, true)), text::maybe_wide(name))
}
fn enumerate(list: Vec<Word>, call: Word, with_: Long) -> u32 {
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Word, Long) -> u32 = unsafe { mem::transmute(call) };
    list.into_iter().filter(|&w| with(w, |_| ()).is_some()).all(|w| call(w, with_) != 0).into()
}
pub extern "win64" fn enum_windows(call: Word, with: Long) -> u32 {
    let list = all().top.clone();
    enumerate(list, call, with)
}
pub extern "win64" fn enum_thread_windows(thread: u32, call: Word, with: Long) -> u32 {
    let list = {
        let windows = all();
        windows.top.iter().copied().filter(|w| windows.all[w].thread == thread).collect()
    };
    enumerate(list, call, with)
}
pub extern "win64" fn enum_children(parent: Word, call: Word, with: Long) -> u32 {
    let list = {
        let windows = all();
        if windows.get(parent).is_none() { windows.top.clone() } else { windows.tree(parent)[1..].to_vec() }
    };
    enumerate(list, call, with)
}
pub extern "win64" fn window_thread(window: Word, process: *mut u32) -> u32 {
    let Some(thread) = asked(window, |w| w.thread) else { return 0 };
    maybe(process, crate::kernel::process_id());
    thread
}
/// The window at a point of the screen; one that takes no input is none.
pub fn at_point(surface: Word, at: Point, only_enabled: bool) -> Word {
    let windows = all();
    let takes = |w: &Window| w.seen() && !(only_enabled && w.style & ws::DISABLED != 0) && w.ex & ws::EX_TRANSPARENT == 0;
    let holds = |id: Word| {
        let w = &windows.all[&id];
        let (x, y) = windows.corner(id);
        let inside = (at.0 - x, at.1 - y);
        w.whole().holds(inside.0, inside.1) && w.shape.as_ref().is_none_or(|s| s.holds(inside.0, inside.1))
    };
    let mut found = windows.top.iter().copied().find(|&w| {
        let there = surface == 0 || windows.surface(w) == surface;
        there && windows.all[&w].seen() && (w == surface || holds(w))
    }).unwrap_or(0);
    while let Some(w) = windows.get(found) {
        let (x, y) = windows.client_corner(found);
        if !Place::sized(x, y, w.client.width(), w.client.height()).holds(at.0, at.1) {
            break;
        }
        match w.children.iter().copied().find(|&c| takes(&windows.all[&c]) && holds(c)) {
            Some(child) => found = child,
            None => break,
        }
    }
    found
}
pub extern "win64" fn window_from_point(at: u64) -> Word {
    at_point(0, (at as i32, (at >> 32) as i32), true)
}
/// CWP_SKIPINVISIBLE 1, SKIPDISABLED 2, SKIPTRANSPARENT 4
pub extern "win64" fn child_from_point_ex(parent: Word, at: u64, skip: u32) -> Word {
    let (x, y) = (at as i32, (at >> 32) as i32);
    let windows = all();
    let Some(w) = windows.get(parent) else { return 0 };
    if !Place::new(0, 0, w.client.width(), w.client.height()).holds(x, y) {
        return 0;
    }
    let found = w.children.iter().copied().find(|c| {
        let c = &windows.all[c];
        c.place.holds(x, y) && !(skip & 1 != 0 && !c.seen() || skip & 2 != 0 && c.style & ws::DISABLED != 0 || skip & 4 != 0 && c.ex & ws::EX_TRANSPARENT != 0)
    });
    found.unwrap_or(parent)
}
pub extern "win64" fn child_from_point(parent: Word, at: u64) -> Word {
    child_from_point_ex(parent, at, 0)
}

// GetWindowLong and its like.

fn long(window: Word, at: i32, size: usize, to: Option<Word>, is_wide: bool) -> Word {
    if at == -4 {
        let Some(old) = asked(window, |w| w.proc) else { return 0 };
        if let Some(to) = to {
            let new = message::proc_of(to, is_wide);
            with(window, |w| w.proc = new);
        }
        return message::proc_for(old, is_wide);
    }
    let changes_style = matches!(at, -16 | -20);
    let mut pair = [0u32; 2];
    if changes_style {
        pair[0] = asked(window, |w| if at == -16 { w.style } else { w.ex }).unwrap_or(0);
        let Some(to) = to else { return pair[0].into() };
        pair[1] = to as u32;
        send(window, wm::STYLECHANGING, at as Long as Word, pair.as_mut_ptr() as Long);
        with(window, |w| {
            if at == -16 {
                // Whether it is seen is not changed this way.
                w.style = pair[1] & !ws::VISIBLE | w.style & ws::VISIBLE;
            } else {
                w.ex = pair[1];
            }
        });
        send(window, wm::STYLECHANGED, at as Long as Word, pair.as_ptr() as Long);
        return pair[0].into();
    }
    let swap = |place: &mut Word| match to {
        Some(to) => mem::replace(place, to),
        None => *place,
    };
    asked(window, |w| match at {
        -6 => swap(&mut w.instance),
        -8 => {
            if w.parent != 0 { w.parent } else { swap(&mut w.owner) }
        }
        -12 => swap(&mut w.menu),
        -21 => {
            let mut data = w.data as Word;
            let old = swap(&mut data);
            w.data = if size == 4 { Long::from(data as i32) } else { data as Long };
            old
        }
        _ => match to {
            Some(to) => set_number(&mut w.extra, at, size, to),
            None => number(&w.extra, at, size),
        }.unwrap_or_else(|| {
            set_error(1413);
            0
        }),
    }).unwrap_or(0)
}
pub extern "win64" fn get_long_a(window: Word, at: i32) -> u32 {
    long(window, at, 4, None, false) as u32
}
pub extern "win64" fn get_long_w(window: Word, at: i32) -> u32 {
    long(window, at, 4, None, true) as u32
}
pub extern "win64" fn set_long_a(window: Word, at: i32, to: u32) -> u32 {
    long(window, at, 4, Some(to.into()), false) as u32
}
pub extern "win64" fn set_long_w(window: Word, at: i32, to: u32) -> u32 {
    long(window, at, 4, Some(to.into()), true) as u32
}
pub extern "win64" fn get_long_ptr_a(window: Word, at: i32) -> Word {
    long(window, at, 8, None, false)
}
pub extern "win64" fn get_long_ptr_w(window: Word, at: i32) -> Word {
    long(window, at, 8, None, true)
}
pub extern "win64" fn set_long_ptr_a(window: Word, at: i32, to: Word) -> Word {
    long(window, at, 8, Some(to), false)
}
pub extern "win64" fn set_long_ptr_w(window: Word, at: i32, to: Word) -> Word {
    long(window, at, 8, Some(to), true)
}

pub extern "win64" fn set_text_a(window: Word, text: *const u8) -> u32 {
    message::send_a(window, wm::SETTEXT, 0, text as Long) as u32
}
pub fn set_text(window: Word, to: &str) {
    let units: alloc::vec::Vec<u16> = to.encode_utf16().chain([0]).collect();
    set_text_w(window, units.as_ptr());
}
pub extern "win64" fn set_text_w(window: Word, text: *const u16) -> u32 {
    send(window, wm::SETTEXT, 0, text as Long) as u32
}
pub extern "win64" fn get_text_a(window: Word, to: *mut u8, room: i32) -> i32 {
    message::send_a(window, wm::GETTEXT, room.max(0) as Word, to as Long) as i32
}
pub extern "win64" fn get_text_w(window: Word, to: *mut u16, room: i32) -> i32 {
    send(window, wm::GETTEXT, room.max(0) as Word, to as Long) as i32
}
pub extern "win64" fn text_length_a(window: Word) -> i32 {
    message::send_a(window, wm::GETTEXTLENGTH, 0, 0) as i32
}
pub extern "win64" fn text_length_w(window: Word) -> i32 {
    send(window, wm::GETTEXTLENGTH, 0, 0) as i32
}
fn text_changed(window: Word) {
    with(window, |w| {
        let title = title(&w.text);
        if let Some(shown) = w.shown.as_mut().filter(|s| s.title != title) {
            let _ = shown.window.title(&title);
            shown.title = title;
        }
    });
}
fn prop_name(at: Word, is_wide: bool) -> String {
    match class_name(at, is_wide) {
        ClassName::Text(text) => text,
        ClassName::Atom(atom) => alloc::format!("#{atom}"),
    }
}
fn prop(window: Word, name: String, to: Option<Option<Word>>) -> Word {
    asked(window, |w| {
        let at = w.props.iter().position(|(known, _)| known.eq_ignore_ascii_case(&name));
        match (to, at) {
            (None, at) => at.map_or(0, |n| w.props[n].1),
            (Some(None), Some(n)) => w.props.remove(n).1,
            (Some(None), None) => 0,
            (Some(Some(value)), Some(n)) => {
                w.props[n].1 = value;
                1
            }
            (Some(Some(value)), None) => {
                w.props.push((name, value));
                1
            }
        }
    }).unwrap_or(0)
}
pub extern "win64" fn get_prop_a(window: Word, name: Word) -> Word {
    prop(window, prop_name(name, false), None)
}
pub extern "win64" fn get_prop_w(window: Word, name: Word) -> Word {
    prop(window, prop_name(name, true), None)
}
pub extern "win64" fn set_prop_a(window: Word, name: Word, to: Word) -> u32 {
    prop(window, prop_name(name, false), Some(Some(to))) as u32
}
pub extern "win64" fn set_prop_w(window: Word, name: Word, to: Word) -> u32 {
    prop(window, prop_name(name, true), Some(Some(to))) as u32
}
pub extern "win64" fn remove_prop_a(window: Word, name: Word) -> Word {
    prop(window, prop_name(name, false), Some(None))
}
pub extern "win64" fn remove_prop_w(window: Word, name: Word) -> Word {
    prop(window, prop_name(name, true), Some(None))
}
pub extern "win64" fn set_window_region(window: Word, region: Word, redraw: u32) -> u32 {
    let shape = if region == 0 { None } else { gdi::region_copy(region) };
    if asked(window, |w| w.shape = shape).is_none() {
        return 0;
    }
    gdi::delete_object(region);
    if redraw != 0 {
        redraw_all(window);
    }
    1
}
pub extern "win64" fn get_window_region(window: Word, region: Word) -> u32 {
    match with(window, |w| w.shape.clone()).flatten() {
        Some(shape) => {
            let simple = shape.places.len() <= 1;
            gdi::set_region(region, shape);
            if simple { 2 } else { 3 }
        }
        None => 0,
    }
}

// What a window does of itself.

/// Where on the window a point of the screen is: HT*.
fn hit(window: Word, at: Point) -> Long {
    let place = place_of(window);
    let inside = (at.0 - place.left, at.1 - place.top);
    let Some((client, whole)) = with(window, |w| (w.client, w.whole())) else { return 0 };
    if client.holds(inside.0, inside.1) {
        return 1;
    }
    if !whole.holds(inside.0, inside.1) {
        return 0;
    }
    let Some(edges) = edges(window) else { return 0 };
    let on = |p: Option<Place>| p.is_some_and(|p| p.holds(inside.0, inside.1));
    if on(edges.menu) {
        5
    } else if on(edges.bars[0]) {
        6
    } else if on(edges.bars[1]) {
        7
    } else if on(edges.caption) {
        if edges.caption.is_some_and(|c| inside.0 >= c.right - CAPTION) { 20 } else { 2 }
    } else if with(window, |w| w.child() && w.style & (ws::THICKFRAME | ws::MAXIMIZE) == ws::THICKFRAME).unwrap_or(false) {
        // The corners are larger than the edge.
        const NEAR: i32 = 12;
        let side = |at: i32, end: i32| if at < NEAR { 1 } else if at >= end - NEAR { 2 } else { 0 };
        let straight = |at: i32, end: i32| if at < 8 { 1 } else if at >= end - 8 { 2 } else { 0 };
        let (x, y) = (straight(inside.0, whole.right), straight(inside.1, whole.bottom));
        let (x, y) = (if y != 0 { side(inside.0, whole.right) } else { x }, if x != 0 { side(inside.1, whole.bottom) } else { y });
        9 + x + 3 * y
    } else {
        18
    }
}
fn paint_edges(window: Word, dc: Word) {
    let Some(edges) = edges(window) else { return };
    let Some((style, ex, own, whole, drawn, menu, bars)) = with(window, |w| (w.style, w.ex, w.own(), w.whole(), w.drawn(), w.menu, w.scrolls)) else { return };
    let shade = |n: usize| gdi::SYSTEM[n];
    let ring = |place: Place, light: u32, dark: u32| {
        let brushes = [gdi::solid_brush(light), gdi::solid_brush(dark)];
        gdi::fill(dc, Place { bottom: place.top + 1, ..place }, brushes[0]);
        gdi::fill(dc, Place { right: place.left + 1, ..place }, brushes[0]);
        gdi::fill(dc, Place { top: place.bottom - 1, ..place }, brushes[1]);
        gdi::fill(dc, Place { left: place.right - 1, ..place }, brushes[1]);
        brushes.into_iter().for_each(|b| { gdi::delete_object(b); });
    };
    let mut place = if own { drawn } else { whole };
    if !own {
        if style & (ws::THICKFRAME | ws::DLGFRAME) != 0 {
            ring(place, shade(16), shade(16));
            ring(place.grown(-1, -1), shade(15), shade(15));
            ring(place.grown(-2, -2), shade(15), shade(15));
            place = place.grown(-3, -3);
        } else if style & ws::BORDER != 0 && ex & ws::EX_CLIENTEDGE == 0 {
            ring(place, shade(21), shade(21));
            place = place.grown(-1, -1);
        }
        if ex & ws::EX_STATICEDGE != 0 && ex & ws::EX_CLIENTEDGE == 0 {
            ring(place, shade(16), shade(20));
        }
    }
    if ex & ws::EX_CLIENTEDGE != 0 {
        ring(place, shade(16), shade(16));
        ring(place.grown(-1, -1), shade(5), shade(5));
    }
    if let Some(caption) = edges.caption {
        gdi::fill(dc, caption, gdi::system_brush(if message::active() == all().outermost(window) && mdi::is_front(window) { 2 } else { 3 }));
        let text = with(window, |w| w.text.clone()).unwrap_or_default();
        gdi::select_object(dc, gdi::GUI_FONT);
        gdi::set_back_mode(dc, 1);
        let mut inner = Place { left: caption.left + 6, right: caption.right - CAPTION, ..caption };
        user::draw_text(dc, &text, &mut inner, 0x20 | 4 | 0x8000 | 0x800);
        let cross = Place { left: caption.right - CAPTION, ..caption };
        user::draw_text(dc, &[0xd7], &mut cross.clone(), 0x20 | 4 | 1);
    }
    if let Some(place) = edges.menu {
        menu::draw_bar(window, dc, menu, place, None);
    }
    for (n, place) in edges.bars.iter().enumerate() {
        if let Some(place) = place {
            scroll::draw(dc, *place, n == 1, &bars[n], None);
        }
    }
    if let Some(corner) = edges.corner {
        gdi::fill(dc, corner, gdi::system_brush(15));
    }
}
/// WM_PRINT: a window drawn where the program says, as it is without anything
/// before it. The flags: only if it is seen 1, edges 2, inside 4, background 8,
/// windows in it 16.
fn print(window: Word, dc: Word, flags: Long) {
    let Some((client, children)) = with(window, |w| (w.client, w.children.clone())) else { return };
    if flags & 1 != 0 && is_visible(window) == 0 {
        return;
    }
    if flags & 2 != 0 {
        paint_edges(window, dc);
    }
    let kept = gdi::save_dc(dc);
    gdi::move_view_origin(dc, client.left, client.top, core::ptr::null_mut());
    gdi::clip_to(dc, 0, 0, client.width(), client.height());
    if flags & 8 != 0 {
        send(window, wm::ERASEBKGND, dc, 0);
    }
    if flags & 4 != 0 {
        send(window, wm::PRINTCLIENT, dc, flags);
    }
    if flags & 16 != 0 {
        // The first is before the others.
        for &child in children.iter().rev() {
            let Some(at) = with(child, |w| w.style & ws::VISIBLE != 0).filter(|seen| *seen).and_then(|_| with(child, |w| w.place)) else { continue };
            let kept = gdi::save_dc(dc);
            gdi::move_view_origin(dc, at.left, at.top, core::ptr::null_mut());
            gdi::clip_to(dc, 0, 0, at.width(), at.height());
            send(child, wm::PRINT, dc, flags);
            gdi::restore_dc(dc, kept);
        }
    }
    gdi::restore_dc(dc, kept);
}
/// `PrintWindow`: all of it, or only what is inside (1).
pub extern "win64" fn print_window(window: Word, dc: Word, flags: u32) -> u32 {
    let Some(client) = asked(window, |w| w.client) else { return 0 };
    let kept = gdi::save_dc(dc);
    if flags & 1 != 0 {
        gdi::move_view_origin(dc, -client.left, -client.top, core::ptr::null_mut());
        gdi::clip_to(dc, client.left, client.top, client.right, client.bottom);
    }
    send(window, wm::PRINT, dc, if flags & 1 != 0 { 4 | 8 | 16 } else { 2 | 4 | 8 | 16 });
    gdi::restore_dc(dc, kept);
    (kept != 0).into()
}
pub fn redraw_frame(window: Word) {
    if is_visible(window) != 0 {
        with(window, |w| w.frame = true);
    }
}
pub extern "win64" fn draw_menu_bar(window: Word) -> u32 {
    set_place(window, 0, 0, 0, 0, 0, NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | FRAMECHANGED);
    redraw_frame(window);
    1
}
pub extern "win64" fn get_menu(window: Word) -> Word {
    asked(window, |w| if w.child() { 0 } else { w.menu }).unwrap_or(0)
}
pub extern "win64" fn set_menu(window: Word, menu: Word) -> u32 {
    if asked(window, |w| w.menu = menu).is_none() {
        return 0;
    }
    draw_menu_bar(window)
}
/// The default brush of a control's parent.
fn control_colour(dc: Word, kind: u32) -> Long {
    let field = matches!(kind, wm::CTLCOLOREDIT | wm::CTLCOLORLISTBOX);
    gdi::set_text_colour(dc, gdi::SYSTEM[if field { 8 } else { 18 }]);
    gdi::set_back_colour(dc, gdi::SYSTEM[if field { 5 } else { 15 }]);
    gdi::system_brush(if field { 5 } else { 15 }) as Long
}
pub extern "win64" fn default_a(window: Word, what: u32, w: Word, l: Long) -> Long {
    message::call_as(Proc::own(default_w), false, window, what, w, l)
}
pub extern "win64" fn default_w(window: Word, what: u32, w: Word, l: Long) -> Long {
    match what {
        wm::NCCREATE => {
            let create = get(l as *const Create);
            let text = text::units(create.name as *const u16);
            with(window, |w| w.text = text);
            1
        }
        wm::NCCALCSIZE => {
            let at = l as *mut Place;
            let place = get(at);
            if let Some(client) = with(window, |w| w.usual_client(place)) {
                put(at, client);
            }
            0
        }
        wm::NCPAINT => {
            let dc = get_window_dc(window);
            paint_edges(window, dc);
            release(window, dc);
            0
        }
        wm::PRINT => {
            print(window, w, l);
            0
        }
        wm::NCACTIVATE => {
            redraw_frame(window);
            1
        }
        wm::NCHITTEST => hit(window, unpair(l)),
        wm::NCLBUTTONDOWN => {
            match w {
                5 => menu::track_bar(window, Some(unpair(l)), None),
                6 | 7 => scroll::track_window(window, w == 7, unpair(l)),
                20 => {
                    send(window, wm::SYSCOMMAND, 0xf060, l);
                }
                2 => message::drag(window, unpair(l)),
                10..=17 => message::stretch(window, unpair(l), w),
                _ => {}
            }
            0
        }
        wm::ERASEBKGND => {
            let class = with(window, |w| w.class).unwrap_or(0);
            let brush = all().classes[class].background;
            if brush == 0 {
                return 0;
            }
            let mut place = Place::default();
            gdi::clip_box(w, &mut place);
            gdi::fill(w, place, brush);
            1
        }
        wm::PAINT => {
            let mut paint = Paint::default();
            begin_paint(window, &mut paint);
            end_paint(window, &paint);
            0
        }
        wm::SETTEXT => {
            let text = text::units(l as *const u16);
            with(window, |w| w.text = text);
            text_changed(window);
            if with(window, |w| !w.own()).unwrap_or(false) {
                redraw_frame(window);
            }
            1
        }
        wm::GETTEXT => with(window, |v| message::give_text(&v.text, l as *mut u16, w as usize)).unwrap_or(0) as Long,
        wm::GETTEXTLENGTH => with(window, |w| w.text.len()).unwrap_or(0) as Long,
        wm::CLOSE => {
            destroy(window);
            0
        }
        wm::SYSCOMMAND => {
            match w & 0xfff0 {
                0xf060 => {
                    send(window, wm::CLOSE, 0, 0);
                }
                0xf030 => {
                    show_window_as(window, 3);
                }
                0xf120 => {
                    show_window_as(window, 9);
                }
                // SC_KEYMENU
                0xf100 => menu::track_bar(window, None, Some(l as u16)),
                _ => {}
            }
            0
        }
        wm::SETREDRAW => {
            with(window, |v| v.still = w == 0);
            0
        }
        wm::SHOWWINDOW | wm::ENABLE | wm::ACTIVATEAPP => 0,
        wm::ACTIVATE => {
            if w & 0xffff != 0 && w >> 16 == 0 && style(window) & (ws::CHILD | ws::DISABLED) == 0 {
                message::focus(window);
            }
            0
        }
        wm::MOUSEACTIVATE => {
            let parent = with(window, |w| if w.child() { w.parent } else { 0 }).unwrap_or(0);
            let above = if parent != 0 { send(parent, what, w, l) } else { 0 };
            if above != 0 { above } else { 1 }
        }
        wm::SETCURSOR => {
            let parent = with(window, |w| if w.child() { w.parent } else { 0 }).unwrap_or(0);
            if parent != 0 && send(parent, what, w, l) != 0 {
                return 1;
            }
            let class = with(window, |w| w.class).unwrap_or(0);
            let cursor = all().classes[class].cursor;
            if l & 0xffff == 1 && cursor != 0 {
                user::set_cursor(cursor);
            }
            0
        }
        wm::WINDOWPOSCHANGING => {
            let position = l as *mut Position;
            let mut p = get(position);
            // Not smaller or larger than the program wants it to be.
            if p.flags & NOSIZE == 0 && style(window) & (ws::THICKFRAME | ws::CHILD) == ws::THICKFRAME {
                let mut limits = limits();
                send(window, wm::GETMINMAXINFO, 0, limits.as_mut_ptr() as Long);
                p.width = p.width.min(limits[4].0).max(limits[3].0);
                p.height = p.height.min(limits[4].1).max(limits[3].1);
                put(position, p);
            }
            0
        }
        wm::WINDOWPOSCHANGED => {
            let p = get(l as *const Position);
            let Some((client, place, style)) = with(window, |w| (w.client, w.place, w.style)) else { return 0 };
            if p.flags & NOCLIENTMOVE == 0 {
                send(window, wm::MOVE, 0, pair(place.left + client.left, place.top + client.top));
            }
            if p.flags & NOCLIENTSIZE == 0 || style & ws::MAXIMIZE != 0 && p.flags & NOSIZE == 0 {
                send(window, wm::SIZE, if style & ws::MAXIMIZE != 0 { 2 } else { 0 }, pair(client.width(), client.height()));
            }
            0
        }
        wm::CTLCOLORMSGBOX..=wm::CTLCOLORSTATIC => control_colour(w, what),
        wm::KEYDOWN if w == 0x79 => {
            // F10
            message::menu_key(true);
            0
        }
        wm::SYSKEYDOWN => {
            match w {
                0x12 | 0x79 => message::menu_key(true),
                0x73 if l >> 29 & 1 != 0 => {
                    let outermost = all().outermost(window);
                    post(outermost, wm::SYSCOMMAND, 0xf060, 0);
                }
                _ => message::menu_key(false),
            }
            0
        }
        wm::SYSKEYUP | wm::KEYUP => {
            if matches!(w, 0x12 | 0x79) && message::take_menu_key() {
                let outermost = all().outermost(window);
                send(outermost, wm::SYSCOMMAND, 0xf100, 0);
            }
            0
        }
        wm::SYSCHAR => {
            message::menu_key(false);
            if w != 0x20 && w != 13 {
                let outermost = all().outermost(window);
                send(outermost, wm::SYSCOMMAND, 0xf100, w as Long);
            }
            0
        }
        wm::MOUSEWHEEL => {
            let parent = with(window, |w| if w.child() { w.parent } else { 0 }).unwrap_or(0);
            if parent != 0 { send(parent, what, w, l) } else { 0 }
        }
        wm::RBUTTONUP => {
            let at = client_to_screen(window, unpair(l));
            send(window, wm::CONTEXTMENU, window, pair(at.0, at.1));
            0
        }
        wm::CONTEXTMENU => {
            let parent = with(window, |w| if w.child() { w.parent } else { 0 }).unwrap_or(0);
            if parent != 0 {
                send(parent, what, w, l);
            }
            0
        }
        wm::SETICON => with(window, |v| mem::replace(&mut v.icons[usize::from(w & 1 != 0)], l as Word)).unwrap_or(0) as Long,
        wm::GETICON => with(window, |v| v.icons[usize::from(w & 1 != 0)]).unwrap_or(0) as Long,
        // DrawText's own height of items, for lists drawn by the program.
        _ => 0,
    }
}

/// What is told to the screen reader: every part that is seen, by what kind of
/// control it is.
pub fn describe() {
    static TOLD: Global<BTreeMap<Word, u64>> = Global::new(BTreeMap::new());
    use wolfos::access::{Access, CHECKED, DISABLED, Role};
    // A few times a second is soon enough to be told.
    static NEXT: Global<u64> = Global::new(0);
    let now = wolfos::ticks();
    if now < *NEXT.get() {
        return;
    }
    *NEXT.get() = now + 20;
    let focus = message::focused();
    let windows = all();
    for (&window, w) in windows.all.iter().filter(|(_, w)| w.shown.is_some()) {
        let by = windows.to_picture(window);
        let mut access = Access::new();
        let mut on = None;
        let mut sum = 0xcbf2_9ce4_8422_2325u64;
        let mut label = String::new();
        for part in windows.tree(window).into_iter().skip(1) {
            let p = &windows.all[&part];
            if windows.visible(part, false, false).is_empty() {
                continue;
            }
            let class = &windows.classes[p.class].name;
            let (role, checked, value) = if class == "#32768" { menu::role(p) } else { control::role(class, p) };
            let text: String = String::from_utf16_lossy(&p.text).replace('&', "");
            let Some(role) = role else { continue };
            let (x, y) = windows.corner(part);
            let place = (x + by.0, y + by.1, p.place.width(), p.place.height());
            // A field is known by the words before it.
            let name = if matches!(role, Role::Edit | Role::Password | Role::List) { label.clone() } else { text.clone() };
            let value = value.unwrap_or(if matches!(role, Role::Edit) { text.clone() } else { String::new() });
            if let Some(n) = access.add(role, &name, &value, place) {
                access.state(n, if checked { CHECKED } else { 0 } | if p.style & ws::DISABLED != 0 { DISABLED } else { 0 });
                if part == focus {
                    on = Some(n);
                }
            }
            if role == Role::Label {
                label = text;
            }
            for byte in name.bytes().chain(value.bytes()).chain([role as u8, checked.into(), (place.0 ^ place.1) as u8, u8::from(part == focus)]) {
                sum = (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3);
            }
        }
        let mut told = TOLD.get();
        if told.insert(window, sum) != Some(sum)
            && let Some(shown) = &w.shown
        {
            let _ = shown.window.describe(&mut access, on);
        }
    }
}
/// Until the program's function answers 0.
pub extern "win64" fn each_prop_w(window: Word, call: Word, with_: Long) -> i32 {
    let Some(props) = asked(window, |w| w.props.clone()).filter(|_| call != 0) else { return -1 };
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(Word, Word, Word, Long) -> i32 = unsafe { core::mem::transmute(call) };
    let mut last = -1;
    for (name, value) in props {
        let text: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let at = name.strip_prefix('#').and_then(|n| n.parse::<u16>().ok()).map_or(text.as_ptr() as Word, Word::from);
        last = call(window, at, value, with_);
        if last == 0 {
            break;
        }
    }
    last
}
/// Windows whose pixels say how much of what is behind shows: WolfOS' windows
/// are whole.
pub extern "win64" fn update_layered<const N: usize>(_: Unread<N>) -> u32 {
    crate::thread::set_error(crate::files::error::NOT_SUPPORTED);
    0
}
/// `GlobalAddAtom`: the number of a text for as long as the program runs, so
/// that a number once given never means another text.
pub extern "win64" fn new_atom_w(name: *const u16) -> u16 {
    if name as Word >> 16 == 0 { name as u16 } else { all().atom(&wide(name)) }
}
pub extern "win64" fn new_atom_a(name: *const u8) -> u16 {
    if name as Word >> 16 == 0 { name as u16 } else { all().atom(&text::narrow(name)) }
}
pub extern "win64" fn end_atom(_atom: u16) -> u16 {
    0
}
