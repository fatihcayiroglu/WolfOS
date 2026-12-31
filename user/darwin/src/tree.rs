//! `fts`: a walk through folders and all that is in them (ADR-0583).

use alloc::{boxed::Box, vec::Vec};
use core::ptr::null_mut;

use crate::{
    file, folder,
    raw::{get, put, text},
    sys::fail,
};
use wolfos_macho::abi::{STAT, errno};

/// Links are followed; the given ones are; nothing needs to be told of files; also `.`
/// and `..`; no other volume.
const LOGICAL: i32 = 2;
const GIVEN: i32 = 1;
const PLAIN: i32 = 8;
const DOTS: i32 = 0x20;
const ONE_VOLUME: i32 = 0x40;
/// What one is: a folder before and after what is in it, one that is inside itself,
/// one that can't be read, `.`, a file, nobody knows, not looked at, a link and one to nothing.
mod kind {
    pub const BEFORE: u16 = 1;
    pub const LOOP: u16 = 2;
    pub const OTHER: u16 = 3;
    pub const SHUT: u16 = 4;
    pub const DOT: u16 = 5;
    pub const AFTER: u16 = 6;
    pub const FILE: u16 = 8;
    pub const UNKNOWN: u16 = 10;
    pub const PLAIN: u16 = 11;
    pub const LINK: u16 = 12;
    pub const LOST: u16 = 13;
}
/// What a program says is to be done with one next.
const AGAIN: u16 = 1;
const FOLLOW: u16 = 2;
const SKIP: u16 = 4;
const NOTHING: u16 = 3;

/// `FTSENT`, with its name and what is told of its file behind it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Entry {
    around: *mut Entry,
    parent: *mut Entry,
    next: *mut Entry,
    number: i64,
    pointer: *mut u8,
    by: *const u8,
    path: *const u8,
    errno: i32,
    file: i32,
    path_length: u16,
    name_length: u16,
    inode: u64,
    device: i32,
    links: u16,
    level: i16,
    what: u16,
    flags: u16,
    wanted: u16,
    told: *mut [u8; STAT],
    /// The first letter of the name; the rest is behind it.
    name: [u8; 1],
}
const NAME: usize = core::mem::offset_of!(Entry, name);

/// `FTS`: only this library looks into it.
pub struct Walk {
    how: i32,
    order: Option<extern "C" fn(*const *const Entry, *const *const Entry) -> i32>,
    /// All that were given on and not left yet, and what comes next, the next one last.
    rows: Vec<Vec<*mut Entry>>,
    last: *mut Entry,
    /// What `fts_children` told, for when the folder is gone into.
    children: Option<Vec<*mut Entry>>,
    root: *mut Entry,
}

