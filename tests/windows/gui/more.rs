//! The rest that `gui.exe` asks: settings, paths, versions, memory, the
//! common controls and the box that chooses a file.

use core::ffi::c_void;
use core::mem::{transmute, zeroed};
use core::ptr::{null, null_mut};

use crate::*;

#[cfg_attr(target_arch = "x86", link(name = "advapi32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "advapi32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn RegCreateKeyExW(key: usize, name: *const u16, zero: u32, class: usize, how: u32, rights: u32, security: usize, to: *mut usize, new: *mut u32) -> u32;
    fn RegSetValueExW(key: usize, name: *const u16, zero: u32, kind: u32, from: *const u8, size: u32) -> u32;
    fn RegQueryValueExW(key: usize, name: *const u16, zero: usize, kind: *mut u32, to: *mut u8, size: *mut u32) -> u32;
    fn RegEnumKeyExW(key: usize, n: u32, to: *mut u16, count: *mut u32, zero: usize, class: usize, class_count: usize, time: *mut u64) -> u32;
    fn RegDeleteKeyW(key: usize, name: *const u16) -> u32;
    fn RegCloseKey(key: usize) -> u32;
    fn OpenProcessToken(process: usize, rights: u32, to: *mut usize) -> i32;
    fn LookupPrivilegeValueW(system: *const u16, name: *const u16, to: *mut u64) -> i32;
    fn AdjustTokenPrivileges(token: usize, disable: i32, new: *const [u32; 4], room: u32, old: usize, needed: usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetLastError() -> u32;
    fn DeleteFileW(name: *const u16) -> i32;
    fn GetPrivateProfileIntW(part: *const u16, name: *const u16, other: i32, file: *const u16) -> u32;
    fn GetPrivateProfileStringW(part: *const u16, name: *const u16, other: *const u16, to: *mut u16, room: u32, file: *const u16) -> u32;
    fn WritePrivateProfileStringW(part: *const u16, name: *const u16, value: *const u16, file: *const u16) -> i32;
    fn ReadProcessMemory(process: usize, from: usize, to: *mut c_void, bytes: usize, done: *mut usize) -> i32;
    fn WriteProcessMemory(process: usize, to: usize, from: *const c_void, bytes: usize, done: *mut usize) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "shlwapi", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "shlwapi", kind = "raw-dylib"))]
unsafe extern "system" {
    fn PathCombineW(to: *mut u16, folder: *const u16, more: *const u16) -> *mut u16;
    fn PathFindExtensionW(path: *const u16) -> *const u16;
    fn PathMatchSpecW(path: *const u16, like: *const u16) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "version", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "version", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetFileVersionInfoSizeW(path: *const u16, zero: *mut u32) -> u32;
    fn GetFileVersionInfoW(path: *const u16, zero: u32, room: u32, to: *mut u8) -> i32;
    fn VerQueryValueW(from: *const u8, path: *const u16, to: *mut *const u8, length: *mut u32) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ole32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ole32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn CreateStreamOnHGlobal(memory: usize, frees: i32, to: *mut *const *const [usize; 14]) -> u32;
}
#[cfg_attr(target_arch = "x86", link(name = "comctl32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "comctl32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn InitCommonControlsEx(which: *const [u32; 2]) -> i32;
    fn SetWindowSubclass(window: Window, call: Under, id: usize, with: usize) -> i32;
    fn RemoveWindowSubclass(window: Window, call: Under, id: usize) -> i32;
    fn DefSubclassProc(window: Window, what: u32, w: usize, l: isize) -> isize;
    fn PropertySheetW(about: *const Sheet) -> isize;
}
#[cfg_attr(target_arch = "x86", link(name = "comdlg32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "comdlg32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn GetOpenFileNameW(with: *mut OpenFile) -> i32;
}
type Under = extern "system" fn(Window, u32, usize, isize, usize, usize) -> isize;

const CURRENT_USER: usize = 0x8000_0001;
const SELF: usize = usize::MAX;

