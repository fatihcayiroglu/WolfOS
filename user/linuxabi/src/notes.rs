//! `inotify` (ADR-0563): what changed in folders and files a program watches. WolfOS
//! tells nobody of changes, so what is there is looked at again and again and compared
//! with what was there before: that finds also what other programs did.

use alloc::{
    collections::{BTreeMap, VecDeque},
    string::String,
    vec::Vec,
};

use crate::errno::{EINVAL, ENOENT, ENOSPC};

/// What a program can be told, as Linux numbers it.
pub mod mask {
    pub const MODIFY: u32 = 2;
    pub const CLOSE_WRITE: u32 = 8;
    pub const CREATE: u32 = 0x100;
    pub const DELETE: u32 = 0x200;
    pub const DELETE_SELF: u32 = 0x400;
    pub const LOST: u32 = 0x4000;
    pub const IGNORED: u32 = 0x8000;
    /// All that can be asked for.
    pub const ALL: u32 = 0xfff;
    pub const ONLY_FOLDER: u32 = 0x100_0000;
    pub const NEW: u32 = 0x1000_0000;
    pub const ADD: u32 = 0x2000_0000;
    pub const FOLDER: u32 = 0x4000_0000;
    pub const ONCE: u32 = 0x8000_0000;
}
use mask::*;

/// How large a file is, and when it was changed.
pub type Mark = (u64, u64);

/// What is at a path. In a folder a name has no mark if it is a folder, or if nobody
/// looked yet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum There {
    #[default]
    Nothing,
    File(Mark),
    Folder(BTreeMap<String, Entry>),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub folder: bool,
    pub mark: Option<Mark>,
}

struct Watch {
    number: i32,
    path: String,
    wants: u32,
    there: There,
}

/// What one `inotify_init` gave.
#[derive(Default)]
pub struct Notes {
    watches: Vec<Watch>,
    told: VecDeque<Vec<u8>>,
    last: i32,
    /// How many were told ever.
    pub count: u64,
}

/// Watches of one program, and what it may leave unread.
const WATCHES: usize = 1024;
const UNREAD: usize = 4096;

/// `struct inotify_event`
fn event(number: i32, what: u32, name: &str) -> Vec<u8> {
    let room = if name.is_empty() { 0 } else { (name.len() + 1).next_multiple_of(16) };
    let mut out = Vec::with_capacity(16 + room);
    out.extend(number.to_le_bytes());
    out.extend(what.to_le_bytes());
    out.extend(0u32.to_le_bytes());
    out.extend((room as u32).to_le_bytes());
    out.extend(name.as_bytes());
    out.resize(16 + room, 0);
    out
}

/// What is to be told if `now` is there in place of `before`.
fn changes(before: &There, now: &There, mut tell: impl FnMut(u32, &str)) {
    let written = |tell: &mut dyn FnMut(u32, &str), name: &str| {
        tell(MODIFY, name);
        tell(CLOSE_WRITE, name);
    };
    match (before, now) {
        (There::File(a), There::File(b)) if a != b => written(&mut tell, ""),
        (There::Folder(a), There::Folder(b)) => {
            for (name, old) in a {
                if b.get(name).is_none_or(|new| new.folder != old.folder) {
                    tell(DELETE | if old.folder { FOLDER } else { 0 }, name);
                }
            }
            for (name, new) in b {
                match a.get(name) {
                    Some(old) if old.folder == new.folder => {
                        if let (Some(old), Some(new)) = (old.mark, new.mark)
                            && old != new
                        {
                            written(&mut tell, name);
                        }
                    }
                    _ if new.folder => tell(CREATE | FOLDER, name),
                    _ => {
                        tell(CREATE, name);
                        // WolfOS has a file there once it is saved.
                        tell(CLOSE_WRITE, name);
                    }
                }
            }
        }
        _ => {}
    }
}