fn layout(name: usize) -> core::alloc::Layout {
    // SAFETY: names and paths are short, and the size of an entry is a multiple of 8.
    unsafe { core::alloc::Layout::from_size_align_unchecked((NAME + name + 1).next_multiple_of(8), 8) }
}
fn free(entry: *mut Entry) {
    if entry.is_null() {
        return;
    }
    // SAFETY: `new` made all of it, and the walk is done with it.
    unsafe {
        drop(Box::from_raw((*entry).told));
        drop(Box::from_raw(core::ptr::slice_from_raw_parts_mut((*entry).path.cast_mut(), usize::from((*entry).path_length) + 1)));
        alloc::alloc::dealloc(entry.cast(), layout((*entry).name_length.into()));
    }
}
impl Walk {
    fn new(&self, parent: *mut Entry, path: &[u8], name: &[u8], follow: bool) -> *mut Entry {
        let level = if parent.is_null() { -1 } else { get(parent).level + 1 };
        let whole: Box<[u8]> = [path, b"\0"].concat().into();
        let told = Box::into_raw(Box::new([0u8; STAT]));
        // SAFETY: as `layout` says; zeros are a good entry until it is filled.
        let entry = unsafe { alloc::alloc::alloc_zeroed(layout(name.len())) }.cast::<Entry>();
        if entry.is_null() {
            crate::stop("there is not enough memory");
        }
        let path_at = Box::into_raw(whole).cast::<u8>();
        put(entry, Entry {
            around: null_mut(), parent, next: null_mut(), number: 0, pointer: null_mut(), by: path_at, path: path_at, errno: 0, file: -1, path_length: path.len() as u16,
            name_length: name.len() as u16, inode: 0, device: 0, links: 0, level, what: 0, flags: 0, wanted: NOTHING, told, name: [0],
        });
        for (n, &byte) in name.iter().chain(b"\0").enumerate() {
            put(entry.cast::<u8>().wrapping_add(NAME + n), byte);
        }
        if level >= 0 {
            self.look(entry, follow);
        }
        entry
    }
    /// What it is.
    fn look(&self, entry: *mut Entry, follow: bool) {
        // SAFETY: it is this walk's, and nobody looks at it meanwhile.
        let it = unsafe { &mut *entry };
        let follows = follow || self.how & LOGICAL != 0;
        let found = if follows { file::stat(it.path, it.told) } else { file::lstat(it.path, it.told) };
        if found != 0 {
            it.errno = crate::thread::me().errno.get();
            it.what = if follows && file::lstat(it.path, it.told) == 0 { kind::LOST } else { kind::UNKNOWN };
            if it.what == kind::LOST {
                it.errno = 0;
            }
            return;
        }
        let about = get(it.told);
        let two = |at: usize| u16::from_le_bytes([about[at], about[at + 1]]);
        it.device = i32::from(two(0)) | i32::from(two(2)) << 16;
        it.links = two(6);
        it.inode = (0..4).fold(0, |all, n| all | u64::from(two(8 + n * 2)) << (16 * n));
        it.what = match two(4) & 0xf000 {
            0x4000 => {
                let name = text(entry.cast::<u8>().wrapping_add(NAME));
                if it.level > 0 && matches!(name, b"." | b"..") {
                    kind::DOT
                } else {
                    let mut above = it.parent;
                    while !above.is_null() && get(above).level >= 0 && (get(above).inode, get(above).device) != (it.inode, it.device) {
                        above = get(above).parent;
                    }
                    if above.is_null() || get(above).level < 0 {
                        kind::BEFORE
                    } else {
                        it.around = above;
                        kind::LOOP
                    }
                }
            }
            0x8000 => kind::FILE,
            0xa000 => kind::LINK,
            _ => kind::OTHER,
        };
    }
    fn sorted(&self, mut all: Vec<*mut Entry>) -> Vec<*mut Entry> {
        if let Some(order) = self.order {
            all.sort_by(|a, b| order((&raw const *a).cast(), (&raw const *b).cast()).cmp(&0));
        }
        for n in 0..all.len() {
            let next = all.get(n + 1).copied().unwrap_or(null_mut());
            // SAFETY: as in `look`.
            unsafe { (*all[n]).next = next };
        }
        all.reverse();
        all
    }
    /// What is in a folder; none if it can't be read.
    fn inside(&self, of: *mut Entry) -> Option<Vec<*mut Entry>> {
        let it = get(of);
        let open = folder::opendir(it.path);
        if open.is_null() {
            return None;
        }
        let path = text(it.path);
        let mut all = Vec::new();
        loop {
            let found = folder::readdir(open);
            if found.is_null() {
                break;
            }
            let name = folder::name_of(found);
            if matches!(name, b"." | b"..") && self.how & DOTS == 0 {
                continue;
            }
            let whole = [path, if path.ends_with(b"/") { &b""[..] } else { b"/" }, name].concat();
            let new = self.new(of, &whole, name, false);
            if self.how & (PLAIN | LOGICAL) == PLAIN && !matches!(get(new).what, kind::BEFORE | kind::LOOP | kind::DOT) {
                // SAFETY: as in `look`.
                unsafe { (*new).what = kind::PLAIN };
            }
            all.push(new);
        }
        folder::closedir(open.cast_mut());
        Some(self.sorted(all))
    }
    fn next(&mut self) -> *mut Entry {
        let last = self.last;
        if !last.is_null() {
            // SAFETY: as in `look`.
            let it = unsafe { &mut *last };
            let wanted = core::mem::replace(&mut it.wanted, NOTHING);
            match wanted {
                AGAIN => {
                    self.look(last, false);
                    return last;
                }
                FOLLOW if matches!(it.what, kind::LINK | kind::LOST) => {
                    self.look(last, true);
                    return last;
                }
                _ => {}
            }
            if it.what == kind::BEFORE {
                let other = self.how & ONE_VOLUME != 0 && it.level > 0 && self.rows[0].last().is_some_and(|&first| get(first).device != it.device);
                let children = self.children.take();
                let inside = if wanted == SKIP || other {
                    children.into_iter().flatten().for_each(free);
                    Some(Vec::new())
                } else {
                    children.or_else(|| self.inside(last))
                };
                let Some(inside) = inside else {
                    (it.what, it.errno) = (kind::SHUT, crate::thread::me().errno.get());
                    return last;
                };
                self.rows.push(inside);
            } else if let Some(row) = self.rows.last_mut() {
                row.pop();
                free(last);
            }
        }
        self.last = match self.rows.last().and_then(|row| row.last()) {
            Some(&next) => next,
            None => {
                self.rows.pop();
                match self.rows.last().and_then(|row| row.last()) {
                    // All in it was told: it comes once more itself.
                    Some(&folder) => {
                        // SAFETY: as in `look`.
                        unsafe { (*folder).what = kind::AFTER };
                        folder
                    }
                    None => null_mut(),
                }
            }
        };
        self.last
    }
}
impl Drop for Walk {
    fn drop(&mut self) {
        self.rows.drain(..).flatten().chain(self.children.take().into_iter().flatten()).for_each(free);
        free(self.root);
    }
}

