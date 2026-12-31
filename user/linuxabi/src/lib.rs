//! WolfLinux without the machine (ADR-0541): what can be decided about Linux
//! programs from bytes and numbers alone, so that it is tested on the host.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod elf;
pub mod errno;
pub mod family;
pub mod install;
pub mod libraries;
pub mod menu;
pub mod names;
pub mod net;
pub mod notes;
pub mod package;
pub mod path;
pub mod proc;
pub mod record;
pub mod rpm;
pub mod signal;
pub mod space;
pub mod start;
pub mod tty;
pub mod unpack;
pub mod wayland;

/// The page of the processor, and of Linux on it.
pub const PAGE: u64 = 4096;

pub(crate) fn up(at: u64) -> Option<u64> {
    Some(at.checked_add(PAGE - 1)? & !(PAGE - 1))
}
