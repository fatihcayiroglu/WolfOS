//! Random numbers for programs (ADR-0462).
//!
//! RANDOM (82: buffer, length 1 to 256, 0) fills the buffer from the
//! kernel's generator and returns the length. Where the processor has no
//! source of random numbers it is -ENODEV: a program that needs a key must
//! not be handed one that can be guessed.
use crate::audio_service::UserMemory;

pub const SYS_RANDOM: u64 = 82;
pub const MAX_BYTES: usize = 256;

const EFAULT: u64 = -14i64 as u64;
const ENODEV: u64 = -19i64 as u64;
const EINVAL: u64 = -22i64 as u64;

/// Answer one call. `fill` is the generator: it fills all or says no.
pub fn call([at, length, more]: [u64; 3], fill: impl FnOnce(&mut [u8]) -> bool, memory: &mut (impl UserMemory + ?Sized)) -> u64 {
    if length == 0 || length > MAX_BYTES as u64 || more != 0 || at.checked_add(length).is_none() {
        return EINVAL;
    }
    let mut bytes = [0; MAX_BYTES];
    let bytes = &mut bytes[..length as usize];
    let answer = if !fill(bytes) {
        ENODEV
    } else if memory.write(at, bytes) {
        length
    } else {
        EFAULT
    };
    // They are the program's alone now.
    bytes.fill(0);
    core::hint::black_box(bytes);
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page(Vec<u8>);
    impl UserMemory for Page {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool { panic!("RANDOM reads nothing") }
        fn write(&mut self, at: u64, src: &[u8]) -> bool {
            let Some(to) = at.checked_sub(4096).and_then(|at| self.0.get_mut(at as usize..at as usize + src.len())) else { return false };
            to.copy_from_slice(src);
            true
        }
    }

    fn sevens(bytes: &mut [u8]) -> bool {
        bytes.fill(7);
        true
    }

    #[test]
    fn exactly_the_buffer_is_filled() {
        for length in [1, 32, 256] {
            let mut page = Page(vec![0; 512]);
            assert_eq!(call([4096 + 8, length, 0], sevens, &mut page), length);
            let end = 8 + length as usize;
            assert!(page.0[8..end].iter().all(|b| *b == 7) && page.0[..8].iter().chain(&page.0[end..]).all(|b| *b == 0));
        }
    }

    #[test]
    fn nothing_is_drawn_for_a_wrong_call_and_nothing_written_without_a_source() {
        for args in [[4096, 0, 0], [4096, 257, 0], [4096, u64::MAX, 0], [4096, 8, 1], [u64::MAX - 7, 8 + 1, 0]] {
            assert_eq!(call(args, |_| panic!("drawn for {args:?}"), &mut Page(vec![0; 512])), EINVAL);
        }
        let mut page = Page(vec![0; 512]);
        let half = |bytes: &mut [u8]| { bytes[0] = 7; false };
        assert_eq!(call([4096, 8, 0], half, &mut page), ENODEV);
        assert_eq!(call([4096 + 510, 8, 0], sevens, &mut page), EFAULT);
        assert_eq!(call([0, 8, 0], sevens, &mut page), EFAULT);
        assert!(page.0.iter().all(|b| *b == 0));
    }
}