fn walk<'a>(at: *mut Walk) -> &'a mut Walk {
    // SAFETY: the program has it from `fts_open`, for one thread, and has not closed it.
    unsafe { &mut *at }
}
type Order = Option<extern "C" fn(*const *const Entry, *const *const Entry) -> i32>;
pub extern "C" fn fts_open(paths: *const *const u8, how: i32, order: Order) -> *mut Walk {
    if how & !0xff != 0 || how & (LOGICAL | 0x10) == 0 {
        fail(errno::EINVAL);
        return null_mut();
    }
    let mut walk = Walk { how, order, rows: Vec::new(), last: null_mut(), children: None, root: null_mut() };
    walk.root = walk.new(null_mut(), b"", b"", false);
    let mut first = Vec::new();
    let mut paths = paths;
    while !get(paths).is_null() {
        let path = text(get(paths));
        let name = path.rsplit(|&byte| byte == b'/').find(|part| !part.is_empty()).unwrap_or(path);
        first.push(walk.new(walk.root, path, name, how & GIVEN != 0));
        paths = paths.wrapping_add(1);
    }
    let first = walk.sorted(first);
    walk.rows.push(first);
    Box::into_raw(Box::new(walk))
}
/// None at the end, with `errno` 0.
pub extern "C" fn fts_read(at: *mut Walk) -> *mut Entry {
    let next = if walk(at).rows.is_empty() { null_mut() } else { walk(at).next() };
    if next.is_null() {
        fail(0);
    }
    next
}
pub extern "C" fn fts_children(at: *mut Walk, _: i32) -> *mut Entry {
    let walk = walk(at);
    if walk.last.is_null() {
        return walk.rows.first().and_then(|row| row.last()).copied().unwrap_or(null_mut());
    }
    if get(walk.last).what != kind::BEFORE {
        fail(0);
        return null_mut();
    }
    if walk.children.is_none() {
        walk.children = walk.inside(walk.last);
    }
    match &walk.children {
        Some(all) => all.last().copied().unwrap_or_else(|| {
            fail(0);
            null_mut()
        }),
        None => null_mut(),
    }
}
pub extern "C" fn fts_set(_: *mut Walk, entry: *mut Entry, wanted: i32) -> i32 {
    if entry.is_null() || !matches!(wanted, 0 | 1 | 2 | 4) {
        fail(errno::EINVAL);
        return 1;
    }
    // SAFETY: it is one that the program was given, and which was not left yet.
    unsafe { (*entry).wanted = wanted as u16 };
    0
}
pub extern "C" fn fts_close(at: *mut Walk) -> i32 {
    // SAFETY: the program is done with it.
    drop(unsafe { Box::from_raw(at) });
    0
}
