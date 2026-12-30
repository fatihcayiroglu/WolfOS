//! Windows of programs for macOS, without the machine (ADR-0560): shapes and
//! paths, painting, where views go by their constraints, lines of a text, and
//! the map of keys a Wayland server sends.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod path;
pub mod places;
pub mod shape;
pub mod keys;
pub mod paint;
pub mod solve;
pub mod text;