/// Settings, paths, what a file says of itself, memory.
pub fn system() {
    unsafe {
        let (mut key, mut new) = (0, 0);
        let folder = wide("Software\\WolfBridge check\\Inner");
        same("a key", (RegCreateKeyExW(CURRENT_USER, folder.at(), 0, 0, 0, 0xf003f, 0, &mut key, &mut new), new), (0, 1));
        let value = 0x1234_5678u32.to_le_bytes();
        same("its value", RegSetValueExW(key, wide("Number").at(), 0, 4, value.as_ptr(), 4), 0);
        let (mut kind, mut size, mut back) = (0, 4, [0u8; 4]);
        same("it is kept", (RegQueryValueExW(key, wide("NUMBER").at(), 0, &mut kind, back.as_mut_ptr(), &mut size), kind, size, back), (0, 4, 4, value));
        size = 2;
        same("too little room", (RegQueryValueExW(key, wide("Number").at(), 0, null_mut(), back.as_mut_ptr(), &mut size), size), (234, 4));
        same("not there", RegQueryValueExW(key, wide("Other").at(), 0, null_mut(), null_mut(), null_mut()), 2);
        RegCloseKey(key);
        same("the same again", (RegCreateKeyExW(CURRENT_USER, wide("Software\\WolfBridge check").at(), 0, 0, 0, 0xf003f, 0, &mut key, &mut new), new), (0, 2));
        let (mut name, mut count) = (wide(""), 64);
        let first = RegEnumKeyExW(key, 0, name.0.as_mut_ptr(), &mut count, 0, 0, 0, null_mut());
        same("what is in it", (first, name.is("Inner"), count), (0, true, 5));
        same("no more", RegEnumKeyExW(key, 1, name.0.as_mut_ptr(), &mut count, 0, 0, 0, null_mut()), 259);
        same("gone", (RegDeleteKeyW(key, wide("Inner").at()), RegDeleteKeyW(key, wide("Inner").at())), (0, 2));
        RegCloseKey(key);
        RegDeleteKeyW(CURRENT_USER, wide("Software\\WolfBridge check").at());

        let file = wide("C:\\check.ini");
        check("a setting", WritePrivateProfileStringW(wide("One").at(), wide("Size").at(), wide("-17").at(), file.at()) != 0);
        check("another", WritePrivateProfileStringW(wide("Two").at(), wide("Name").at(), wide("\"Wolf \"").at(), file.at()) != 0);
        same("a number in a file", GetPrivateProfileIntW(wide("one").at(), wide("SIZE").at(), 5, file.at()) as i32, -17);
        same("one that is not there", GetPrivateProfileIntW(wide("Two").at(), wide("Size").at(), 5, file.at()), 5);
        let mut text = wide("");
        let count = GetPrivateProfileStringW(wide("Two").at(), wide("Name").at(), wide("").at(), text.0.as_mut_ptr(), 64, file.at());
        same("a text without its quotes", (count, text.is("Wolf ")), (5, true));
        check("the file", DeleteFileW(file.at()) != 0);

        let mut path = Path([0; 260]);
        PathCombineW(path.0.as_mut_ptr(), wide("C:\\one\\two").at(), wide("..\\three.txt").at());
        check("PathCombine", path.is("C:\\one\\three.txt"));
        same("PathFindExtension", PathFindExtensionW(path.0.as_ptr()).offset_from(path.0.as_ptr()), 12);
        same("PathMatchSpec", (PathMatchSpecW(path.0.as_ptr(), wide("*.c;*.TXT").at()), PathMatchSpecW(path.0.as_ptr(), wide("*.c").at())), (1, 0));

        let own = wide("gui.exe");
        let mut about = [0u8; 2048];
        let size = GetFileVersionInfoSizeW(own.at(), null_mut());
        check("it has a version", size != 0 && size <= 2048 && GetFileVersionInfoW(own.at(), 0, 2048, about.as_mut_ptr()) != 0);
        let (mut at, mut length) = (null(), 0);
        check("its numbers", VerQueryValueW(about.as_ptr(), wide("\\").at(), &mut at, &mut length) != 0);
        same("they are", (length, at.cast::<[u32; 4]>().read_unaligned()), (52, [0xfeef_04bd, 0x1_0000, 3 << 16 | 5, 7 << 16 | 9]));
        check("its text", VerQueryValueW(about.as_ptr(), wide("\\StringFileInfo\\040904b0\\ProductName").at(), &mut at, &mut length) != 0);
        same("which is", (length, core::slice::from_raw_parts(at.cast::<u16>(), 11) == &wide("WolfBridge").0[..11]), (11, true));

        let mut stream = null();
        same("a stream", CreateStreamOnHGlobal(0, 1, &mut stream), 0);
        let method = |n: usize| (**stream)[n];
        let write: extern "system" fn(*const c_void, *const u8, u32, *mut u32) -> u32 = transmute(method(4));
        let read: extern "system" fn(*const c_void, *mut u8, u32, *mut u32) -> u32 = transmute(method(3));
        let seek: extern "system" fn(*const c_void, i64, u32, *mut u64) -> u32 = transmute(method(5));
        let release: extern "system" fn(*const c_void) -> u32 = transmute(method(2));
        let (mut done, mut place, mut back) = (0, 0, [0u8; 8]);
        same("written", (write(stream.cast(), b"stream".as_ptr(), 6, &mut done), done), (0, 6));
        same("back two", (seek(stream.cast(), -2, 1, &mut place), place), (0, 4));
        same("less than asked", (read(stream.cast(), back.as_mut_ptr(), 8, &mut done), done, &back[..2]), (1, 2, &b"am"[..]));
        same("its last user", release(stream.cast()), 0);

        let (mut here, mut done) = (7u32, 0);
        let nine = 9u32;
        check("its own memory", WriteProcessMemory(SELF, &raw mut here as usize, (&raw const nine).cast(), 4, &mut done) != 0);
        same("is written", ((&raw const here).read_volatile(), done), (9, 4));
        same("none at 16", (ReadProcessMemory(SELF, 16, (&raw mut here).cast(), 4, &mut done), GetLastError(), done), (0, 299, 0));
        check("not a program's code", WriteProcessMemory(SELF, system as *const () as usize, (&raw const nine).cast(), 4, null_mut()) == 0);

        let (mut token, mut number) = (0, 0);
        check("its token", OpenProcessToken(SELF, 0x28, &mut token) != 0);
        same("a privilege", (LookupPrivilegeValueW(null(), wide("SeDebugPrivilege").at(), &mut number), number), (1, 20));
        same("is not given", (AdjustTokenPrivileges(token, 0, &[1, 20, 0, 2], 0, 0, 0), GetLastError()), (1, 1300));
    }
    say(format_args!("GUI system"));
}
struct Path([u16; 260]);
impl Path {
    fn is(&self, text: &str) -> bool {
        self.0.iter().copied().take_while(|&c| c != 0).eq(text.encode_utf16())
    }
}

