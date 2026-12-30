//! What is kept of Bluetooth devices over a restart (ADR-0549): their keys,
//! sealed so that only the passphrase of who paired them opens them.
//!
//! Whoever has such a key can type here, and read what is typed. So the file
//! is also proof against a changed one: its key comes from the private half
//! that the passphrase gives, which is nowhere on the disk. It has one length
//! however many devices there are.

use crate::bluetooth::{Address, NAME_MAX, Name};
use crate::bluetooth_devices::{KNOWN, Known};
use crate::pairing::Bond;
use crate::vault::{self, KEY, wipe};

pub const NONCE: usize = 16;
/// A mark, our address, the name, its own address, the key, and the key to its
/// passing addresses with its lasting one.
const ENTRY: usize = 1 + 6 + 1 + NAME_MAX + 7 + 16 + 16 + 7;
const BODY: usize = KNOWN * ENTRY;
/// Of the whole file.
pub const BYTES: usize = 1 + NONCE + BODY + KEY;

const THERE: u8 = 1;
const PROVEN: u8 = 2;
const IDENTITY: u8 = 4;

/// The key for the file, from the passphrase's private half.
pub fn key(private: &[u8; KEY]) -> Option<[u8; KEY]> {
    let mut long = vault::keys(b"Bluetooth devices", private, &[])?;
    let short = long.first_chunk().copied();
    wipe(&mut long);
    short
}

fn turn(body: &mut [u8], key: &[u8; KEY], nonce: &[u8]) -> Option<()> {
    for (at, piece) in body.chunks_mut(64).enumerate() {
        let mut pad = vault::keys(b"Bluetooth file", key, &[nonce, &(at as u32).to_le_bytes()])?;
        piece.iter_mut().zip(&pad).for_each(|(byte, pad)| *byte ^= pad);
        wipe(&mut pad);
    }
    Some(())
}

fn check(key: &[u8; KEY], said: &[u8]) -> Option<[u8; KEY]> {
    vault::keys(b"Bluetooth file is right", key, &[said])?.first_chunk().copied()
}

fn write(out: &mut [u8], parts: &[&[u8]]) {
    let mut at = 0;
    for part in parts {
        out[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
}

/// The file with `devices`. `nonce` is random and new each time.
pub fn seal<'a>(key: &[u8; KEY], nonce: [u8; NONCE], devices: impl Iterator<Item = &'a Known>) -> Option<[u8; BYTES]> {
    let mut file = [0; BYTES];
    file[0] = 1;
    file[1..1 + NONCE].copy_from_slice(&nonce);
    let body = &mut file[1 + NONCE..][..BODY];
    for (entry, known) in body.chunks_exact_mut(ENTRY).zip(devices) {
        let bond = &known.bond;
        let mark = THERE | if bond.proven { PROVEN } else { 0 } | if bond.identity.is_some() { IDENTITY } else { 0 };
        let (other, lasting) = bond.identity.unwrap_or_default();
        let name = known.name.as_str().as_bytes();
        let mut padded = [0; NAME_MAX];
        padded[..name.len()].copy_from_slice(name);
        write(entry, &[
            &[mark], &known.ours, &[name.len() as u8], &padded, &known.address.bytes, &[known.address.random.into()], &bond.key, &other,
            &lasting.bytes, &[lasting.random.into()],
        ]);
    }
    if turn(body, key, &nonce).is_none() {
        wipe(&mut file);
        return None;
    }
    let sum = check(key, &file[..BYTES - KEY])?;
    file[BYTES - KEY..].copy_from_slice(&sum);
    Some(file)
}

/// The devices in `file`; None if it was not made with this key, or changed.
pub fn open(key: &[u8; KEY], file: &[u8]) -> Option<[Option<Known>; KNOWN]> {
    let file: &[u8; BYTES] = file.try_into().ok()?;
    let (said, sum) = file.split_at(BYTES - KEY);
    if said[0] != 1 || !vault::same(&check(key, said)?, sum.try_into().ok()?) {
        return None;
    }
    let (nonce, sealed) = said[1..].split_at(NONCE);
    let mut body = [0; BODY];
    body.copy_from_slice(sealed);
    turn(&mut body, key, nonce)?;
    let mut devices = [None; KNOWN];
    for (device, entry) in devices.iter_mut().zip(body.chunks_exact(ENTRY)) {
        *device = read(entry);
    }
    wipe(&mut body);
    Some(devices)
}

fn read(entry: &[u8]) -> Option<Known> {
    let (&[mark], rest) = entry.split_first_chunk()?;
    let (&ours, rest) = rest.split_first_chunk()?;
    let (&[length], rest) = rest.split_first_chunk()?;
    let (name, rest) = rest.split_first_chunk::<NAME_MAX>()?;
    let (&address, rest) = rest.split_first_chunk()?;
    let (&key, rest) = rest.split_first_chunk()?;
    let (&other, rest) = rest.split_first_chunk()?;
    let &lasting = rest.first_chunk()?;
    let place = |[bytes @ .., random]: [u8; 7]| Address { bytes, random: random != 0 };
    (mark & THERE != 0).then_some(())?;
    let bond = Bond { key, proven: mark & PROVEN != 0, identity: (mark & IDENTITY != 0).then_some((other, place(lasting))) };
    Some(Known::kept(Name::new(name.get(..length.into())?), place(address), bond, ours))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn device(n: u8) -> Known {
        let address = |n| Address { bytes: [n; 6], random: n % 2 == 1 };
        let identity = (n % 3 == 0).then_some(([n ^ 0x55; 16], address(n + 1)));
        Known::kept(Name::new("klavye ığü".as_bytes()), address(n), Bond { key: [n; 16], proven: n % 2 == 0, identity }, [n + 9; 6])
    }

    fn told(known: &Known) -> (&str, Address, [u8; 16], bool, Option<([u8; 16], Address)>, [u8; 6]) {
        (known.name.as_str(), known.address, known.bond.key, known.bond.proven, known.bond.identity, known.ours)
    }

    #[test]
    fn devices_come_back_as_they_were() {
        let key = key(&[7; KEY]).unwrap();
        for count in 0..=KNOWN as u8 {
            let devices: Vec<Known> = (1..=count).map(device).collect();
            let file = seal(&key, [0x80 + count; NONCE], devices.iter()).unwrap();
            let opened = open(&key, &file).unwrap();
            assert_eq!(opened.iter().flatten().map(told).collect::<Vec<_>>(), devices.iter().map(told).collect::<Vec<_>>());
            for known in &devices {
                assert!(!file.windows(8).any(|piece| piece == &known.bond.key[..8]));
            }
        }
    }

    #[test]
    fn nobody_else_opens_or_changes_it() {
        let mine = key(&[7; KEY]).unwrap();
        let mut file = seal(&mine, [3; NONCE], [device(2)].iter()).unwrap();
        assert!(open(&key(&[8; KEY]).unwrap(), &file).is_none() && key(&[0; KEY]).is_none());
        for at in 0..BYTES {
            file[at] ^= 0x10;
            assert!(open(&mine, &file).is_none(), "{at}");
            file[at] ^= 0x10;
        }
        assert!(open(&mine, &file[1..]).is_none() && open(&mine, &file).is_some());
        // Two of the same devices have nothing in common.
        let again = seal(&mine, [4; NONCE], [device(2)].iter()).unwrap();
        assert!(!again.windows(8).any(|piece| file.windows(8).any(|other| other == piece)));
    }
}
