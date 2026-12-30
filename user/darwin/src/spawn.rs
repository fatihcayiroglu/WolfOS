//! `posix_spawn`: another program beside this one, with what is to be done with
//! its files and signals first.

use alloc::{boxed::Box, vec::Vec};
use core::ptr::{null, null_mut};

use crate::{
    file, process,
    raw::{get, maybe, put, text},
    signal,
    sys::{self, sys},
};
use wolfos_macho::abi::errno;

type Words = *const *const u8;

/// What the program says it with holds the address of one of these.
#[derive(Clone, Default)]
pub struct Attributes {
    flags: u16,
    group: i32,
    mask: u32,
    defaults: u32,
}
#[derive(Clone)]
enum Action {
    Close(i32),
    Same(i32, i32),
    Open(i32, Vec<u8>, u32, u32),
    Folder(Vec<u8>),
}
const OWN_GROUP: u16 = 2;
const DEFAULTS: u16 = 4;
const MASK: u16 = 8;
/// In the place of this program; with only the files that were named.
const INSTEAD: u16 = 0x40;
const ONLY_NAMED: u16 = 0x4000;
const KNOWN: u16 = 1 | OWN_GROUP | DEFAULTS | MASK | INSTEAD | ONLY_NAMED;

fn of<'a, T>(at: *const *mut T) -> Option<&'a mut T> {
    if at.is_null() {
        return None;
    }
    // SAFETY: `init` put it there, and `destroy` was not called yet.
    unsafe { get(at).as_mut() }
}
fn init<T>(at: *mut *mut T, value: T) -> i32 {
    put(at, Box::into_raw(Box::new(value)));
    0
}
fn destroy<T>(at: *mut *mut T) -> i32 {
    let had = get(at);
    if had.is_null() {
        return errno::EINVAL;
    }
    put(at, null_mut());
    // SAFETY: `init` made it, and nobody has it any more.
    drop(unsafe { Box::from_raw(had) });
    0
}
fn change<T>(at: *const *mut T, with: impl FnOnce(&mut T)) -> i32 {
    of(at).map(with).map_or(errno::EINVAL, |()| 0)
}

type Set = *mut *mut Attributes;
pub extern "C" fn attributes_init(at: Set) -> i32 {
    init(at, Attributes::default())
}
pub extern "C" fn attributes_destroy(at: Set) -> i32 {
    destroy(at)
}
pub extern "C" fn attributes_setflags(at: Set, flags: u16) -> i32 {
    if flags & !KNOWN != 0 {
        return errno::EINVAL;
    }
    change(at, |a| a.flags = flags)
}
pub extern "C" fn attributes_getflags(at: Set, to: *mut u16) -> i32 {
    change(at, |a| put(to, a.flags))
}
pub extern "C" fn attributes_setgroup(at: Set, group: i32) -> i32 {
    change(at, |a| a.group = group)
}
pub extern "C" fn attributes_setmask(at: Set, set: *const u32) -> i32 {
    change(at, |a| a.mask = get(set))
}
pub extern "C" fn attributes_setdefaults(at: Set, set: *const u32) -> i32 {
    change(at, |a| a.defaults = get(set))
}

pub struct Actions(Vec<Action>);
type List = *mut *mut Actions;
pub extern "C" fn actions_init(at: List) -> i32 {
    init(at, Actions(Vec::new()))
}
pub extern "C" fn actions_destroy(at: List) -> i32 {
    destroy(at)
}
pub extern "C" fn add_close(at: List, file: i32) -> i32 {
    change(at, |a| a.0.push(Action::Close(file)))
}
pub extern "C" fn add_dup2(at: List, file: i32, to: i32) -> i32 {
    if file < 0 || to < 0 {
        return errno::EBADF;
    }
    change(at, |a| a.0.push(Action::Same(file, to)))
}
pub extern "C" fn add_open(at: List, file: i32, path: *const u8, flags: u32, mode: u32) -> i32 {
    change(at, |a| a.0.push(Action::Open(file, [text(path), b"\0"].concat(), flags, mode)))
}
pub extern "C" fn add_chdir(at: List, path: *const u8) -> i32 {
    change(at, |a| a.0.push(Action::Folder([text(path), b"\0"].concat())))
}

