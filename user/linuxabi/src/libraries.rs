//! Where the libraries of Linux programs are (ADR-0577): the list `/etc/ld.so.cache` that
//! glibc's loader asks first, made as `ldconfig` makes it. Without it a loader only finds
//! what is where its own distribution has it.

use alloc::{collections::BTreeSet, format, string::String, vec::Vec};
use core::cmp::Ordering;

use crate::{
    install::{Kind, Root},
    path,
};

const LIST: &str = "/etc/ld.so.cache";
const SETTINGS: &str = "/etc/ld.so.conf";
/// Where Debian and Fedora have them.
pub const FOLDERS: [&str; 6] = ["/lib/x86_64-linux-gnu", "/usr/lib/x86_64-linux-gnu", "/lib64", "/usr/lib64", "/lib", "/usr/lib"];
/// Those `ld.so.conf` names may name others.
const DEEP: u32 = 4;

/// What `ld.so.conf` says, line by line.
fn told(root: &mut dyn Root, file: &str, deep: u32, all: &mut Vec<String>) {
    let Some(text) = root.read(file).and_then(|bytes| String::from_utf8(bytes).ok()) else { return };
    for line in text.lines().map(|line| line.split('#').next().unwrap_or_default().trim()) {
        if let Some(files) = line.strip_prefix("include").filter(|rest| rest.starts_with([' ', '\t'])).map(str::trim) {
            let files = path::full(path::split(file).0, files);
            let (folder, name) = path::split(&files);
            let (begins, ends) = name.split_once('*').unwrap_or((name, ""));
            let mut names: Vec<String> = root.names(folder).into_iter().filter(|own| if name.contains('*') { own.len() >= begins.len() + ends.len() && own.starts_with(begins) && own.ends_with(ends) } else { own == name }).collect();
            names.sort();
            for name in names.iter().filter(|_| deep > 0) {
                told(root, &format!("{}/{name}", folder.trim_end_matches('/')), deep - 1, all);
            }
        } else if line.starts_with('/') {
            all.push(line.into());
        }
    }
}
/// Every folder with libraries, each once, in the order they are looked at.
pub fn folders(root: &mut dyn Root) -> Vec<String> {
    let mut all = Vec::new();
    told(root, SETTINGS, DEEP, &mut all);
    all.extend(FOLDERS.map(String::from));
    let mut seen = BTreeSet::new();
    all.retain_mut(|folder| {
        let Ok(real) = root.real(folder, true) else { return false };
        *folder = real;
        root.kind(folder) == Some(Kind::Folder) && seen.insert(folder.clone())
    });
    all
}

/// The order of names in that list: numbers in them by their worth.
fn order(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.as_bytes(), b.as_bytes());
    loop {
        match (a.first(), b.first()) {
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |text: &mut &[u8]| {
                    let mut worth = 0i32;
                    while let Some((digit, rest)) = text.split_first().filter(|(digit, _)| digit.is_ascii_digit()) {
                        worth = worth.wrapping_mul(10).wrapping_add(i32::from(digit - b'0'));
                        *text = rest;
                    }
                    worth
                };
                let order = number(&mut a).cmp(&number(&mut b));
                if order.is_ne() {
                    return order;
                }
            }
            (Some(x), _) if x.is_ascii_digit() => return Ordering::Greater,
            (Some(_), Some(y)) if y.is_ascii_digit() => return Ordering::Less,
            (Some(x), Some(y)) if x == y => (a, b) = (&a[1..], &b[1..]),
            (x, y) => return x.cmp(&y),
        }
    }
}

