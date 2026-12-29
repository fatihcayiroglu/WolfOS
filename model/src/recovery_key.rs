//! The recovery key of WolfVault (ADR-0528): 128 random bits as digits, for
//! a sheet of paper. Eight groups of six, each a multiple of eleven, so that
//! nearly every slip of the pen is seen, and digits because they are on every
//! keyboard layout. It opens a copy of the private key that is kept on the
//! disk, xored with a key made of these bits alone. No allocation.

use crate::vault::{self, SALT, wipe};

pub const KEY: usize = 16;
const GROUPS: usize = KEY / 2;
const DIGITS: usize = 6;
/// "123456 123456 ...", as it is shown.
pub const TEXT: usize = GROUPS * (DIGITS + 1) - 1;
/// The most characters it may be typed with.
const LONGEST: usize = 2 * TEXT;

#[derive(PartialEq, Eq)]
pub struct Spare([u8; KEY]);

impl Drop for Spare {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

impl core::fmt::Debug for Spare {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Spare")
    }
}

impl Spare {
    /// Of bits nobody can guess.
    pub const fn new(bits: [u8; KEY]) -> Self {
        Self(bits)
    }

    pub fn text(&self) -> [u8; TEXT] {
        let mut out = [b' '; TEXT];
        for (group, pair) in out.chunks_mut(DIGITS + 1).zip(self.0.as_chunks::<2>().0) {
            let mut value = u32::from(u16::from_le_bytes(*pair)) * 11;
            for digit in group[..DIGITS].iter_mut().rev() {
                *digit = b'0' + (value % 10) as u8;
                value /= 10;
            }
        }
        out
    }

    /// As it was typed: spaces, dashes and dots between the digits do not
    /// matter. None if it cannot be such a key.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut own = Self([0; KEY]);
        let (mut value, mut count) = (0u32, 0);
        if text.len() > LONGEST {
            return None;
        }
        for &byte in text {
            match byte {
                b'0'..=b'9' if count < GROUPS * DIGITS => value = value * 10 + u32::from(byte - b'0'),
                b' ' | b'-' | b'.' => continue,
                _ => return None,
            }
            count += 1;
            if count % DIGITS == 0 {
                let bits = u16::try_from(value / 11).ok().filter(|_| value.is_multiple_of(11))?;
                own.0[count / DIGITS * 2 - 2..][..2].copy_from_slice(&bits.to_le_bytes());
                value = 0;
            }
        }
        (count == GROUPS * DIGITS).then_some(own)
    }

    /// The private key `key` as it is kept, or back from that. The bits are
    /// new for each key, so what is xored with is used once. Whether it was
    /// the right one, its public half says.
    pub fn turn(&self, key: &[u8; vault::KEY], salt: &[u8; SALT]) -> Option<[u8; vault::KEY]> {
        let mut long = [0; vault::KEY];
        long[..KEY].copy_from_slice(&self.0);
        // No key at all is refused by `keys`, and so is all zeroes here.
        let pad = vault::keys(b"recovery key", &long, &[salt]);
        wipe(&mut long);
        let mut pad = pad?;
        let mut out = *key;
        for (byte, pad) in out.iter_mut().zip(&pad) {
            *byte ^= pad;
        }
        wipe(&mut pad);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> Spare {
        Spare::new(core::array::from_fn(|n| (n * 37 + 5) as u8))
    }

    #[test]
    fn it_is_read_as_it_was_written_down() {
        for spare in [some(), Spare::new([0xff; KEY]), Spare::new([0; KEY])] {
            let text = spare.text();
            assert!(Spare::read(&text) == Some(Spare(spare.0)));
            let close: Vec<u8> = text.iter().copied().filter(|&byte| byte != b' ').collect();
            assert!(close.len() == 48 && Spare::read(&close) == Some(Spare(spare.0)));
            let dashes: Vec<u8> = text.iter().map(|&byte| if byte == b' ' { b'-' } else { byte }).collect();
            assert!(Spare::read(&dashes) == Some(Spare(spare.0)));
        }
        assert_eq!(&Spare::new([0xff; KEY]).text()[..14], b"720885 720885 ");
    }

    #[test]
    fn slips_are_seen() {
        let text = some().text();
        for at in (0..TEXT).filter(|&at| text[at] != b' ') {
            // One digit wrong, one left out, two exchanged.
            for digit in (b'0'..=b'9').filter(|&digit| digit != text[at]) {
                let mut other = text;
                other[at] = digit;
                assert!(Spare::read(&other).is_none());
            }
            assert!(Spare::read(&[&text[..at], &text[at + 1..]].concat()).is_none());
            if at + 1 < TEXT && text[at + 1] != b' ' && text[at] != text[at + 1] {
                let mut other = text;
                other.swap(at, at + 1);
                assert!(Spare::read(&other).is_none());
            }
        }
        for other in [&b""[..], b"correct horse battery staple", &[&text[..], b"0"].concat(), &[b' '; 200], &b"720896".repeat(8)] {
            assert!(Spare::read(other).is_none());
        }
    }

    #[test]
    fn it_gives_the_key_back_to_nobody_else() {
        let (key, salt) = ([9; vault::KEY], [7; SALT]);
        let kept = some().turn(&key, &salt).unwrap();
        assert_ne!(kept, key);
        assert_eq!(some().turn(&kept, &salt), Some(key));
        assert_ne!(some().turn(&kept, &[8; SALT]), Some(key));
        assert_ne!(Spare::new([1; KEY]).turn(&kept, &salt), Some(key));
        assert_eq!(Spare::new([0; KEY]).turn(&kept, &salt), None);
    }
}