#[repr(C)]
struct Item {
    mask: u32,
    n: i32,
    sub: i32,
    state: u32,
    states: u32,
    text: *const u16,
    room: i32,
    image: i32,
    with: isize,
    more: [usize; 5],
}
#[repr(C)]
struct Column {
    mask: u32,
    format: i32,
    width: i32,
    text: *const u16,
    more: [u32; 8],
}
#[repr(C)]
struct Branch {
    parent: usize,
    after: isize,
    mask: u32,
    item: usize,
    state: u32,
    states: u32,
    text: *const u16,
    room: i32,
    images: [i32; 2],
    children: i32,
    with: isize,
    more: [usize; 5],
}
#[repr(C)]
struct Tab {
    mask: u32,
    states: [u32; 2],
    text: *const u16,
    room: i32,
    image: i32,
    with: isize,
}
/// By the numbers the program gave its rows, the greatest first.
extern "system" fn falling(a: isize, b: isize, _with: isize) -> i32 {
    (b - a) as i32
}
extern "system" fn under(window: Window, what: u32, w: usize, l: isize, id: usize, with: usize) -> isize {
    if what == 0x8123 { (id * 100 + with) as isize + unsafe { DefSubclassProc(window, what, w, l) } } else { unsafe { DefSubclassProc(window, what, w, l) } }
}

