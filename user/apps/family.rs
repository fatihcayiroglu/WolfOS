//! WolfOS desktop application "family" (ADR-0439), in Rust: starts other
//! programs, waits for them and ends one.
//!
//!     family [apps/NAME.elf]
//!
//! It exits 0, or with the step that went wrong.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::{Child, wait_any};

const ENOENT: u64 = 2;
const ECHILD: u64 = 10;
const EAGAIN: u64 = 11;
const EACCES: u64 = 13;

fn main(args: wolfos::Args) -> i32 {
    // One that ends well, with an argument, and one the CPU stops.
    let Ok(reader) = Child::start("reader", &["docs/readme.txt"]) else { return 1 };
    if reader.wait(1000) != Ok(Some(0)) || reader.wait(0) != Err(ECHILD) {
        return 2;
    }
    let Ok(fault) = Child::start("fault", &[]) else { return 3 };
    if wait_any(1000) != Ok(Some((fault, -1))) {
        return 4;
    }
    // One that never ends by itself, and is not this one's to end twice.
    let Ok(spin) = Child::start("spin", &[]) else { return 5 };
    if spin.wait(10) != Ok(None) || spin.end().is_err() || spin.wait(1000) != Ok(Some(-9)) || spin.end() != Err(ECHILD) {
        return 6;
    }
    // Only programs the user could start by name, and only so many.
    if Child::start("nothing", &[]) != Err(ENOENT) || Child::start("apps/nothing.elf", &[]) != Err(ENOENT)
        || Child::start("data/family/note.elf", &[]) != Err(EACCES)
    {
        return 7;
    }
    let mut started = 0;
    while let Ok(child) = Child::start("count", &[]) {
        started += 1;
        if started > 4 || child.end().is_err() {
            return 8;
        }
    }
    if started != 4 || Child::start("count", &[]) != Err(EAGAIN) {
        return 9;
    }
    for _ in 0..started {
        if !matches!(wait_any(1000), Ok(Some((_, -9)))) {
            return 10;
        }
    }
    // An installed one, if it was named.
    if let Some(path) = args.get(1) {
        let Ok(child) = Child::start(path, &[]) else { return 11 };
        if child.wait(1000) != Ok(Some(0)) {
            return 12;
        }
    }
    println!("family: ok");
    0
}

entry!(main);
