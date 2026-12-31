//! WolfBridge without the machine (ADR-0515): what can be decided about Windows
//! programs from bytes and numbers alone, so that it is tested on the host.
#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod keys;
pub mod cxx;
pub mod dates;
pub mod dib;
pub mod digest;
pub mod draw;
pub mod dress;
pub mod format;
pub mod glyph;
pub mod ini;
pub mod listing;
pub mod pages;
pub mod path;
pub mod pe;
pub mod registry;
pub mod resource;
pub mod scan;
pub mod sound;
pub mod unwind;
pub mod version;
pub mod words;