impl Notes {
    /// Watch `path` for what `wants` says; `look` tells what is there.
    pub fn add(&mut self, path: &str, wants: u32, look: impl FnOnce(&There) -> There) -> Result<i32, u64> {
        if wants & ALL == 0 || wants & (NEW | ADD) == NEW | ADD {
            return Err(EINVAL);
        }
        if let Some(known) = self.watches.iter_mut().find(|watch| watch.path == path) {
            if wants & NEW != 0 {
                return Err(crate::errno::EEXIST);
            }
            known.wants = if wants & ADD != 0 { known.wants | wants } else { wants };
            return Ok(known.number);
        }
        if self.watches.len() == WATCHES {
            return Err(ENOSPC);
        }
        let there = look(&There::Nothing);
        match there {
            There::Nothing => return Err(ENOENT),
            There::File(_) if wants & ONLY_FOLDER != 0 => return Err(crate::errno::ENOTDIR),
            _ => {}
        }
        self.last += 1;
        self.watches.push(Watch { number: self.last, path: path.into(), wants, there });
        Ok(self.last)
    }
    pub fn remove(&mut self, number: i32) -> Result<(), u64> {
        let at = self.watches.iter().position(|watch| watch.number == number).ok_or(EINVAL)?;
        self.watches.remove(at);
        self.tell(event(number, IGNORED, ""));
        Ok(())
    }
    pub fn is_watching(&self) -> bool {
        !self.watches.is_empty()
    }
    /// For a copy of the program: number, path and what is wanted.
    pub fn list(&self) -> impl Iterator<Item = (i32, &str, u32)> {
        self.watches.iter().map(|watch| (watch.number, &*watch.path, watch.wants))
    }
    pub fn copied(&mut self, number: i32, path: &str, wants: u32, there: There) {
        self.last = self.last.max(number);
        self.watches.push(Watch { number, path: path.into(), wants, there });
    }

    /// Look at everything again: `look` is given a path and what was there.
    pub fn look(&mut self, mut look: impl FnMut(&str, &There) -> There) {
        let mut told = Vec::new();
        self.watches.retain_mut(|watch| {
            let now = look(&watch.path, &watch.there);
            let mut keeps = true;
            changes(&watch.there, &now, |what, name| {
                if keeps && what & watch.wants & ALL != 0 {
                    told.push(event(watch.number, what, name));
                    keeps = watch.wants & ONCE == 0;
                }
            });
            // Gone, or something else is in its place.
            if core::mem::discriminant(&now) != core::mem::discriminant(&watch.there) {
                if watch.wants & DELETE_SELF != 0 {
                    told.push(event(watch.number, DELETE_SELF, ""));
                }
                keeps = false;
            }
            if !keeps {
                told.push(event(watch.number, IGNORED, ""));
            }
            watch.there = now;
            keeps
        });
        told.into_iter().for_each(|one| self.tell(one));
    }
    fn tell(&mut self, one: Vec<u8>) {
        self.count += 1;
        match self.told.len() {
            0..UNREAD => self.told.push_back(one),
            // It is told that it lost some.
            UNREAD => self.told.push_back(event(-1, LOST, "")),
            _ => {}
        }
    }