/// Lists with columns, trees, tabs, sliders, spin buttons.
pub fn common() {
    unsafe {
        check("InitCommonControlsEx", InitCommonControlsEx(&[8, 0xff]) != 0);
        let parent = CreateWindowExW(0, wide("Tested").at(), wide("").at(), OVERLAPPED, 0, 0, 400, 300, 0, 0, module(), 0);
        let make = |class: &str, style: u32, id: usize| {
            let made = CreateWindowExW(0, wide(class).at(), wide("").at(), CHILD | style, 0, 0, 200, 100, parent, id, module(), 0);
            check(class, made != 0);
            made
        };
        // Report, one row chosen at a time.
        let list = make("SysListView32", 0x5, 1);
        for (n, title) in ["Name", "Size"].into_iter().enumerate() {
            let title = wide(title);
            let column = Column { mask: 6, format: 0, width: 80, text: title.at(), more: [0; 8] };
            same("a column", SendMessageW(list, 0x1061, n, &raw const column as isize), n as isize);
        }
        let mut text = wide("");
        let item = |n: i32, sub: i32, text: *const u16, with: isize| Item { mask: 5, n, sub, state: 0, states: 0, text, room: 64, image: 0, with, more: [0; 5] };
        for (n, name) in ["one", "three", "two"].into_iter().enumerate() {
            let name = wide(name);
            same("a row", SendMessageW(list, 0x104d, 0, &raw const *&item(n as i32, 0, name.at(), [1, 3, 2][n]) as isize), n as isize);
        }
        let big = wide("big");
        SendMessageW(list, 0x1074, 1, &raw const *&item(1, 1, big.at(), 0) as isize);
        check("sorted", SendMessageW(list, 0x1030, 0, falling as *const () as isize) != 0);
        let mut names = [[false; 2]; 3];
        for (n, (name, size)) in [("three", "big"), ("two", ""), ("one", "")].into_iter().enumerate() {
            for (sub, wanted) in [name, size].into_iter().enumerate() {
                SendMessageW(list, 0x1073, n, &raw const *&item(n as i32, sub as i32, text.0.as_mut_ptr(), 0) as isize);
                names[n][sub] = text.is(wanted);
            }
        }
        same("the greatest first", names, [[true; 2]; 3]);
        let chosen = Item { state: 3, states: 3, ..item(0, 0, null(), 0) };
        SendMessageW(list, 0x102b, 1, &raw const chosen as isize);
        same("the chosen row", SendMessageW(list, 0x100c, usize::MAX, 2), 1);
        SetFocus(list);
        SendMessageW(list, KEYDOWN, 0x28, 0);
        same("an arrow", (SendMessageW(list, 0x100c, usize::MAX, 2), SendMessageW(list, 0x1032, 0, 0)), (2, 1));
        same("a row less", (SendMessageW(list, 0x1008, 0, 0), SendMessageW(list, 0x1004, 0, 0)), (1, 2));

        // With buttons, lines, and lines at the root.
        let tree = make("SysTreeView32", 0x7, 2);
        let add = |parent: usize, after: isize, name: &str| {
            let name = wide(name);
            let branch = Branch { parent, after, mask: 1, item: 0, state: 0, states: 0, text: name.at(), room: 0, images: [0; 2], children: 0, with: 0, more: [0; 5] };
            SendMessageW(tree, 0x1132, 0, &raw const branch as isize) as usize
        };
        let next = |how: usize, item: usize| SendMessageW(tree, 0x110a, how, item as isize) as usize;
        let root = add(0, -0xfffe, "root");
        let (pear, apple) = (add(root, -0xfffd, "pear"), add(root, -0xfffd, "apple"));
        same("in order", (next(4, root), next(1, apple), next(3, pear), next(1, pear)), (apple, pear, root, 0));
        same("closed", (SendMessageW(tree, 0x1127, root, 0x20) & 0x20, SendMessageW(tree, 0x1105, 0, 0)), (0, 3));
        SendMessageW(tree, 0x110b, 9, root as isize);
        SetFocus(tree);
        SendMessageW(tree, KEYDOWN, 0x27, 0);
        same("a key opens it", SendMessageW(tree, 0x1127, root, 0x20) & 0x20, 0x20);
        SendMessageW(tree, KEYDOWN, 0x28, 0);
        same("and goes in", next(9, 0), apple);
        SendMessageW(tree, KEYDOWN, 0x25, 0);
        same("and out", next(9, 0), root);
        same("all of it", (SendMessageW(tree, 0x1101, 0, root as isize), SendMessageW(tree, 0x1105, 0, 0), next(0, 0)), (1, 0, 0));

        let tabs = make("SysTabControl32", 0, 3);
        for (n, name) in ["First", "Second"].into_iter().enumerate() {
            let name = wide(name);
            let tab = Tab { mask: 1, states: [0; 2], text: name.at(), room: 0, image: -1, with: 0 };
            same("a tab", SendMessageW(tabs, 0x133e, n, &raw const tab as isize), n as isize);
        }
        same("the other", (SendMessageW(tabs, 0x130b, 0, 0), SendMessageW(tabs, 0x130c, 1, 0), SendMessageW(tabs, 0x130b, 0, 0)), (0, 0, 1));
        let mut place = Rect { left: 0, top: 0, right: 200, bottom: 100 };
        SendMessageW(tabs, 0x1328, 0, &raw mut place as isize);
        check("room for a page", place.left > 0 && place.top > 12 && place.right < 200 && place.bottom < 100 && place.top < 40);
        check("pages lie above it", GetWindowLongPtrW(tabs, -16) & 0x400_0000 != 0);

        let slider = make("msctls_trackbar32", 0, 4);
        SendMessageW(slider, 0x406, 1, 50 << 16 | 10);
        SendMessageW(slider, 0x405, 1, 99);
        same("a slider ends", SendMessageW(slider, 0x400, 0, 0), 50);
        SendMessageW(slider, 0x415, 0, 15);
        SendMessageW(slider, KEYDOWN, 0x21, 0);
        same("a page back", SendMessageW(slider, 0x400, 0, 0), 35);

        let field = make("EDIT", 0, 5);
        let spin = make("msctls_updown32", 2, 6);
        SendMessageW(spin, 0x469, field, 0);
        SendMessageW(spin, 0x46f, 0, 100);
        SendMessageW(spin, 0x471, 0, 42);
        same("a number beside its arrows", (text_of(field).is("42"), SendMessageW(spin, 0x472, 0, 0)), (true, 42));
        SetWindowTextW(field, wide("57").at());
        same("written by hand", SendMessageW(spin, 0x472, 0, 0), 57);

        check("under it", SetWindowSubclass(field, under, 3, 7) != 0 && SetWindowSubclass(field, under, 4, 1) != 0);
        same("both asked", SendMessageW(field, 0x8123, 0, 0), 708);
        check("one less", RemoveWindowSubclass(field, under, 4) != 0);
        same("one asked", SendMessageW(field, 0x8123, 0, 0), 307);
        DestroyWindow(parent);
    }
    say(format_args!("GUI common"));
}

