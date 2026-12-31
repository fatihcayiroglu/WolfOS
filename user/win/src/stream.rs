//! A piece of memory read and written like a file: the one object of OLE32
//! that programs make without a class (IStream, ADR-0518).

use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::cell::Cell;

use crate::Word;
use crate::{files, memory};
use crate::raw::{bytes, get, maybe, put, room};

const NO_INTERFACE: u32 = 0x8000_4002;
const NO_MEMORY: u32 = 0x8007_000e;
const INVALID_POINTER: u32 = 0x8003_0009;
const INVALID_FUNCTION: u32 = 0x8003_0001;
/// S_FALSE: less than was asked for.
const LESS: u32 = 1;

/// The memory, shared by an object and its clones.
struct Memory {
    handle: Cell<Word>,
    length: Cell<u64>,
    frees: bool,
    /// The file it is the bytes of, if it may be written, and whether they are new.
    file: Option<String>,
    changed: Cell<bool>,
}
impl Drop for Memory {
    fn drop(&mut self) {
        // Nobody is left who could hear of a mistake; `Commit` tells it.
        let _ = self.save();
        if self.frees {
            memory::local_free(self.handle.get());
        }
    }
}
impl Memory {
    /// What is new goes into the file.
    fn save(&self) -> Result<(), u32> {
        let Some(file) = self.file.as_ref().filter(|_| self.changed.get()) else { return Ok(()) };
        files::replace(file, bytes(self.place(0), self.length.get() as usize))?;
        self.changed.set(false);
        Ok(())
    }
    /// Where a place in it is now.
    fn place(&self, at: u64) -> *mut u8 {
        (memory::local_lock(self.handle.get()) as *mut u8).wrapping_add(at as usize)
    }
    fn grow(&self, to: u64) -> bool {
        if to > usize::MAX as u64 {
            return false;
        }
        let length = to as Word;
        if length > memory::local_size(self.handle.get()) {
            // Moveable, zeros behind it
            let new = memory::local_realloc(self.handle.get(), length.next_multiple_of(4096), 0x42);
            if new == 0 {
                return false;
            }
            self.handle.set(new);
        }
        self.length.set(to);
        self.changed.set(true);
        true
    }
}
#[repr(C)]
struct Stream {
    table: *const Table,
    users: Cell<u32>,
    at: Cell<u64>,
    memory: Rc<Memory>,
}
type This = *const Stream;
#[repr(C)]
struct Table {
    query: extern "win64" fn(This, *const [u32; 4], *mut Word) -> u32,
    add: extern "win64" fn(This) -> u32,
    release: extern "win64" fn(This) -> u32,
    read: extern "win64" fn(This, *mut u8, u32, *mut u32) -> u32,
    write: extern "win64" fn(This, *const u8, u32, *mut u32) -> u32,
    seek: extern "win64" fn(This, i64, u32, *mut u64) -> u32,
    set_size: extern "win64" fn(This, u64) -> u32,
    copy_to: extern "win64" fn(This, Word, u64, *mut u64, *mut u64) -> u32,
    commit: extern "win64" fn(This, u32) -> u32,
    revert: extern "win64" fn(This) -> u32,
    lock: extern "win64" fn(This, u64, u64, u32) -> u32,
    unlock: extern "win64" fn(This, u64, u64, u32) -> u32,
    stat: extern "win64" fn(This, *mut Stat, u32) -> u32,
    clone: extern "win64" fn(This, *mut Word) -> u32,
}
static TABLE: Table = Table { query, add, release, read, write, seek, set_size, copy_to, commit, revert, lock, unlock: lock, stat, clone };

