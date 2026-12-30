//! Reading folders.

use alloc::{string::String, vec::Vec};

use crate::files;
use wolfos_linuxabi::{errno::*, path, record};

/// An open folder: what was in it when it was first read.
#[derive(Default)]
pub struct Folder {
    entries: Option<Vec<(String, bool)>>,
}

impl Folder {
    /// As many entries from number `at` on as `room` bytes have room for, and
    /// the next one's number.
    pub fn read(&mut self, full: &str, at: u64, room: usize) -> Result<(Vec<u8>, u64), u64> {
        if at == 0 {
            self.entries = None;
        }
        if self.entries.is_none() {
            let mut all = files::entries(full)?;
            all.splice(0..0, [(String::from("."), true), (String::from(".."), true)]);
            self.entries = Some(all);
        }
        let entries = self.entries.as_deref().unwrap_or(&[]);
        let (mut out, mut next) = (Vec::new(), at);
        for (name, folder) in entries.iter().skip(at as usize) {
            let link = name.strip_suffix(path::LINK).filter(|_| !folder);
            let mode = if full == "/dev" && !name.starts_with('.') { record::DEVICE } else if *folder { record::FOLDER } else if link.is_some() { record::LINK } else { record::FILE };
            let name = link.unwrap_or(name);
            let one = record::entry(path::number(&path::full(full, name)), next + 1, mode, name.as_bytes());
            if out.len() + one.len() > room {
                if out.is_empty() {
                    return Err(EINVAL);
                }
                break;
            }
            out.extend(one);
            next += 1;
        }
        Ok((out, next))
    }
}