/// COMBOBOXEXITEMW
#[repr(C)]
struct Entry {
    mask: u32,
    n: isize,
    text: *const u16,
    room: i32,
    images: [i32; 3],
    indent: i32,
    with: isize,
}
/// PROPSHEETPAGEW
#[repr(C)]
struct Page {
    size: u32,
    flags: u32,
    module: usize,
    template: *const Template,
    icon: usize,
    title: *const u16,
    call: extern "system" fn(Window, u32, usize, isize) -> isize,
    with: isize,
    callback: usize,
    uses: usize,
}
/// PROPSHEETHEADERW
#[repr(C)]
struct Sheet {
    size: u32,
    flags: u32,
    owner: Window,
    module: usize,
    icon: usize,
    title: *const u16,
    count: u32,
    first: usize,
    pages: *const Page,
    callback: usize,
}
/// DLGTEMPLATE without a menu, a class of its own, a title and controls.
#[repr(C, align(4))]
struct Template {
    style: u32,
    ex: u32,
    count: u16,
    place: [i16; 4],
    names: [u16; 3],
}
/// What pages were told, in order: a page's number and its letter.
static HEARD: Mutable<([u8; 32], usize)> = Mutable(core::cell::UnsafeCell::new(([0; 32], 0)));
struct Mutable<T>(core::cell::UnsafeCell<T>);
// SAFETY: only the one thread has windows here.
unsafe impl<T> Sync for Mutable<T> {}
extern "system" fn page(window: Window, what: u32, _w: usize, l: isize) -> isize {
    let hear = |letter: u8, page: u8| unsafe {
        let (all, count) = &mut *HEARD.0.get();
        if let Some(to) = all.get_mut(*count..*count + 2) {
            to.copy_from_slice(&[page, letter]);
            *count += 2;
        }
    };
    unsafe {
        let sheet = GetParent(window);
        match what {
            // WM_INITDIALOG: the page's own record; WM_NOTIFY: NMHDR
            0x110 => {
                let with = (*(l as *const Page)).with;
                SetWindowLongPtrW(window, -21, with);
                hear(b'i', with as u8);
                if with as u8 == b'1' {
                    // PSM_CHANGED, SETCURSEL, PRESSBUTTON with "OK"
                    for (what, w) in [(0x468, window), (0x465, 1), (0x471, 3)] {
                        PostMessageW(sheet, what, w, 0);
                    }
                }
                1
            }
            0x4e => {
                let letter = match *((l as *const usize).add(2).cast::<i32>()) {
                    -200 => b's',
                    -201 => b'k',
                    -202 => b'a',
                    -203 => b'r',
                    _ => return 0,
                };
                hear(letter, GetWindowLongPtrW(window, -21) as u8);
                1
            }
            _ => 0,
        }
    }
}
/// Lists with pictures, and sheets of pages (ADR-0573).
pub fn sheets() {
    unsafe {
        let parent = CreateWindowExW(0, wide("Tested").at(), wide("").at(), OVERLAPPED, 0, 0, 400, 300, 0, 0, module(), 0);
        // CBS_DROPDOWN
        let boxed = CreateWindowExW(0, wide("ComboBoxEx32").at(), wide("").at(), CHILD | 2, 0, 0, 200, 200, parent, 7, module(), 0);
        check("ComboBoxEx32", boxed != 0);
        let entry = |mask: u32, n: isize, text: *const u16, with: isize| Entry { mask, n, text, room: 64, images: [5, 6, 0], indent: 2, with };
        for (n, name) in ["one", "two"].into_iter().enumerate() {
            let name = wide(name);
            same("an entry", SendMessageW(boxed, 0x40b, 0, &raw const *&entry(0x37, -1, name.at(), n as isize + 10) as isize), n as isize);
        }
        SendMessageW(boxed, 0x14e, 1, 0);
        same("the chosen one", (text_of(boxed).is("two"), SendMessageW(boxed, 0x147, 0, 0), SendMessageW(boxed, 0x150, 1, 0)), (true, 1, 11));
        let mut text = wide("");
        let mut back = Entry { images: [0; 3], indent: 0, ..entry(0x37, 0, text.0.as_mut_ptr(), 0) };
        same("asked for", (SendMessageW(boxed, 0x40d, 0, &raw mut back as isize), text.is("one"), back.images, back.indent, back.with), (1, true, [5, 6, 0], 2, 10));
        let own = wide("another");
        SendMessageW(boxed, 0x40c, 0, &raw const *&entry(1, -1, own.at(), 0) as isize);
        let field = SendMessageW(boxed, 0x407, 0, 0) as usize;
        check("what the field says", field != 0 && text_of(field).is("another") && SendMessageW(boxed, 0x40a, 0, 0) == 0);
        SendMessageW(field, KEYDOWN, 0x26, 0);
        check("a key goes through the list", text_of(field).is("one") && SendMessageW(boxed, 0x146, 0, 0) == 2);
        ShowWindow(boxed, 0);
        let tabs = CreateWindowExW(0, wide("SysTabControl32").at(), wide("").at(), CHILD, 10, 20, 40, 40, parent, 8, module(), 0);
        let picture = Canvas::new();
        // WM_PRINT, its edges and what is inside
        DefWindowProcW(tabs, 0x317, picture.dc, 6);
        same("drawn elsewhere", (picture.at(20, 30), picture.at(39, 39), picture.at(40, 39)), (0xf9f9f9, 0xdcdcdc, 0));
        same("PrintWindow", (PrintWindow(parent, picture.dc, 1), picture.at(30, 50), picture.at(49, 59)), (1, 0xf9f9f9, 0xdcdcdc));
        drop(picture);
        DestroyWindow(parent);

        let template = Template { style: CHILD, ex: 0, count: 0, place: [0, 0, 120, 60], names: [0; 3] };
        let titles = [wide("First"), wide("Second")];
        // PSP_DLGINDIRECT, PSP_USETITLE
        let one = |n: usize| Page { size: size_of::<Page>() as u32, flags: 9, module: module(), template: &template, icon: 0, title: titles[n].at(), call: page, with: b'1' as isize + n as isize, callback: 0, uses: 0 };
        let pages = [one(0), one(1)];
        let title = wide("Sheet");
        // PSH_PROPSHEETPAGE
        let sheet = Sheet { size: size_of::<Sheet>() as u32, flags: 8, owner: 0, module: module(), icon: 0, title: title.at(), count: 2, first: 0, pages: pages.as_ptr(), callback: 0 };
        same("a sheet that was saved", PropertySheetW(&sheet), 1);
        let (heard, count) = &*HEARD.0.get();
        same("its pages in order", core::str::from_utf8(&heard[..*count]).unwrap_or("?"), "1i1s1k2i2s2k1a2a");
    }
    say(format_args!("GUI sheets"));
}

