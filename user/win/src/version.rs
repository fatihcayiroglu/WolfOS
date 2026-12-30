//! VERSION: what files say of their versions (ADR-0518).

use alloc::{string::String, vec, vec::Vec};

use crate::{Unread, Word};
use crate::files::{self, error};
use crate::raw::{bytes, get, maybe, room};
use crate::text::wide;
use crate::thread::set_error;
use wolfos_winpe::pe::{self, Image};
use wolfos_winpe::resource::{self, Name};
use wolfos_winpe::version;

/// ERROR_RESOURCE_TYPE_NOT_FOUND
const NONE: u32 = 1813;
fn record(path: &str) -> Result<Vec<u8>, u32> {
    let file = files::whole(&files::full(path)).ok_or(error::FILE_NOT_FOUND)?;
    let image = Image::parse(&file, crate::MACHINE).map_err(|_| NONE)?;
    let mut memory = vec![0; image.size];
    image.place(&file, &mut memory, image.base).map_err(|_| NONE)?;
    let (at, size) = image.directory(pe::RESOURCE).ok_or(NONE)?;
    let tree = memory.get(at..at.saturating_add(size)).ok_or(NONE)?;
    let kind = Name::Number(16);
    let name = resource::names(tree, &kind).into_iter().next().ok_or(NONE)?;
    let (at, size) = resource::find(tree, &kind, &name, 0x409).ok_or(NONE)?;
    memory.get(at..at.saturating_add(size)).map(Vec::from).ok_or(NONE)
}
fn size(path: &str, handle: *mut u32) -> u32 {
    maybe(handle, 0);
    match record(path) {
        Ok(all) => all.len() as u32,
        Err(why) => {
            set_error(why);
            0
        }
    }
}
fn read(path: &str, count: u32, to: *mut u8) -> u32 {
    match record(path) {
        Ok(all) => {
            let count = all.len().min(count as usize);
            room(to, count).copy_from_slice(&all[..count]);
            1
        }
        Err(why) => {
            set_error(why);
            0
        }
    }
}
pub extern "win64" fn size_w(path: *const u16, handle: *mut u32) -> u32 {
    size(&wide(path), handle)
}
pub extern "win64" fn size_ex_w(_flags: u32, path: *const u16, handle: *mut u32) -> u32 {
    size(&wide(path), handle)
}
pub extern "win64" fn read_w(path: *const u16, _handle: u32, count: u32, to: *mut u8) -> u32 {
    read(&wide(path), count, to)
}
pub extern "win64" fn read_ex_w(_flags: u32, path: *const u16, _handle: u32, count: u32, to: *mut u8) -> u32 {
    read(&wide(path), count, to)
}
pub extern "win64" fn query_w(from: *const u8, path: *const u16, to: *mut Word, length: *mut u32) -> u32 {
    let all = bytes(from, get(from.cast::<u16>()).into());
    let path: String = wide(path);
    let found = version::find(all, &path);
    maybe(length, found.map_or(0, |v| v.length as u32));
    match found {
        Some(value) => maybe(to, from as Word + value.at as Word),
        None => set_error(NONE),
    }
    found.is_some().into()
}
/// The record as programs without UTF-16 know it has other texts, which are
/// not made here: they are told that there is none.
pub extern "win64" fn size_a(_path: *const u8, handle: *mut u32) -> u32 {
    maybe(handle, 0);
    set_error(NONE);
    0
}
pub extern "win64" fn none_a<const N: usize>(_: Unread<N>) -> u32 {
    set_error(NONE);
    0
}

// UXTHEME: no themes are active, and programs draw as they do without them.

pub extern "win64" fn no_theme(_window: Word, _class: *const u16) -> Word {
    0
}
pub extern "win64" fn not_active<const N: usize>(_: Unread<N>) -> u32 {
    0
}
/// E_HANDLE: there is none to draw with.
pub extern "win64" fn no_such_theme<const N: usize>(_: Unread<N>) -> u32 {
    0x8007_0006
}
