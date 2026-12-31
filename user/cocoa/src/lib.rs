//! Windows of programs for macOS, without the machine (ADR-0560): shapes and
//! paths, painting, where views go by their constraints, lines of a text, and
//! the map of keys a Wayland server sends.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod edit;
pub mod keys;
pub mod letters;
pub mod lines;
pub mod look;
pub mod paint;
pub mod path;
pub mod picture;
pub mod places;
pub mod reading;
pub mod shape;
pub mod solve;
pub mod wire;
