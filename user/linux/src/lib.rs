//! WolfOS desktop application "linux" (WolfLinux, ADR-0541): runs a Linux
//! program for x86-64 processors.
//!
//!     linux [--missing] PROGRAM [WORDS]
//!     linux PACKAGE [MORE]            .deb and .rpm
//!     linux FOLDER_OF_PACKAGES
//!     linux --packages
//!     linux --remove NAMES
//!     linux --menu NAME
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
use wolfos_linuxabi::theme;

mod calls;
mod desk;
mod event;
mod family;
mod files;
mod folder;
mod global;
mod install;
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
/// The last has an AppImage unpack itself (ADR-0570): it would mount its files by FUSE,
/// which is not here.
const SURROUNDINGS: [&str; 10] = ["PATH=/bin:/usr/bin", "HOME=/home", "PWD=/", "USER=wolf", "LANG=C.UTF-8", "TERM=linux", "TMPDIR=/tmp", "XDG_RUNTIME_DIR=/tmp", "WAYLAND_DISPLAY=wayland-0", "APPIMAGE_EXTRACT_AND_RUN=1"];

/// All of a small file.
fn said(full: &str) -> Option<Vec<u8>> {
    const MOST: u64 = 1 << 20;
    let files::What::File(body) = files::open(full, files::How::default()).ok()? else { return None };
    let size = Some(body.size()).filter(|&size| size <= MOST)?;
    let mut bytes = alloc::vec![0; size as usize];
    body.read_all(0, &mut bytes).ok()?;
    Some(bytes)
}
/// The program that starts the application for macOS in this folder (ADR-0569): the one
/// `Info.plist` names, or the one with the folder's own name.
fn application(folder: &str) -> String {
    let folder = folder.trim_end_matches('/');
    let info = said(&alloc::format!("{folder}/Contents/Info.plist")).and_then(|bytes| wolfos_macho::plist::starts(&bytes));
    let own = folder.rsplit('/').next().unwrap_or_default();
    let name = info.unwrap_or_else(|| own.strip_suffix(".app").unwrap_or(own).into());
    alloc::format!("{folder}/Contents/MacOS/{name}")
}

/// Where what the person named is. Only a name is one in the root or on the path; a path is
/// WolfOS's own, as WolfFiles gives it.
fn find(given: &str) -> Option<String> {
    let own = files::from_native(given);
    if given.starts_with("data/") || given.starts_with("documents/") {
        return Some(own);
    }
    ["/", "/bin/", "/usr/bin/"].iter().map(|folder| alloc::format!("{folder}{}", given.trim_start_matches('/'))).find_map(|path| files::follow("/", &path, true).ok().filter(|path| files::is_file(path)))
        .or_else(|| Some(own).filter(|path| given.starts_with('/') && (files::is_file(path) || files::is_folder(path))))
}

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
    match words.first().map(String::as_str) {
        Some("--packages") if words.len() == 1 => return install::list(),
        Some("--remove") if words.len() > 1 => return install::remove(&words[1..]),
        // As the desktop's menu starts what is installed (ADR-0572).
        Some("--menu") if words.len() == 2 => match install::from_menu(&words[1]) {
            Some(program) => words = program,
            None => {
                println!("linux: {}: it is not in the menu", words[1]);
                return 1;
            }
        },
        _ => {}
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
    let own = files::from_native(&given);
    let found = find(&given);
    let application = found.as_ref().filter(|path| !kind::starter().is_empty() && files::is_folder(path)).map(|path| application(path));
    let is_own = application.is_some() || found.as_ref() == Some(&own);
    let Some(path) = application.or(found) else {
        println!("{}: {}: there is no such program", crate::kind::name(), given);
        return 1;
    };
    if kind::starter().is_empty() && files::is_folder(&path) {
        // All packages in it, which need each other.
        let all = install::packages(&path);
        if !all.is_empty() {
            return install::install(&all);
        }
    }
    if kind::starter().is_empty() && install::is_package(&path) {
        let Some(all) = words.iter().map(|word| find(word)).collect::<Option<Vec<_>>>() else {
            println!("linux: not all of these files are there");
            return 1;
        };
        return install::install(&all);
    }
    // What a program starts itself by has to be there for it.
    if is_own {
        words[0] = path.clone();
    }
    let mut surroundings: Vec<Vec<u8>> = SURROUNDINGS.into_iter().map(|s| s.as_bytes().to_vec()).collect();
    let look = wolfos::Window::look();
    if !look.apart {
        surroundings.extend(theme::SURROUNDINGS.into_iter().map(String::from).chain(theme::sized(look.text)).map(String::into_bytes));
    }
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
