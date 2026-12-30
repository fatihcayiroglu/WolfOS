//! Paths of Linux programs, and where they are on the volume.

use alloc::{format, string::String, vec::Vec};

use crate::proc;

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

/// `path` from the root on, seen from the folder `here`: no `.`, `..` or `//`.
/// There are no links, so what is before `..` need not be looked at.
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
