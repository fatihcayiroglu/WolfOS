//! WolfBridge without the machine (ADR-0515): what can be decided about Windows
//! programs from bytes and numbers alone, so that it is tested on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod format;
pub mod pe;
pub mod scan;
pub mod unwind;