const HEAD: usize = 48;
const ENTRY: usize = 24;
/// The list, of names and where each is.
fn written(mut all: Vec<(String, String)>) -> Vec<u8> {
    // The loader halves it, from the last name to the first; of one name, the first counts.
    all.sort_by(|a, b| order(&b.0, &a.0));
    let (mut entries, mut texts) = (Vec::new(), Vec::new());
    for (name, place) in &all {
        let key = (HEAD + ENTRY * all.len() + texts.len()) as u32;
        let value = key + name.len() as u32 + 1;
        texts.extend(name.bytes().chain([0]));
        texts.extend(place.bytes().chain([0]));
        // For glibc, of x86-64; then neither a system's version nor a processor's.
        for word in [0x303, key, value, 0, 0, 0] {
            entries.extend(word.to_le_bytes());
        }
    }
    let mut list = b"glibc-ld.so.cache1.1".to_vec();
    // It is of a machine that has the low byte first.
    for word in [all.len() as u32, texts.len() as u32, 2, 0, 0, 0, 0] {
        list.extend(word.to_le_bytes());
    }
    list.extend(entries);
    list.extend(texts);
    list
}

/// Make the list anew, from what is there now.
pub fn renew(root: &mut dyn Root) -> Result<(), u64> {
    let mut all = Vec::new();
    for folder in folders(root) {
        let mut names = root.names(&folder);
        names.sort();
        for name in names {
            if !name.is_ascii() || !name.contains(".so") {
                continue;
            }
            let place = format!("{}/{name}", folder.trim_end_matches('/'));
            let mut head = [0; 20];
            // A shared library for this processor; others and scripts of a linker are not.
            if root.real(&place, true).is_ok_and(|real| root.head(&real, &mut head)) && head[..6] == *b"\x7fELF\x02\x01" && head[16..20] == [3, 0, 62, 0] {
                all.push((name, place));
            }
        }
    }
    let there = root.read(LIST);
    let list = written(all);
    if there.as_ref() == Some(&list) || there.is_none() && list.len() == HEAD {
        return Ok(());
    }
    if root.kind("/etc").is_none() {
        root.folder("/etc")?;
    }
    root.begin(LIST)?;
    root.more(&list)?;
    root.end()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_in_the_order_of_the_loader() {
        let sorted = ["libX.so.1", "liba-x.so", "liba.so", "liba.so.2", "liba.so.10", "liba1.so", "libb.so.1"];
        for (n, a) in sorted.iter().enumerate() {
            for (m, b) in sorted.iter().enumerate() {
                assert_eq!(order(a, b), n.cmp(&m), "{a} {b}");
            }
        }
    }
    #[test]
    fn the_list_is_as_glibc_reads_it() {
        let list = written(alloc::vec![("liba.so.1".into(), "/usr/lib/liba.so.1".into()), ("libc.so.6".into(), "/lib/libc.so.6".into()), ("liba.so.1".into(), "/other/liba.so.1".into())]);
        assert_eq!((&list[..20], &list[20..32]), (&b"glibc-ld.so.cache1.1"[..], &[3, 0, 0, 0, 81, 0, 0, 0, 2, 0, 0, 0][..]));
        let text = |at: usize| {
            let at = u32::from_le_bytes(list[at..at + 4].try_into().unwrap()) as usize;
            core::str::from_utf8(list[at..].split(|&b| b == 0).next().unwrap()).unwrap()
        };
        let all: Vec<_> = (0..3).map(|n| (text(HEAD + ENTRY * n + 4), text(HEAD + ENTRY * n + 8))).collect();
        assert_eq!(all, [("libc.so.6", "/lib/libc.so.6"), ("liba.so.1", "/usr/lib/liba.so.1"), ("liba.so.1", "/other/liba.so.1")]);
        // The machine these tests run on has a tool that reads such lists.
        let file = std::env::temp_dir().join(format!("wolfos-list-{}", std::process::id()));
        std::fs::write(&file, &list).unwrap();
        if let Ok(said) = std::process::Command::new("/sbin/ldconfig").args(["-p", "-C"]).arg(&file).output() {
            let said = String::from_utf8(said.stdout).unwrap();
            assert!(said.contains("3 libs found") && said.contains("libc.so.6 (libc6,x86-64) => /lib/libc.so.6"), "{said}");
        }
        std::fs::remove_file(&file).unwrap();
    }
}
