//! Paths of Linux programs, and where they are on the volume.

use alloc::{format, string::String, vec::Vec};

use crate::{errno::ELOOP, proc};

/// The longest path, with its zero.
pub const MOST: usize = 4096;
/// The longest name WolfOS has room for, the longest path on its volume, and the
/// most names in one (ADR-0564).
pub const NAME: usize = 255;
pub const WHOLE: usize = 1023;
pub const PARTS: usize = 32;

/// Whether the volume has room for what is called so there.
pub fn fits(native: &str) -> bool {
    native.len() <= WHOLE && native.split('/').count() <= PARTS && native.split('/').all(|name| name.len() <= NAME)
}

/// `path` from the root on, seen from the folder `here`: no `.`, `..` or `//`. Links are
/// not looked for, so before a `..` there may be none: `follow` is for those.
pub fn full(here: &str, path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let from = if path.starts_with('/') { "" } else { here };
    for part in from.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

/// A link by its path is a small file on the volume, with this after its name and where
/// it goes in it (ADR-0570). What has its plain name goes before it.
pub const LINK: &str = ".@link";
/// How many links one path may go through, as on Linux.
const LINKS: usize = 40;

/// What is at a path that no link is in.
pub enum Seen {
    /// Something, or it is of no interest: no link.
    There,
    Link(String),
    Nothing,
}

/// `text` from the root on, seen from `here`, with what links say in their place; the
/// `last` one stays if it is not to be followed.
pub fn follow(here: &str, text: &str, last: bool, look: &mut dyn FnMut(&str) -> Result<Seen, u64>) -> Result<String, u64> {
    let mut done = String::from(if text.starts_with('/') { "" } else { here.trim_end_matches('/') });
    let mut left: Vec<String> = text.split('/').rev().map(String::from).collect();
    let is_plain = |part: &String| part.is_empty() || part == ".";
    // Most often the folder is there by this very name: only the last can be a link.
    if !left.iter().any(|part| part == "..") {
        let whole = full(here, text);
        let (folder, name) = split(&whole);
        if folder == "/" || matches!(look(folder)?, Seen::There) {
            done = String::from(folder.trim_end_matches('/'));
            left = alloc::vec![name.into()];
        }
    }
    let (mut links, mut is_lost) = (0, false);
    while let Some(part) = left.pop() {
        if is_plain(&part) {
            continue;
        }
        if part == ".." {
            done.truncate(done.rfind('/').unwrap_or(0));
            is_lost = false;
            continue;
        }
        let next = format!("{done}/{part}");
        let is_last = left.iter().all(is_plain);
        // Nothing is in what is not there.
        match if is_lost || is_last && !last { Seen::There } else { look(&next)? } {
            Seen::Link(to) => {
                links += 1;
                if links > LINKS || done.len() + to.len() > MOST {
                    return Err(ELOOP);
                }
                if to.starts_with('/') {
                    done.clear();
                }
                left.extend(to.split('/').rev().map(String::from));
            }
            seen => {
                is_lost |= matches!(seen, Seen::Nothing);
                done = next;
            }
        }
    }
    Ok(if done.is_empty() { "/".into() } else { done })
}

/// The folder and the name in it.
pub fn split(full: &str) -> (&str, &str) {
    match full.rfind('/') {
        Some(0) => ("/", &full[1..]),
        Some(at) => (&full[..at], &full[at + 1..]),
        None => ("/", full),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Place {
    /// In the folder the programs may write in; empty for that itself.
    Own(String),
    /// Anywhere on the volume, to read.
    Whole(String),
    Device(Device),
    /// A folder that is only in Linux: `/dev`.
    Devices,
    /// `/proc/self/exe`
    Program,
    /// The other files of `/proc`, and its folders with what is in them.
    Told(proc::Told),
    Proc(Vec<(String, bool)>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Device {
    Null,
    Zero,
    Full,
    Random,
    Terminal,
    /// The fonts WolfOS starts with, a TrueType collection: read as a file is.
    Fonts,
}

pub const DEVICES: [(&str, Device); 7] = [
    ("null", Device::Null),
    ("zero", Device::Zero),
    ("full", Device::Full),
    ("random", Device::Random),
    ("urandom", Device::Random),
    ("tty", Device::Terminal),
    ("wolf-fonts", Device::Fonts),
];

/// Where a path from the root on is; None where there can be nothing.
pub fn place(full: &str) -> Option<Place> {
    let path = full.trim_start_matches('/');
    let under = |folder: &str| path.strip_prefix(folder).filter(|rest| rest.is_empty() || rest.starts_with('/')).map(|rest| rest.trim_start_matches('/'));
    if let Some(name) = under("dev") {
        return if name.is_empty() {
            Some(Place::Devices)
        } else {
            DEVICES.iter().find(|(known, _)| *known == name).map(|(_, device)| Place::Device(*device))
        };
    }
    if let Some(name) = under("proc") {
        return if name == proc::PROGRAM { Some(Place::Program) } else { proc::file(name).map(Place::Told).or_else(|| proc::folder(name).map(Place::Proc)) };
    }
    if let Some(rest) = under("wolfos") {
        return Some(Place::Whole(rest.into()));
    }
    Some(Place::Own(path.into()))
}

/// A path of WolfOS's own, such as the terminal gives one, for the program.
/// `own` is the folder of the programs, with `/` at its end.
pub fn from_native(path: &str, own: &str) -> String {
    let path = path.trim_start_matches('/');
    match path.strip_prefix(own) {
        Some(rest) => format!("/{rest}"),
        None => format!("/wolfos/{path}"),
    }
}

/// A number for what is at a path, as inodes have one: never 0.
pub fn number(full: &str) -> u64 {
    full.bytes().fold(0xcbf2_9ce4_8422_2325u64, |sum, b| (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)) >> 1 | 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_made_whole() {
        for (here, path, want) in [
            ("/", "a", "/a"),
            ("/home", "a/b/", "/home/a/b"),
            ("/home", "/a//b/./c/..", "/a/b"),
            ("/home", "../../..", "/"),
            ("/home", "", "/home"),
        ] {
            assert_eq!(full(here, path), want);
        }
        assert_eq!(split("/a/b"), ("/a", "b"));
        assert_eq!(split("/a"), ("/", "a"));
    }

    #[test]
    fn links_are_followed() {
        let links = [("/lib", "usr/lib"), ("/usr/lib/x.so", "x.so.1"), ("/a", "/b"), ("/b", "a"), ("/home/up", ".."), ("/usr/bin/tool", "../lib/tool"), ("/gone", "/none/x")];
        let there = ["/usr", "/usr/lib", "/usr/lib/x.so.1", "/usr/lib/tool", "/usr/bin", "/home", "/usr/share"];
        let mut looks = 0;
        let mut follow = |here: &str, text: &str, last| {
            super::follow(here, text, last, &mut |full| {
                looks += 1;
                Ok(if there.contains(&full) { Seen::There } else { links.iter().find(|link| link.0 == full).map_or(Seen::Nothing, |link| Seen::Link(link.1.into())) })
            })
        };
        for (here, text, last, want) in [
            ("/", "lib/x.so", true, "/usr/lib/x.so.1"),
            ("/", "lib/x.so", false, "/usr/lib/x.so"),
            ("/", "lib", false, "/lib"),
            // Out of where the link goes, not out of where it is.
            ("/", "/lib/../share", true, "/usr/share"),
            ("/home", "up/usr/bin/./tool", true, "/usr/lib/tool"),
            ("/usr", "../../lib//", true, "/usr/lib"),
            ("/", "/gone/more", true, "/none/x/more"),
            ("/", "/none/a/../b", true, "/none/b"),
            ("/", "/usr/lib/new", true, "/usr/lib/new"),
            ("/", "/", true, "/"),
            ("/", "..", true, "/"),
        ] {
            assert_eq!(follow(here, text, last).as_deref(), Ok(want), "{here} {text}");
        }
        assert_eq!((follow("/", "a", true), follow("/", "a", false)), (Err(ELOOP), Ok("/a".into())));
        looks = 0;
        assert_eq!(super::follow("/", "/usr/share/a/b/c", true, &mut |_| { looks += 1; Ok(Seen::There) }).as_deref(), Ok("/usr/share/a/b/c"));
        assert_eq!(looks, 2);
    }

    #[test]
    fn places_are_found() {
        assert_eq!(place("/"), Some(Place::Own("".into())));
        assert_eq!(place("/device/x"), Some(Place::Own("device/x".into())));
        assert_eq!(place("/dev"), Some(Place::Devices));
        assert_eq!(place("/dev/urandom"), Some(Place::Device(Device::Random)));
        assert_eq!(place("/dev/wolf-fonts"), Some(Place::Device(Device::Fonts)));
        assert_eq!(place("/dev/sda"), None);
        assert_eq!(place("/proc/self/exe"), Some(Place::Program));
        assert_eq!(place("/proc/1/mem"), None);
        assert_eq!(place("/proc/self/maps"), Some(Place::Told(proc::Told::Regions)));
        assert!(matches!(place("/proc"), Some(Place::Proc(all)) if all.contains(&("self".into(), true))));
        assert_eq!(place("/wolfos/documents/a.txt"), Some(Place::Whole("documents/a.txt".into())));
        assert_eq!(from_native("data/linux/bin/rg", "data/linux/"), "/bin/rg");
        assert_eq!(from_native("/documents/a", "data/linux/"), "/wolfos/documents/a");
        assert!(number("/a") != number("/b") && number("/") != 0);
    }
}
