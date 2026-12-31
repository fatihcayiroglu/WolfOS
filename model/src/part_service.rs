//! Large parts of the compatibility layers, which a program gets only when it
//! asks for them (ADR-0575).
//!
//! PART (107: number << 32 | offset, buffer, length) copies from one of them
//! as FONTS (95) does from the fonts, and answers alike. They are packed
//! (ADR-0562); whoever asks unpacks them in its own memory. As public as
//! WolfOS is, they may be read by every program.
use crate::audio_service::UserMemory;
use crate::font_service;

pub const SYS_PART: u64 = 107;
/// `gdiplus.dll` for programs of 64 and of 32 bits.
pub const PLUS: u64 = 0;
pub const PLUS_SHORT: u64 = 1;
pub const COUNT: usize = 2;

pub fn call([which, at, length]: [u64; 3], parts: &[&[u8]], memory: &mut (impl UserMemory + ?Sized)) -> u64 {
    let part = usize::try_from(which >> 32).ok().and_then(|n| parts.get(n)).copied();
    font_service::call([which & 0xffff_ffff, at, length], part, memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page([u8; 8]);
    impl UserMemory for Page {
        fn read(&mut self, _: u64, _: &mut [u8]) -> bool { panic!("PART reads nothing") }
        fn write(&mut self, at: u64, src: &[u8]) -> bool {
            self.0[at as usize..][..src.len()].copy_from_slice(src);
            true
        }
    }

    #[test]
    fn each_part_has_its_number() {
        let parts: [&[u8]; COUNT] = [b"sixty-four", b"thirty-two"];
        let mut page = Page([0; 8]);
        assert_eq!(call([PLUS_SHORT << 32, 0, 0], &parts, &mut page), 10);
        assert_eq!((call([PLUS << 32 | 6, 1, 7], &parts, &mut page), &page.0), (4, b"\0four\0\0\0"));
        assert_eq!((call([PLUS_SHORT << 32 | 7, 0, 3], &parts, &mut page), &page.0[..3]), (3, &b"two"[..]));
        // No such part, and an offset behind the end of one.
        assert_eq!(call([2 << 32, 0, 0], &parts, &mut page) as i64, -19);
        assert_eq!(call([u64::MAX, 0, 1], &parts, &mut page) as i64, -19);
        assert_eq!(call([11, 0, 1], &parts, &mut page) as i64, -22);
    }
}