fn me<'a>(this: This) -> &'a Stream {
    // SAFETY: the program says that this is an object it got from here and
    // has not released.
    unsafe { &*this }
}
fn made(memory: Rc<Memory>, at: u64) -> Word {
    Box::into_raw(Box::new(Stream { table: &raw const TABLE, users: Cell::new(1), at: Cell::new(at), memory })) as Word
}
extern "win64" fn query(this: This, wanted: *const [u32; 4], to: *mut Word) -> u32 {
    // IUnknown, ISequentialStream and IStream
    let known = match get(wanted) {
        [0 | 0xc, 0, 0xc0, 0x4600_0000] => true,
        [0x0c73_3a30, 0x11ce_2a1c, 0xaa00_e5ad, 0x3d77_4400] => true,
        _ => false,
    };
    put(to, if known { this as Word } else { 0 });
    if known {
        add(this);
        return 0;
    }
    NO_INTERFACE
}
extern "win64" fn add(this: This) -> u32 {
    let users = &me(this).users;
    users.set(users.get() + 1);
    users.get()
}
extern "win64" fn release(this: This) -> u32 {
    let left = me(this).users.get() - 1;
    me(this).users.set(left);
    if left == 0 {
        // SAFETY: made by `made`, and this was its last user.
        drop(unsafe { Box::from_raw(this.cast_mut()) });
    }
    left
}
extern "win64" fn read(this: This, to: *mut u8, count: u32, done: *mut u32) -> u32 {
    let s = me(this);
    let left = s.memory.length.get().saturating_sub(s.at.get()).min(count.into());
    let from = s.memory.place(s.at.get());
    room(to, left as usize).copy_from_slice(bytes(from, left as usize));
    s.at.set(s.at.get() + left);
    maybe(done, left as u32);
    if left < count.into() { LESS } else { 0 }
}
extern "win64" fn write(this: This, from: *const u8, count: u32, done: *mut u32) -> u32 {
    let s = me(this);
    maybe(done, 0);
    let Some(end) = s.at.get().checked_add(count.into()) else { return INVALID_FUNCTION };
    if end > s.memory.length.get() && !s.memory.grow(end) {
        return NO_MEMORY;
    }
    s.memory.changed.set(true);
    let to = s.memory.place(s.at.get());
    room(to, count as usize).copy_from_slice(bytes(from, count as usize));
    s.at.set(end);
    maybe(done, count);
    0
}
/// From the beginning 0, from here 1, from the end 2.
extern "win64" fn seek(this: This, by: i64, from: u32, now: *mut u64) -> u32 {
    let s = me(this);
    let base = match from {
        0 => 0,
        1 => s.at.get(),
        2 => s.memory.length.get(),
        _ => return INVALID_FUNCTION,
    };
    let Some(to) = base.checked_add_signed(by) else { return INVALID_FUNCTION };
    s.at.set(to);
    maybe(now, to);
    0
}
extern "win64" fn set_size(this: This, to: u64) -> u32 {
    if me(this).memory.grow(to) { 0 } else { NO_MEMORY }
}
extern "win64" fn copy_to(this: This, other: Word, count: u64, were: *mut u64, are: *mut u64) -> u32 {
    if other == 0 {
        return INVALID_POINTER;
    }
    let s = me(this);
    let left = s.memory.length.get().saturating_sub(s.at.get()).min(count);
    let from = s.memory.place(s.at.get());
    // The other may be a clone of this, whose memory moves.
    let all: Vec<u8> = bytes(from, left as usize).to_vec();
    s.at.set(s.at.get() + left);
    maybe(were, left);
    let mut done = 0;
    let table: *const Table = get(other as *const *const Table);
    // SAFETY: the program says that this is an IStream, whose fifth function
    // is this one.
    let write = unsafe { (&raw const (*table).write).read() };
    let answer = write(other as This, all.as_ptr(), all.len() as u32, &raw mut done);
    maybe(are, done.into());
    answer
}
extern "win64" fn commit(this: This, _flags: u32) -> u32 {
    me(this).memory.save().map_or_else(as_answer, |()| 0)
}
fn as_answer(error: u32) -> u32 {
    0x8007_0000 | error
}
/// Nothing is held back that could be taken back.
extern "win64" fn revert(_this: This) -> u32 {
    0
}
extern "win64" fn lock(_this: This, _from: u64, _count: u64, _kind: u32) -> u32 {
    INVALID_FUNCTION
}
/// STATSTG
#[repr(C)]
#[derive(Clone, Copy)]
struct Stat {
    name: Word,
    /// A stream is 2.
    kind: Word,
    size: u64,
    times: [[u32; 2]; 3],
    mode: u32,
    locks: u32,
    class: [u32; 4],
    state: u32,
    reserved: u32,
}
as_large!(Stat: 72, 80);
extern "win64" fn stat(this: This, to: *mut Stat, _flags: u32) -> u32 {
    put(to, Stat { name: 0, kind: 2, size: me(this).memory.length.get(), times: [[0; 2]; 3], mode: 0, locks: 0, class: [0; 4], state: 0, reserved: 0 });
    0
}
extern "win64" fn clone(this: This, to: *mut Word) -> u32 {
    put(to, made(me(this).memory.clone(), me(this).at.get()));
    0
}

pub extern "win64" fn create(handle: Word, frees: u32, to: *mut Word) -> u32 {
    if to.is_null() {
        return INVALID_POINTER;
    }
    let own = if handle == 0 { memory::local_alloc(0x42, 0) } else { handle };
    if own == 0 {
        put(to, 0);
        return NO_MEMORY;
    }
    put(to, made(Rc::new(Memory { handle: Cell::new(own), length: Cell::new(memory::local_size(own).into()), frees: frees != 0, file: None, changed: Cell::new(false) }), 0));
    0
}
/// `SHCreateStreamOnFileEx`. How: read 0, write 1, both 2, and 0x1000 for a new one in
/// place of what is there.
pub extern "win64" fn of_file(name: *const u16, how: u32, _attributes: u32, makes: u32, _like: Word, to: *mut Word) -> u32 {
    put(to, 0);
    let path = files::full(&crate::text::wide(name));
    let (writes, is_new) = (how & 3 != 0, how & 0x1000 != 0);
    let is_there = files::exists(&path);
    if is_there && makes != 0 && !is_new {
        // ERROR_FILE_EXISTS
        return as_answer(80);
    }
    let all = if is_new || makes != 0 {
        if !writes {
            return as_answer(5);
        }
        if let Err(error) = files::replace(&path, &[]) {
            return as_answer(error);
        }
        Vec::new()
    } else {
        match files::whole(&path) {
            Some(all) => all,
            None => return as_answer(files::info(&path).err().unwrap_or(5)),
        }
    };
    let handle = memory::local_alloc(0x42, all.len() as Word);
    if handle == 0 {
        return NO_MEMORY;
    }
    let memory = Memory { handle: Cell::new(handle), length: Cell::new(all.len() as u64), frees: true, file: writes.then_some(path), changed: Cell::new(false) };
    room(memory.place(0), all.len()).copy_from_slice(&all);
    put(to, made(Rc::new(memory), 0));
    0
}
pub extern "win64" fn of_file_w(name: *const u16, how: u32, to: *mut Word) -> u32 {
    of_file(name, how, 0, 0, 0, to)
}
pub extern "win64" fn handle_of(stream: Word, to: *mut Word) -> u32 {
    if stream == 0 || get(stream as *const Word) != &raw const TABLE as Word {
        return 0x8007_0057;
    }
    put(to, me(stream as This).memory.handle.get());
    0
}