/// OPENFILENAMEW
#[repr(C)]
struct OpenFile {
    size: u32,
    owner: Window,
    instance: usize,
    filter: *const u16,
    custom: usize,
    custom_room: u32,
    filter_n: u32,
    file: *mut u16,
    room: u32,
    title: usize,
    title_room: u32,
    folder: usize,
    heading: *const u16,
    flags: u32,
    name_at: u16,
    extension_at: u16,
    extension: usize,
    more: [usize; 6],
}
/// The person chooses a file that is there.
pub fn choose(window: Window) {
    let (heading, mut path) = (wide("Choose one"), Path([0; 260]));
    let filter = wide("Programs\0*.exe\0All\0*.*\0");
    // FILEMUSTEXIST, EXPLORER
    let mut with = OpenFile { size: if cfg!(target_arch = "x86") { 88 } else { 152 }, owner: window, filter: filter.at(), filter_n: 1, file: path.0.as_mut_ptr(), room: 260, heading: heading.at(), flags: 0x8_1000, ..unsafe { zeroed() } };
    let answer = unsafe { GetOpenFileNameW(&mut with) };
    let mut line = [0u8; 64];
    let length = path.0.iter().take_while(|&&c| c != 0).zip(&mut line).map(|(&c, to)| *to = c as u8).count();
    say(format_args!("GUI file={answer} {} name at {}", core::str::from_utf8(&line[..length]).unwrap_or("?"), with.name_at));
}
