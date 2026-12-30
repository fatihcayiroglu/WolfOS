//! What starts a program for macOS (WolfDarwin, ADR-0544) and is its
//! `libSystem`: the functions Apple's own library has under the same names,
//! written anew over Linux' system calls, which `mac` answers.
//!
//! It is a program for Linux in the program's own process, with no more rights
//! than that. `mac` starts it with the words for the program, and the program's
//! path where Linux tells the path of what it started.
#![no_std]

extern crate alloc;

mod block;
mod classes;
mod cxx;
mod cxxlib;
mod cxxshare;
mod dispatch;
mod file;
mod folder;
#[path = "../../win/src/font.rs"]
mod font;
mod fonts;
mod found;
mod global;
mod graph;
mod kit;
mod lines;
mod load;
mod lookup;
mod lock;
mod math;
mod memory;
mod names;
mod objc;
mod options;
mod person;
mod process;
mod queue;
mod raw;
mod signal;
mod socket;
mod spawn;
mod stdio;
mod stream;
mod string;
mod sys;
mod system;
mod terminal;
mod thread;
mod time;
mod unwind;
mod way;

/// Where Linux starts a program: all it is told is on its stack.
#[unsafe(naked)]
#[unsafe(no_mangle)]
extern "C" fn _start() -> ! {
    core::arch::naked_asm!("xor ebp, ebp", "mov rdi, rsp", "and rsp, -16", "call {begin}", "ud2", begin = sym load::begin)
}

/// Say what is wrong, and end.
fn stop(text: &str) -> ! {
    say(text);
    sys::leave(126)
}
fn say(text: &str) {
    let line = alloc::format!("mac: {text}\n");
    let _ = sys::write(2, line.as_bytes());
}

#[panic_handler]
fn panic(why: &core::panic::PanicInfo<'_>) -> ! {
    let _ = sys::write(2, b"mac: a mistake in WolfDarwin itself");
    if let Some(at) = why.location() {
        let line = alloc::format!(" ({}:{})", at.file(), at.line());
        let _ = sys::write(2, line.as_bytes());
    }
    let _ = sys::write(2, b"\n");
    sys::leave(126)
}
