//! What is in a folder.

use alloc::{boxed::Box, string::String, vec::Vec};
use core::ptr::{null, null_mut};

use crate::{
    lock::Shared,
    raw::{self, put},
    sys::{fail, sys, told},
};

/// `struct dirent`: the file's number, where it is in the list, how long this
/// is, how long its name, what it is, the name.
#[repr(C)]
pub struct Entry {
    number: u64,
    at: u64,
    length: u16,
    name_length: u16,
    kind: u8,
    name: [u8; 1024],
}

/// `DIR`
pub struct Folder(Shared<State>);
struct State {
    file: i32,
    /// What Linux last told of it, and how far that was given on.
    told: Vec<u8>,
    at: usize,
    count: u64,
    entry: Entry,
}

fn folder<'a>(at: *const Folder) -> &'a Folder {
    // SAFETY: the program has it from `opendir`, and has not closed it.
    unsafe { &*at }
}

pub extern "C" fn opendir(path: *const u8) -> *const Folder {
    // A folder, not for a program that takes this one's place.
    match sys!(2, path, 0x9_0000) {
        Ok(file) => of_file(file as i32),
        Err(errno) => {
            fail(errno);
            null()
        }
    }
}
pub extern "C" fn fdopendir(file: i32) -> *const Folder {
    let mut about = [0u32; 36];
    match sys!(5, file, about.as_mut_ptr()) {
        Ok(_) if about[6] & 0o17_0000 == 0o4_0000 => of_file(file),
        Ok(_) => {
            fail(20);
            null()
        }
        Err(errno) => {
            fail(errno);
            null()
        }
    }
}
fn of_file(file: i32) -> *const Folder {
    let entry = Entry { number: 0, at: 0, length: 0, name_length: 0, kind: 0, name: [0; 1024] };
    Box::into_raw(Box::new(Folder(Shared::new(State { file, told: Vec::new(), at: 0, count: 0, entry }))))
}

impl State {
    fn next(&mut self) -> Result<bool, i32> {
        if self.at >= self.told.len() {
            self.told.resize(8192, 0);
            self.at = 0;
            let count = sys!(217, self.file, self.told.as_mut_ptr(), 8192);
            self.told.truncate(count.unwrap_or(0) as usize);
            if count? == 0 {
                return Ok(false);
            }
        }
        // Its number, a place, its length, what it is, its name.
        let one = &self.told[self.at..];
        let length = usize::from(u16::from_le_bytes([one[16], one[17]]));
        let name = &one[19..length];
        let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
        self.count += 1;
        let entry = &mut self.entry;
        entry.number = raw::get(one.as_ptr().cast());
        entry.at = self.count;
        entry.kind = one[18];
        entry.name[..name.len()].copy_from_slice(name);
        entry.name[name.len()] = 0;
        entry.name_length = name.len() as u16;
        entry.length = (21 + name.len() + 1).next_multiple_of(4) as u16;
        self.at += length;
        Ok(true)
    }
}
pub extern "C" fn readdir(at: *const Folder) -> *const Entry {
    let mut state = folder(at).0.take();
    match state.next() {
        Ok(true) => &raw const state.entry,
        Ok(false) => null(),
        Err(errno) => {
            fail(errno);
            null()
        }
    }
}
pub extern "C" fn readdir_r(at: *const Folder, to: *mut u8, found: *mut *mut u8) -> i32 {
    let mut state = folder(at).0.take();
    match state.next() {
        Ok(more) => {
            if more {
                let length = usize::from(state.entry.length);
                raw::room(to, length).copy_from_slice(raw::bytes((&raw const state.entry).cast(), length));
            }
            put(found, if more { to } else { null_mut() });
            0
        }
        Err(errno) => {
            put(found, null_mut());
            errno
        }
    }
}
pub extern "C" fn rewinddir(at: *const Folder) {
    let mut state = folder(at).0.take();
    let _ = sys!(8, state.file, 0, 0);
    state.told.clear();
    (state.at, state.count) = (0, 0);
}
pub extern "C" fn dirfd(at: *const Folder) -> i32 {
    folder(at).0.take().file
}
pub extern "C" fn closedir(at: *mut Folder) -> i32 {
    let file = dirfd(at);
    // SAFETY: it was made by `of_file`, and the program is done with it.
    drop(unsafe { Box::from_raw(at) });
    told(sys!(3, file)) as i32
}
/// All that is in a folder but itself and what it is in, and what of it are
/// folders.
pub fn names(path: &str) -> Option<Vec<(String, bool)>> {
    let path: Vec<u8> = path.bytes().chain([0]).collect();
    let at = opendir(path.as_ptr());
    if at.is_null() {
        return None;
    }
    let mut all = Vec::new();
    {
        let mut state = folder(at).0.take();
        while state.next() == Ok(true) {
            let entry = &state.entry;
            let name = String::from_utf8_lossy(&entry.name[..entry.name_length.into()]).into_owned();
            if name != "." && name != ".." {
                all.push((name, entry.kind == 4));
            }
        }
    }
    closedir(at.cast_mut());
    Some(all)
}
