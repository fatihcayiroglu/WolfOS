//! WolfOS desktop application "win" (WolfBridge, ADR-0515): runs a Windows
//! program for x86-64 processors.
//!
//!     win PROGRAM [WORDS]
//!
//! The program runs in this process, in Ring 3, with what this one may do and
//! nothing more: WolfOS has no Windows inside it. `wolfos_winpe` reads the
//! program's file, `load` places it and its libraries, and the functions of
//! Windows it calls are the ones in here, in Rust on WolfOS's own system calls.
#![no_std]

#[macro_use]
extern crate wolfos;
extern crate alloc;

use alloc::string::String;
use wolfos::Args;

/// A structure of Windows' is as many bytes as in its own headers, in programs for
/// x86 and in those for x86-64: one byte more and theirs would be damaged.
macro_rules! as_large {
    ($what:ty: $short:expr, $long:expr) => {
        const _: () = assert!(core::mem::size_of::<$what>() == $crate::either($long, $short));
    };
}

mod array;
mod ask;
mod boxes;
mod calls;
#[cfg_attr(target_pointer_width = "32", path = "short/catch.rs")]
mod catch;
mod com;
mod common;
mod console;
mod control;
mod crt;
mod crypt;
mod cxx;
mod devices;
mod dialog;
mod dsound;
mod dx;
mod edit;
mod extra;
mod facts;
#[cfg_attr(target_pointer_width = "32", path = "short/fault.rs")]
mod fault;
mod files;
mod fiber;
mod font;
mod gdi;
mod global;
mod io;
mod kernel;
mod library;
mod link;
mod load;
mod lock;
#[cfg_attr(target_pointer_width = "32", path = "short/machine.rs")]
mod machine;
mod math;
mod mdi;
mod memory;
mod menu;
mod message;
mod native;
mod nt;
mod object;
mod ole;
mod older;
mod pages;
mod part;
mod pool;
mod print;
mod process;
mod profile;
mod raw;
mod registry;
mod scroll;
mod sheet;
mod shell;
mod shlwapi;
mod sid;
mod sign;
mod socket;
mod snapshot;
mod sound;
mod stdio;
mod stream;
mod sync;
mod text;
mod things;
mod tree;
mod thread;
mod time;
mod user;
mod version;
mod wide;
mod wasapi;
mod window;
#[cfg(target_pointer_width = "32")]
#[path = "short/x86.rs"]
mod x86;

/// What Windows calls a word that holds an address: handles, messages' two
/// parameters and what a window answers.
#[cfg(target_pointer_width = "64")]
pub type Word = u64;
/// The same with a sign.
#[cfg(target_pointer_width = "64")]
pub type Long = i64;
#[cfg(target_pointer_width = "32")]
pub type Word = u32;
#[cfg(target_pointer_width = "32")]
pub type Long = i32;
/// How many bytes one takes.
pub const WORD: usize = size_of::<Word>();
/// How far something is in a structure of Windows' in programs for x86-64, and in
/// those for x86.
pub const fn either<T: Copy>(long: T, short: T) -> T {
    if WORD == 8 { long } else { short }
}
/// So many words of arguments that a function has and does not look at: in
/// programs for x86 it is the function that takes them off the stack.
#[repr(C)]
pub struct Unread<const N: usize>([Word; N]);
/// A 64-bit number out of the two words it is given in.
pub const fn joined(low: u32, high: u32) -> u64 {
    low as u64 | (high as u64) << 32
}
/// The processor the programs are made for.
pub const MACHINE: u16 = if WORD == 8 { wolfos_winpe::pe::X64 } else { wolfos_winpe::pe::X86 };

/// The program to run, from where its first thread takes it.
static PROGRAM: global::Global<Option<String>> = global::Global::new(None);

/// A word as Windows' programs take a command line apart.
fn quote(word: &str, line: &mut String) {
    if !word.is_empty() && !word.contains([' ', '\t', '"']) {
        *line += word;
        return;
    }
    line.push('"');
    let mut slashes = 0;
    for c in word.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                (0..=slashes).for_each(|_| line.push('\\'));
                slashes = 0;
            }
            _ => slashes = 0,
        }
        line.push(c);
    }
    (0..slashes).for_each(|_| line.push('\\'));
    line.push('"');
}

fn main(args: Args) -> i32 {
    let word = |n: usize| args.get(n).unwrap_or("");
    let program = if word(1) == "--child" {
        let (Ok(region), Ok(part)) = (word(2).parse(), word(3).parse()) else { return 2 };
        match process::begin_child(region, part) {
            Some(program) => program,
            None => {
                println!("win: nobody started this program");
                return 2;
            }
        }
    } else if args.len() < 2 {
        println!("usage: {} PROGRAM.exe [WORDS]   (programs are in data/win, which is C:)", either("win", "win32"));
        return 2;
    } else {
        // Only a name is one in `data/win`; a path is WolfOS's own.
        let given = word(1);
        let mut program = if given.contains(['/', '\\', ':']) { files::from_native(given) } else { alloc::format!("C:\\{given}") };
        program = files::full(&program);
        if !program.rsplit('\\').next().unwrap_or("").contains('.') {
            program += ".exe";
        }
        let mut command = String::new();
        quote(&program, &mut command);
        for n in 2..args.len() {
            command.push(' ');
            quote(word(n), &mut command);
        }
        process::begin(command);
        program
    };
    if !files::exists(&program) {
        println!("win: {}: there is no such program", program);
        return 1;
    }
    if word(1) != "--child" && process::runner(&program) == Some(either("win32", "win")) {
        return other(&args);
    }
    memory::begin();
    *PROGRAM.get() = Some(program);
    // The program's own size of stack is only known after it is loaded, for
    // which there is enough in this one.
    match thread::first(1 << 20, go) {
        Some(never) => match never {},
        None => {
            println!("win: there is not enough memory");
            1
        }
    }
}

/// Let the runner for programs of the other width do it, and end as it does.
fn other(args: &Args) -> i32 {
    let runner = either("win32", "win");
    let words: alloc::vec::Vec<&str> = (1..args.len()).filter_map(|n| args.get(n)).collect();
    let Ok(child) = wolfos::Child::start(runner, &words) else {
        println!("win: `{runner}` runs this program, but could not be started");
        return 1;
    };
    loop {
        match child.wait(1000) {
            Ok(Some(status)) => return status,
            Ok(None) => {}
            Err(_) => return 1,
        }
    }
}

extern "C" fn go(_: usize) -> ! {
    let program = PROGRAM.get().take().unwrap_or_default();
    match load::load_program(&program) {
        Ok(base) => load::run(base),
        Err(why) => {
            println!("win: {}", why);
            process::end(0xc000_007b)
        }
    }
}

entry!(main);
