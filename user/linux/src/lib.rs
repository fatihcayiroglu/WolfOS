//! WolfOS desktop application "linux" (WolfLinux, ADR-0541): runs a Linux
//! program for x86-64 processors.
//!
//!     linux [--missing] PROGRAM [WORDS]
//!     mac [--missing] PROGRAM [WORDS]
//!
//! The program runs in this process, in Ring 3, with what this one may do and
//! nothing more. The processor doesn't know Linux' `syscall` here and faults;
//! the kernel hands that to this program (`trap`), which answers as Linux
//! would, in Rust on WolfOS's own system calls (`calls`). `--missing` says at
//! the end what was asked for and is not there. `mac` is the same program with
//! what starts programs for macOS in it (`kind`).
#![no_std]

#[macro_use]
extern crate wolfos;
extern crate alloc;

use alloc::{string::String, vec::Vec};
use wolfos::Args;

mod calls;
mod desk;
mod event;
mod family;
mod files;
mod folder;
mod global;
mod kind;
mod linux;
mod load;
mod memory;
mod open;
mod pipe;
mod process;
mod shared;
mod signals;
mod socket;
mod terminal;
mod thread;
mod time;
mod told;
mod trap;

use linux::{LINUX, Linux};

/// What a program finds around it when the terminal starts it.
const SURROUNDINGS: [&str; 9] = ["PATH=/bin:/usr/bin", "HOME=/home", "PWD=/", "USER=wolf", "LANG=C.UTF-8", "TERM=linux", "TMPDIR=/tmp", "XDG_RUNTIME_DIR=/tmp", "WAYLAND_DISPLAY=wayland-0"];

fn main(args: Args) -> i32 {
    let mut words: Vec<String> = (1..args.len()).filter_map(|n| args.get(n)).map(String::from).collect();
    // Started by one of the same kind, as a copy of it.
    if let [first, region, at] = &words[..]
        && first == "--copy"
    {
        let copied = match (region.parse(), at.parse()) {
            (Ok(region), Ok(at)) => Linux::copied(region, at),
            _ => return 2,
        };
        let Ok(linux) = copied else { return 1 };
        *LINUX.get() = Some(linux);
        trap::begin(true)
    }
    let missing = words.first().is_some_and(|w| w == "--missing");
    if missing {
        words.remove(0);
    }
    let Some(given) = words.first().cloned() else {
        println!("usage: {} [--missing] PROGRAM [WORDS]   (programs are in {}, which is /)", kind::name(), kind::own().trim_end_matches('/'));
        return 2;
    };
    let mut linux = Linux::new(missing);
    // Only a name is one in the root or on the path; a path is WolfOS's own, as
    // WolfFiles gives it.
    let found = if given.starts_with("data/") || given.starts_with("documents/") {
        Some(files::from_native(&given))
    } else {
        ["/", "/bin/", "/usr/bin/"].iter().map(|folder| alloc::format!("{folder}{}", given.trim_start_matches('/'))).find(|path| files::is_file(path))
            .or_else(|| Some(files::from_native(&given)).filter(|path| given.starts_with('/') && files::is_file(path)))
    };
    let Some(path) = found else {
        println!("{}: {}: there is no such program", crate::kind::name(), given);
        return 1;
    };
    // What a program starts itself by has to be there for it.
    if path == files::from_native(&given) {
        words[0] = path.clone();
    }
    let surroundings = SURROUNDINGS.iter().map(|s| s.as_bytes().to_vec()).collect();
    let words = words.into_iter().map(String::into_bytes).collect();
    if let Err(why) = linux.load(&path, words, surroundings) {
        println!("{}: {}: {}", crate::kind::name(), given, why.text());
        return 126;
    }
    linux.begin_terminal();
    *LINUX.get() = Some(linux);
    trap::begin(false)
}

entry!(main);
