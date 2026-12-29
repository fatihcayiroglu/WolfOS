//! The fonts WolfOS starts with, for programs (ADR-0517).
//!
//! FONTS (95: offset, buffer, length) copies that part of the start-up
//! medium's collection of TrueType fonts (ADR-0447) and returns how many bytes
//! it was, fewer at its end; at most `MOST` at once. With a length of 0 it is
//! the size of the whole. Everything in it is as public as WolfOS is, so every
//! program may read it. Without fonts it is -ENODEV.
use crate::audio_service::UserMemory;

pub const SYS_FONTS: u64 = 95;
pub const MOST: u64 = 64 * 1024;

const EFAULT: u64 = -14i64 as u64;
const ENODEV: u64 = -19i64 as u64;
const EINVAL: u64 = -22i64 as u64;
/// What one copy to a program moves (`user_copy`).
const COPY: usize = 256;

pub fn call([offset, at, length]: [u64; 3], fonts: Option<&[u8]>, memory: &mut (impl UserMemory + ?Sized)) -> u64 {
    let Some(fonts) = fonts else { return ENODEV };
    if length == 0 {
        return if offset == 0 && at == 0 { fonts.len() as u64 } else { EINVAL };
    }
    if length > MOST || offset > fonts.len() as u64 || at.checked_add(length).is_none() {
        return EINVAL;
    }
    let rest = &fonts[offset as usize..];
    let part = &rest[..rest.len().min(length as usize)];
    for (n, piece) in part.chunks(COPY).enumerate() {
        if !memory.write(at + (n * COPY) as u64, piece) {
            return EFAULT;
        }
    }
    part.len() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page(Vec<u8>);
    impl UserMemory for Page {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool { panic!("FONTS reads nothing") }
        fn write(&mut self, at: u64, src: &[u8]) -> bool {
            assert!(src.len() <= COPY);
            let Some(to) = at.checked_sub(4096).and_then(|at| self.0.get_mut(at as usize..at as usize + src.len())) else { return false };
            to.copy_from_slice(src);
            true
        }
    }

    #[test]
    fn any_part_is_copied_and_nothing_past_the_end() {
        let fonts: Vec<u8> = (0..1000u32).map(|n| (n % 251) as u8 + 1).collect();
        assert_eq!(call([0, 0, 0], Some(&fonts), &mut Page(vec![])), 1000);
        for (offset, length, want) in [(0, 600, 600), (700, 600, 300), (999, 1, 1), (1000, 5, 0)] {
            let mut page = Page(vec![0; 700]);
            assert_eq!(call([offset, 4096, length], Some(&fonts), &mut page), want);
            let (from, count) = (offset as usize, want as usize);
            assert!(page.0[..count] == fonts[from..from + count] && page.0[count..].iter().all(|&b| b == 0));
        }
    }

    #[test]
    fn a_wrong_call_is_refused() {
        let fonts = [1u8; 600];
        let mut page = Page(vec![0; 300]);
        for args in [[601, 4096, 1], [u64::MAX, 4096, 1], [0, 4096, MOST + 1], [0, u64::MAX, 2], [1, 0, 0], [0, 4096, 0]] {
            assert_eq!(call(args, Some(&fonts), &mut page), EINVAL);
        }
        assert_eq!(call([0, 4096, 1], None, &mut page), ENODEV);
        assert_eq!(call([0, 0, 0], None, &mut page), ENODEV);
        assert_eq!(call([0, 0, 1], Some(&fonts), &mut page), EFAULT);
        assert_eq!(call([0, 4096, 400], Some(&fonts), &mut page), EFAULT, "a part of it may be written");
    }
}
