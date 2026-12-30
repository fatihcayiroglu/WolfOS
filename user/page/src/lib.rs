//! Pages of the web for WolfBrowser (ADR-0538), without the machine: bytes to
//! text, HTML to a tree, CSS to how its parts look, and those to where
//! everything is in a window of some width.
//!
//! Everything here comes from strangers. There is no unsafe code, no
//! recursion deeper than [`html::DEEPEST`], and what a page may hold is
//! bounded; what is over a bound is left out and [`html::Document::cut`] says
//! so. Scripts are never run.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod choose;
pub mod css;
pub mod data;
pub mod entities;
pub mod field;
pub mod form;
pub mod html;
pub mod layout;
pub mod style;
pub mod text;
