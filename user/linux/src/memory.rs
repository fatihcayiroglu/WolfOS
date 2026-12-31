//! The program's memory: `space` on WolfOS's calls, and what is at the
//! addresses it gives.

use alloc::{boxed::Box, string::String, vec, vec::Vec};

use crate::{files::Body, linux::Linux, shared::Source};
use wolfos::sys;
use wolfos_linuxabi::{PAGE, errno::*, space::{Fault, Pages, READ, WRITE}};

pub struct Machine;

impl Machine {
    /// Pages `space` just made, to be written.
    pub fn just_made(&mut self, at: u64, count: u64) -> &mut [u8] {
        // SAFETY: they are there, and nobody else has them.
        unsafe { core::slice::from_raw_parts_mut(at as *mut u8, (count * PAGE) as usize) }
    }
}

/// WolfOS gives at most so many pages at once.
const MOST: u64 = 4096;

impl Pages for Machine {
    type Source = Source;

    fn map(&mut self, at: u64, count: u64) -> bool {
        let mut done = 0;
        while done < count {
            let part = (count - done).min(MOST);
            if wolfos::call(sys::MEM_MAP, part, 3, at + done * PAGE) < 0 {
                self.unmap(at, done);
                return false;
            }
            done += part;
        }
        true
    }
    fn unmap(&mut self, at: u64, count: u64) {
        if count != 0 && wolfos::call(sys::MEM_UNMAP, at, count, 0) < 0 {
            panic!("pages at {at:#x} did not go");
        }
    }
    fn protect(&mut self, at: u64, count: u64, prot: u8) {
        if wolfos::call(sys::MEM_PROTECT, at, count, prot.into()) < 0 {
            panic!("pages at {at:#x} could not be protected");
        }
    }
    fn fill(&mut self, source: &Source, offset: u64, at: u64, length: u64) -> bool {
        // SAFETY: `space` just made these pages, to write.
        let room = unsafe { core::slice::from_raw_parts_mut(at as *mut u8, length as usize) };
        match &*source.body {
            Body::Memory(memory) if source.shared => memory.map(offset, at, room),
            body => body.read_all(offset, room).is_ok(),
        }
    }
    fn take(&mut self, at: u64) -> Box<[u8]> {
        // SAFETY: a page that is there; every one can be read.
        unsafe { core::slice::from_raw_parts(at as *const u8, PAGE as usize) }.into()
    }
    fn give(&mut self, at: u64, bytes: &[u8]) {
        // SAFETY: a page that is there to write.
        unsafe { core::slice::from_raw_parts_mut(at as *mut u8, bytes.len()) }.copy_from_slice(bytes);
    }
}

/// The addresses programs are given: the windows WolfOS has for the programs that load others
/// (ADR-0574). Two are wide; the low one is for programs that can be nowhere else and for
/// `brk`. This one itself is between those two.
const WIDE: (u64, u64) = (1 << 40, 3 << 39);
const BEHIND: (u64, u64) = (1 << 30, 1 << 39);
pub const LOW: u64 = 4 << 20;
pub fn windows() -> Vec<(u64, u64)> {
    vec![WIDE, BEHIND, (LOW, LOW + (512 << 20))]
}
/// The highest place for what a program gives none: nobody can know it before.
pub fn high() -> u64 {
    WIDE.1 - u64::from_le_bytes(chance()) % ((WIDE.1 - WIDE.0) / 2 / PAGE) * PAGE
}
/// Bytes nobody can know before.
pub fn chance<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    if wolfos::random(&mut bytes).is_err() {
        // No source of them: these are only not the same each time, and no secret.
        for (part, turn) in bytes.chunks_mut(8).zip([0u32, 29].into_iter().cycle()) {
            // SAFETY: every x86-64 processor has it.
            let clock = unsafe { core::arch::x86_64::_rdtsc() };
            part.copy_from_slice(&clock.rotate_left(turn).wrapping_mul(0x9e37_79b9_7f4a_7c15).to_le_bytes()[..part.len()]);
        }
    }
    bytes
}

/// Plain numbers and records of them: any bytes are one.
pub trait Plain: Copy {}
impl Plain for u8 {}
impl Plain for u16 {}
impl Plain for u32 {}
impl Plain for i32 {}
impl Plain for u64 {}
impl Plain for i64 {}
impl<T: Plain, const N: usize> Plain for [T; N] {}

impl Linux {
    /// Have the program's memory there to be used so.
    pub fn touch(&mut self, at: u64, length: u64, want: u8) -> Result<(), u64> {
        self.space.touch(at, length, want).map_err(|(_, why)| match why {
            Fault::Full => {
                println!("{}: there is no memory left", crate::kind::name());
                ENOMEM
            }
            _ => EFAULT,
        })
    }
    /// Bytes of the program's, to be used up before it goes on.
    pub fn bytes(&mut self, at: u64, length: u64) -> Result<&'static [u8], u64> {
        self.touch(at, length, READ)?;
        if length == 0 {
            return Ok(&[]);
        }
        // SAFETY: the pages are there, and stay so while the program stands
        // still; nobody keeps this for longer.
        Ok(unsafe { core::slice::from_raw_parts(at as *const u8, length as usize) })
    }
    /// Pages that `space` says are there; every one can be read.
    pub fn bytes_there(&self, at: u64, length: u64) -> &[u8] {
        // SAFETY: as it says, and they stay while this is borrowed.
        unsafe { core::slice::from_raw_parts(at as *const u8, length as usize) }
    }
    /// The same to write into.
    pub fn room(&mut self, at: u64, length: u64) -> Result<&'static mut [u8], u64> {
        self.touch(at, length, WRITE)?;
        if length == 0 {
            return Ok(&mut []);
        }
        // SAFETY: as in `bytes`, and `touch` saw that it may be written.
        Ok(unsafe { core::slice::from_raw_parts_mut(at as *mut u8, length as usize) })
    }
    pub fn get<T: Plain>(&mut self, at: u64) -> Result<T, u64> {
        let from = self.bytes(at, size_of::<T>() as u64)?;
        // SAFETY: as many bytes as it has, and any are one.
        Ok(unsafe { from.as_ptr().cast::<T>().read_unaligned() })
    }
    pub fn put<T: Plain>(&mut self, at: u64, value: T) -> Result<(), u64> {
        let to = self.room(at, size_of::<T>() as u64)?;
        // SAFETY: as in `get`.
        unsafe { to.as_mut_ptr().cast::<T>().write_unaligned(value) };
        Ok(())
    }
    pub fn give(&mut self, at: u64, bytes: &[u8]) -> Result<(), u64> {
        self.room(at, bytes.len() as u64)?.copy_from_slice(bytes);
        Ok(())
    }
    /// The bytes up to a zero, `most` of them at most.
    pub fn string(&mut self, at: u64, most: usize) -> Result<Vec<u8>, u64> {
        let mut out = Vec::new();
        let mut at = at;
        loop {
            let part = self.bytes(at, PAGE - at % PAGE)?;
            let end = part.iter().position(|&b| b == 0);
            out.extend_from_slice(&part[..end.unwrap_or(part.len())]);
            if out.len() >= most {
                return Err(ENAMETOOLONG);
            }
            if end.is_some() {
                return Ok(out);
            }
            at += part.len() as u64;
        }
    }
    /// A path as the program wrote it. WolfOS's names are UTF-8.
    pub fn text(&mut self, at: u64) -> Result<String, u64> {
        String::from_utf8(self.string(at, wolfos_linuxabi::path::MOST)?).map_err(|_| ENOENT)
    }
}