    /// How many bytes there are to read.
    pub fn held(&self) -> usize {
        self.told.iter().map(Vec::len).sum()
    }
    /// As many whole events as `to` has room for: how many bytes.
    pub fn read(&mut self, to: &mut [u8]) -> Result<usize, u64> {
        let mut done = 0;
        while let Some(one) = self.told.front() {
            let Some(room) = to.get_mut(done..done + one.len()) else {
                return if done == 0 { Err(EINVAL) } else { Ok(done) };
            };
            room.copy_from_slice(one);
            done += one.len();
            self.told.pop_front();
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(names: &[(&str, Option<Mark>)]) -> There {
        There::Folder(names.iter().map(|&(name, mark)| (name.into(), Entry { folder: name.ends_with('/'), mark })).collect())
    }
    /// What was told: the watch, what, and the name.
    fn read(notes: &mut Notes) -> Vec<(i32, u32, String)> {
        let mut bytes = vec![0; 1 << 20];
        let count = notes.read(&mut bytes).unwrap();
        let (mut all, mut at) = (Vec::new(), 0);
        while at < count {
            let word = |n: usize| u32::from_le_bytes(bytes[at + n..at + n + 4].try_into().unwrap());
            let room = word(12) as usize;
            assert_eq!((word(8), room % 16), (0, 0));
            let name = bytes[at + 16..at + 16 + room].iter().take_while(|&&b| b != 0).copied().collect();
            all.push((word(0) as i32, word(4), String::from_utf8(name).unwrap()));
            at += 16 + room;
        }
        assert_eq!(at, count);
        all
    }

    #[test]
    fn a_folders_changes_are_told_by_name() {
        let mut notes = Notes::default();
        let one = notes.add("/home", ALL, |_| folder(&[("a", Some((1, 1))), ("sub/", None), ("b", None)])).unwrap();
        // Nothing changed; who was not looked at is not new either.
        notes.look(|_, _| folder(&[("a", Some((1, 1))), ("sub/", None), ("b", Some((9, 9)))]));
        assert_eq!(read(&mut notes), []);
        notes.look(|_, _| folder(&[("a", Some((2, 1))), ("new", None), ("more/", None), ("b", Some((9, 9)))]));
        let told = |what, name: &str| (one, what, name.into());
        assert_eq!(read(&mut notes), [told(DELETE | FOLDER, "sub/"), told(MODIFY, "a"), told(CLOSE_WRITE, "a"), told(CREATE | FOLDER, "more/"), told(CREATE, "new"), told(CLOSE_WRITE, "new")]);
        // The folder itself is gone, and with it the watch.
        notes.look(|_, _| There::Nothing);
        assert_eq!(read(&mut notes), [told(DELETE_SELF, ""), told(IGNORED, "")]);
        assert!(!notes.is_watching());
        assert_eq!(notes.count, 8);
    }

    #[test]
    fn a_program_hears_only_what_it_asked_for() {
        let mut notes = Notes::default();
        let file = |size| move |_: &There| There::File((size, 0));
        assert_eq!(notes.add("/a", 0, file(1)), Err(EINVAL));
        assert_eq!(notes.add("/a", DELETE, |_| There::Nothing), Err(ENOENT));
        assert_eq!(notes.add("/a", DELETE | ONLY_FOLDER, file(1)), Err(crate::errno::ENOTDIR));
        let one = notes.add("/a", DELETE, file(1)).unwrap();
        notes.look(|_, _| There::File((2, 0)));
        assert_eq!(notes.held(), 0);
        // The same watch again, for more and only once.
        assert_eq!(notes.add("/a", MODIFY | NEW, file(1)), Err(crate::errno::EEXIST));
        assert_eq!(notes.add("/a", MODIFY | ADD | ONCE, file(1)), Ok(one));
        notes.look(|_, _| There::File((3, 0)));
        assert_eq!(read(&mut notes), [(one, MODIFY, "".into()), (one, IGNORED, "".into())]);
        let two = notes.add("/a", MODIFY, file(1)).unwrap();
        assert!(two > one);
        notes.remove(two).unwrap();
        assert_eq!(notes.remove(two), Err(EINVAL));
        // Too little room for one takes nothing.
        assert_eq!((notes.read(&mut [0; 15]), notes.held()), (Err(EINVAL), 16));
        assert_eq!(read(&mut notes), [(two, IGNORED, "".into())]);
    }

    #[test]
    fn what_nobody_reads_does_not_grow_without_end() {
        let mut notes = Notes::default();
        notes.add("/a", MODIFY, |_| There::File((0, 0))).unwrap();
        for n in 1..=2 * UNREAD as u64 {
            notes.look(|_, _| There::File((n, 0)));
        }
        let all = read(&mut notes);
        assert_eq!((all.len(), all[UNREAD].clone()), (UNREAD + 1, (-1, LOST, "".into())));
    }
}
