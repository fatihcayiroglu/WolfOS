//! Names of files that go from one window to another: the desktop has them as paths on the
//! volume, one a line, and programs as addresses, `text/uri-list` (RFC 2483, ADR-0585).

use alloc::{format, string::String, vec::Vec};
use core::fmt::Write;

use crate::path::{self, Place};

/// Paths on the volume as addresses, for a program whose own files are in `own`.
pub fn as_addresses(paths: &str, own: &str) -> String {
    let mut out = String::new();
    for path in paths.lines().filter(|path| !path.is_empty()) {
        out += "file://";
        for byte in path::from_native(path, own).bytes() {
            match byte {
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => out.push(byte.into()),
                _ => {
                    let _ = write!(out, "%{byte:02X}");
                }
            }
        }
        out += "\r\n";
    }
    out
}

/// The files of a list of addresses that are on the volume, as paths there, one a line.
pub fn as_paths(addresses: &str, own: &str) -> String {
    let mut out = String::new();
    for line in addresses.lines().map(str::trim).filter(|line| !line.starts_with('#')) {
        // Of this machine: with no name, or with the one all give themselves.
        let Some(rest) = line.strip_prefix("file:") else { continue };
        let path = match rest.strip_prefix("//") {
            Some(rest) => rest.strip_prefix("localhost").unwrap_or(rest),
            None => rest,
        };
        let Some(path) = whole(path).filter(|path| path.starts_with('/') && !path.contains(char::is_control)) else { continue };
        let native = match path::place(&path) {
            Some(Place::Own(rest)) if !rest.is_empty() => format!("{own}{rest}"),
            Some(Place::Whole(rest)) if !rest.is_empty() => rest,
            _ => continue,
        };
        out += native.trim_end_matches('/');
        out.push('\n');
    }
    out
}

/// With its escapes read; None if they are none, or it is no text.
fn whole(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'%' {
            let mut digit = || (bytes.next()? as char).to_digit(16);
            (digit()? * 16 + digit()?) as u8
        } else {
            byte
        });
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_have_the_same_names_on_both_sides() {
        let paths = "documents/iki ş.txt\ndata/linux/home/a%b#c\ndata/mac/x\n";
        let list = as_addresses(paths, "data/linux/");
        assert_eq!(list, "file:///wolfos/documents/iki%20%C5%9F.txt\r\nfile:///home/a%25b%23c\r\nfile:///wolfos/data/mac/x\r\n");
        assert_eq!(as_paths(&list, "data/linux/"), paths);
        assert_eq!(as_addresses(paths, "data/mac/").lines().last(), Some("file:///x"));
    }

    #[test]
    fn what_is_no_file_of_the_volume_is_left_out() {
        let list = "# some\r\nfile:/a\r\nfile://localhost/b/\r\nfile://other/c\r\nhttps://x/d\r\nfile:///dev/null\r\nfile:///proc/1/maps\r\nfile:///\r\nfile:///e%0Af\r\nfile:///g%2\r\nfile:///h%ff\r\nfile:///wolfos\r\n\r\nplain";
        assert_eq!(as_paths(list, "data/linux/"), "data/linux/a\ndata/linux/b\n");
        assert_eq!(as_addresses("\n\n", "data/linux/"), "");
    }
}