/// In the copy: all that is to be done before the other program, and that.
fn turn(name: &[u8], on_path: bool, list: &[Action], how: &Attributes, words: Words, around: Words) -> i32 {
    let has = |flag| how.flags & flag != 0;
    let done = (|| {
        if has(OWN_GROUP) {
            sys!(109, 0, how.group)?;
        }
        if has(MASK) {
            signal::change_mask(3, &how.mask, null_mut())?;
        }
        if has(DEFAULTS) {
            for number in (1..32).filter(|n| how.defaults & 1 << (n - 1) != 0 && !matches!(n, 9 | 17)) {
                signal::signal(number, 0);
            }
        }
        if has(ONLY_NAMED) {
            // All are shut in the other program; what is said below opens some.
            for file in 0..256 {
                let _ = sys!(72, file, 2, 1);
            }
        }
        for one in list {
            match one {
                Action::Close(file) => sys!(3, *file)?,
                // One that is there already is to stay open.
                Action::Same(file, to) if file == to => sys!(72, *file, 2, 0)?,
                Action::Same(file, to) => sys!(33, *file, *to)?,
                Action::Open(to, path, flags, mode) => {
                    let file = file::open(path.as_ptr(), *flags, *mode);
                    if file < 0 {
                        return Err(crate::thread::me().errno.get());
                    }
                    if file != *to {
                        sys!(33, file, *to)?;
                        sys!(3, file)?;
                    }
                    0
                }
                Action::Folder(path) => sys!(80, path.as_ptr())?,
            };
        }
        Ok(())
    })();
    if let Err(errno) = done {
        return errno;
    }
    if on_path {
        return process::become_path(name, words, around);
    }
    let path = [name, b"\0"].concat();
    sys!(59, path.as_ptr(), words, around).err().unwrap_or(0)
}

fn spawn(to: *mut i32, name: *const u8, on_path: bool, list: *const *mut Actions, how: *const *mut Attributes, words: Words, around: Words) -> i32 {
    let list = of(list).map(|a| a.0.clone()).unwrap_or_default();
    let how = of(how).cloned().unwrap_or_default();
    let around = if around.is_null() { process::around() } else { around };
    if how.flags & INSTEAD != 0 {
        return turn(text(name), on_path, &list, &how, words, around);
    }
    // The copy says here why it could not; it is shut when it could.
    let mut both = [0i32; 2];
    if let Err(errno) = sys!(293, both.as_mut_ptr(), 0x8_0000) {
        return errno;
    }
    // Not where one of its files is to be.
    let said = sys!(72, both[1], 1030, 64).unwrap_or(both[1] as u64);
    let child = process::copy();
    if child == Ok(0) {
        let why = turn(text(name), on_path, &list, &how, words, around);
        let _ = sys::write(said as i32, &why.to_ne_bytes());
        sys::leave(127);
    }
    let _ = sys!(3, both[1]);
    if said != both[1] as u64 {
        let _ = sys!(3, said);
    }
    let mut why = [0u8; 4];
    let answer = child.err().unwrap_or_else(|| loop {
        match sys!(0, both[0], why.as_mut_ptr(), 4) {
            Err(errno::EINTR) => {}
            Ok(4) => break i32::from_ne_bytes(why),
            _ => break 0,
        }
    });
    let _ = sys!(3, both[0]);
    if let Ok(child) = child {
        if answer == 0 {
            maybe(to, child);
        } else {
            let _ = sys!(61, child, 0, 0, 0);
        }
    }
    answer
}
pub extern "C" fn posix_spawn(to: *mut i32, path: *const u8, list: *const *mut Actions, how: *const *mut Attributes, words: Words, around: Words) -> i32 {
    spawn(to, path, false, list, how, words, around)
}
pub extern "C" fn posix_spawnp(to: *mut i32, name: *const u8, list: *const *mut Actions, how: *const *mut Attributes, words: Words, around: Words) -> i32 {
    spawn(to, name, true, list, how, words, around)
}
/// A line for the shell: how it ended.
pub extern "C" fn system(line: *const u8) -> i32 {
    if line.is_null() {
        return i32::from(file::access(c"/bin/sh".as_ptr().cast(), 1) == 0);
    }
    let words = [c"sh".as_ptr().cast(), c"-c".as_ptr().cast(), line, null()];
    let mut child = 0;
    let why = spawn(&mut child, c"/bin/sh".as_ptr().cast(), false, null(), null(), words.as_ptr(), null());
    if why != 0 {
        return 127 << 8;
    }
    let mut status = 0;
    if process::waitpid(child, &mut status, 0) < 0 { -1 } else { status as i32 }
}
