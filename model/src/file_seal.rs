//! A person's files on the disk so that only their passphrase opens them
//! (ADR-0534): what does the turning, and how the key of all of it is kept.
//!
//! The key is random and never changes. The disk has it sealed for the public
//! half of the passphrase's pair (`vault::Record`), so another passphrase
//! needs only another of these small files. The ciphers are the caller's.
//! No allocation.

use crate::vault::{self, KEY, wipe};

/// The unit a name is turned in, as WolfFS keeps it.
pub const NAME: usize = 32;
/// The bytes ciphers turn at once.
pub const PIECE: usize = 16;

/// Turns blocks and names, there and back, with one person's keys.
pub trait Cipher {
    /// Contents that lie in block `lba` of the volume, in place.
    fn block(&self, lba: u64, bytes: &mut [u8], seal: bool);
    /// A name in the folder with the number `parent`, in place.
    fn name(&self, parent: u16, name: &mut [u8; NAME], seal: bool);
    /// Mix into a piece what comes of all of `text` in the folder `parent`, for
    /// the use with the number `place`: each has another, and nobody without the
    /// keys can tell it (ADR-0564).
    fn mix_text(&self, parent: u16, place: u8, text: &[u8], into: &mut [u8; PIECE]);
}

/// Where the work of turning what is there already has come to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// Files are being sealed, or what they left on the disk erased.
    Sealing = 1,
    /// Nothing readable is left.
    Sealed = 2,
    /// They are being opened again, for good.
    Opening = 3,
}

/// How the files of whoever is here are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    /// Whoever has the disk reads them.
    #[default]
    Open,
    /// Sealed, and the keys were not given.
    Locked,
    Sealed,
    /// So many entries are sealed, or opened; so many could not be.
    Turning { opening: bool, turned: u32, left: u32 },
    /// What lay there before is erased, in hundredths.
    Erasing(u8),
}

/// The key of all files, as it is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kept {
    pub stage: Stage,
    /// The public half of a pair made for this once.
    pub once: [u8; KEY],
    sealed: [u8; KEY],
    /// Says that all of it is right, to who knows the key.
    check: [u8; KEY],
}

impl Kept {
    pub const BYTES: usize = 2 + 3 * KEY;

    /// Keep `key` for who can find `shared` again, which comes of `once` and
    /// the pair with the public half `public`.
    pub fn new(key: &[u8; KEY], stage: Stage, once: [u8; KEY], public: &[u8; KEY], shared: &[u8; KEY]) -> Option<Self> {
        let sealed = Self::turn(*key, &once, public, shared)?;
        Self { stage, once, sealed, check: [0; KEY] }.checked(key)
    }

    /// The key, or None for whoever has another secret, and for a file that
    /// was changed.
    pub fn open(&self, public: &[u8; KEY], shared: &[u8; KEY]) -> Option<[u8; KEY]> {
        let mut key = Self::turn(self.sealed, &self.once, public, shared)?;
        let right = self.checked(&key).is_some_and(|own| vault::same(&own.check, &self.check));
        if !right {
            wipe(&mut key);
        }
        right.then_some(key)
    }

    /// The same at another stage.
    pub fn at(&self, stage: Stage, key: &[u8; KEY]) -> Option<Self> {
        Self { stage, ..*self }.checked(key)
    }

    fn turn(mut bytes: [u8; KEY], once: &[u8; KEY], public: &[u8; KEY], shared: &[u8; KEY]) -> Option<[u8; KEY]> {
        let mut pad = vault::keys(b"files' key", shared, &[once, public])?;
        for (byte, pad) in bytes.iter_mut().zip(&pad) {
            *byte ^= pad;
        }
        wipe(&mut pad);
        Some(bytes)
    }

    fn checked(mut self, key: &[u8; KEY]) -> Option<Self> {
        let sum = vault::keys(b"files' key is right", key, &[&[self.stage as u8], &self.once, &self.sealed])?;
        self.check = *sum.first_chunk()?;
        Some(self)
    }

    pub fn encode(&self) -> [u8; Self::BYTES] {
        let mut out = [0; Self::BYTES];
        (out[0], out[1]) = (1, self.stage as u8);
        for (part, bytes) in out[2..].as_chunks_mut::<KEY>().0.iter_mut().zip([&self.once, &self.sealed, &self.check]) {
            *part = *bytes;
        }
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (&[1, stage], parts) = bytes.split_first_chunk::<2>()? else { return None };
        let stage = [Stage::Sealing, Stage::Sealed, Stage::Opening].into_iter().find(|known| *known as u8 == stage)?;
        match parts.as_chunks::<KEY>() {
            (&[once, sealed, check], []) => Some(Self { stage, once, sealed, check }),
            _ => None,
        }
    }
}

/// The keys that turn contents (two of them) and names, of the one of all
/// files.
pub fn parts(key: &[u8; KEY]) -> Option<[[u8; KEY]; 3]> {
    let mut contents = vault::keys(b"files' contents", key, &[])?;
    let mut names = vault::keys(b"files' names", key, &[])?;
    let (Some(first), Some(second), Some(third)) = (contents.first_chunk(), contents.last_chunk(), names.first_chunk()) else { return None };
    let parts = [*first, *second, *third];
    wipe(&mut contents);
    wipe(&mut names);
    Some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PUBLIC: [u8; KEY] = [3; KEY];
    const SHARED: [u8; KEY] = [4; KEY];

    #[test]
    fn the_key_comes_back_for_the_right_secret_alone() {
        let key = core::array::from_fn(|at| at as u8);
        let kept = Kept::new(&key, Stage::Sealing, [9; KEY], &PUBLIC, &SHARED).unwrap();
        let again = Kept::decode(&kept.encode()).unwrap();
        assert_eq!((again, again.open(&PUBLIC, &SHARED)), (kept, Some(key)));
        assert_eq!(again.open(&PUBLIC, &[5; KEY]), None);
        assert_eq!(again.open(&[2; KEY], &SHARED), None);
        assert_eq!(again.open(&PUBLIC, &[0; KEY]), None, "a secret everybody knows");
        let later = kept.at(Stage::Sealed, &key).unwrap();
        assert_eq!((later.stage, later.open(&PUBLIC, &SHARED)), (Stage::Sealed, Some(key)));
    }

    #[test]
    fn a_file_that_was_changed_gives_no_key() {
        let kept = Kept::new(&[7; KEY], Stage::Sealed, [9; KEY], &PUBLIC, &SHARED).unwrap().encode();
        assert!(!kept.windows(8).any(|part| part == [7; 8]), "the key is not there to be read");
        for at in 0..Kept::BYTES {
            let mut other = kept;
            other[at] ^= 1;
            assert_eq!(Kept::decode(&other).and_then(|kept| kept.open(&PUBLIC, &SHARED)), None, "{at}");
        }
        assert_eq!(Kept::decode(&kept[1..]), None);
        assert_eq!(Kept::decode(&[&kept[..], &[0]].concat()), None);
    }

    #[test]
    fn the_three_keys_are_three() {
        let [a, b, c] = parts(&[1; KEY]).unwrap();
        assert!(a != b && b != c && a != c && a != [1; KEY]);
        assert_eq!(parts(&[1; KEY]), Some([a, b, c]));
    }
}
