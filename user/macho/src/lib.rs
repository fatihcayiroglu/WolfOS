//! What WolfDarwin (ADR-0544) knows without doing anything: programs for macOS
//! as files (`image`, `fix`), and where Darwin's numbers and records differ from
//! Linux' (`abi`). Written from Apple's published headers' numbers and layouts;
//! no code of theirs is in here.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod abi;
pub mod address;
pub mod date;
pub mod calendar;
pub mod decimal;
pub mod fix;
pub mod image;
pub mod json;
pub mod net;
pub mod pattern;
pub mod places;
pub mod base64;
pub mod calls;
pub mod plist;
pub mod unwind;
pub mod xml;

/// A number of N bytes, little end first.
macro_rules! word {
    ($name:ident $kind:ty) => {
        fn $name(from: &[u8], at: usize) -> Option<$kind> {
            const N: usize = size_of::<$kind>();
            Some(<$kind>::from_le_bytes(from.get(at..at.checked_add(N)?)?.try_into().ok()?))
        }
    };
}
word!(word16 u16);
word!(word32 u32);
word!(word64 u64);

/// The text at `at`, up to its zero.
fn text(from: &[u8], at: usize) -> Option<&str> {
    let rest = from.get(at..)?;
    core::str::from_utf8(&rest[..rest.iter().position(|&b| b == 0)?]).ok()
}
