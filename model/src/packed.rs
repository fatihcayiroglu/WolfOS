//! Programs packed inside the kernel (ADR-0546), unpacked at one go before one
//! is first used. `build/pack.rs` packs them.
//!
//! First how many bytes there will be, in four bytes. Then pieces: a byte with
//! two counts, letters as they are, how far back to look, and how many bytes to
//! take from there, at least four. A count of fifteen goes on in the next bytes,
//! up to one that is not 255. The last piece ends after its letters. It packs
//! less than DEFLATE, and is unpacked many times as fast.

/// How many bytes `packed` will be.
pub const fn length(packed: &[u8]) -> usize {
    if packed.len() < 4 {
        return 0;
    }
    u32::from_le_bytes([packed[0], packed[1], packed[2], packed[3]]) as usize
}

/// A count that began with `first`; its other bytes are taken off `from`.
fn count(first: u8, from: &mut &[u8]) -> Option<usize> {
    let mut all = usize::from(first);
    if first == 15 {
        loop {
            let (&next, rest) = from.split_first()?;
            *from = rest;
            all = all.checked_add(next.into())?;
            if next != 255 {
                break;
            }
        }
    }
    Some(all)
}

/// Unpack `packed` into `to`, which has to be exactly as long as `length` says.
/// `None` if it is damaged; then `to` holds anything.
pub fn unpack(packed: &[u8], to: &mut [u8]) -> Option<()> {
    if packed.len() < 4 || length(packed) != to.len() {
        return None;
    }
    let mut from = &packed[4..];
    let mut at = 0;
    loop {
        let (&counts, rest) = from.split_first()?;
        from = rest;
        let letters = count(counts >> 4, &mut from)?;
        let (plain, rest) = from.split_at_checked(letters)?;
        to.get_mut(at..)?.get_mut(..letters)?.copy_from_slice(plain);
        (at, from) = (at + letters, rest);
        if from.is_empty() {
            return (at == to.len()).then_some(());
        }
        let (back, rest) = from.split_first_chunk::<2>()?;
        from = rest;
        let back = usize::from(u16::from_le_bytes(*back));
        let mut left = count(counts & 15, &mut from)?.checked_add(4)?;
        if back == 0 || back > at || left > to.len() - at {
            return None;
        }
        // What is taken may reach into what it makes: then it repeats.
        let start = at - back;
        while left > 0 {
            let some = left.min(at - start);
            to.copy_within(start..start + some, at);
            (at, left) = (at + some, left - some);
        }
    }
}

#[cfg(test)]
#[path = "../../build/pack.rs"]
mod packer;

#[cfg(test)]
mod tests {
    use super::packer::pack;
    use super::{length, unpack};

    fn whole(bytes: &[u8]) -> usize {
        let packed = pack(bytes);
        assert_eq!(length(&packed), bytes.len());
        let mut to = vec![0xaa; bytes.len()];
        assert_eq!(unpack(&packed, &mut to), Some(()));
        assert!(to == bytes);
        packed.len()
    }

    /// Bytes that repeat now and then.
    fn mixed(count: usize) -> Vec<u8> {
        let mut state = 1u32;
        let mut all: Vec<u8> = Vec::new();
        while all.len() < count {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let (kind, n) = (state >> 28, (state >> 16) as usize % 300);
            if kind < 8 && all.len() > n {
                let from = all.len() - n - 1;
                (0..n).for_each(|i| all.push(all[from + i]));
            } else {
                all.extend((0..n as u32 / 8).map(|i| (state.rotate_left(i) ^ i) as u8));
            }
        }
        all.truncate(count);
        all
    }

    #[test]
    fn what_was_packed_comes_back() {
        for count in (0..300).chain([4096, 65_535, 65_536, 65_540, 300_000]) {
            whole(&mixed(count));
            assert!(whole(&vec![7; count]) < 24 + count / 200);
        }
        let all = mixed(200_000);
        assert!(whole(&all) < all.len() / 2);
        // The same again, but farther back than can be said.
        whole(&[&all[..], &all[..]].concat());
    }

    #[test]
    fn what_is_damaged_is_refused_or_ends() {
        let bytes = mixed(3000);
        let packed = pack(&bytes);
        let mut to = vec![0; bytes.len()];
        for at in 0..packed.len() {
            assert_eq!(unpack(&packed[..at], &mut to), None, "{at}");
            for flip in [1, 0x10, 0x80, 0xff] {
                let mut other = packed.clone();
                other[at] ^= flip;
                unpack(&other, &mut to);
            }
        }
        assert_eq!(unpack(&packed, &mut to[1..]), None);
        assert_eq!(unpack(&[1, 0, 0, 0, 0x00, 0, 0], &mut [0; 1]), None, "from before the first");
        assert_eq!(unpack(&[], &mut []), None);
    }
}
