//! Bytes as 64 letters (RFC 4648), for `NSData` (ADR-0584).

use alloc::{string::String, vec::Vec};

const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// With `end` after so many letters each time, if not 0.
pub fn write(bytes: &[u8], width: usize, end: &str) -> String {
    let mut out = String::new();
    let mut count = 0;
    for three in bytes.chunks(3) {
        let all = three.iter().chain(&[0; 2]).take(3).fold(0u32, |sum, &byte| sum << 8 | u32::from(byte));
        for n in 0..4 {
            if width != 0 && count == width {
                out.push_str(end);
                count = 0;
            }
            out.push(if n <= three.len() { LETTERS[(all >> (18 - 6 * n) & 63) as usize].into() } else { '=' });
            count += 1;
        }
    }
    out
}
/// `loosely` goes over what is no such letter.
pub fn read(text: &[u8], loosely: bool) -> Option<Vec<u8>> {
    let (mut out, mut all, mut count, mut ends) = (Vec::new(), 0u32, 0, 0);
    for &byte in text {
        if let Some(six) = LETTERS.iter().position(|&letter| letter == byte) {
            if ends != 0 {
                return None;
            }
            (all, count) = (all << 6 | six as u32, count + 1);
            if count % 4 == 0 {
                out.extend(&all.to_be_bytes()[1..]);
            }
        } else if byte == b'=' {
            ends += 1;
        } else if !loosely {
            return None;
        }
    }
    match (count % 4, ends) {
        (0, 0) => {}
        (2, 2) => out.push((all >> 4) as u8),
        (3, 1) => out.extend(&(all >> 2).to_be_bytes()[2..]),
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_come_back_from_their_letters() {
        for (bytes, text) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg=="), ("fooba", "Zm9vYmE="), ("foobar", "Zm9vYmFy")] {
            assert_eq!(write(bytes.as_bytes(), 0, ""), text);
            assert_eq!(read(text.as_bytes(), false).as_deref(), Some(bytes.as_bytes()));
        }
        assert_eq!(write(&[0xfb; 6], 4, "\r\n"), "+/v7\r\n+/v7");
        assert_eq!((read(b"+/v7\r\n+/v7", false), read(b"+/v7\r\n+/v7", true).as_deref()), (None, Some(&[0xfb; 6][..])));
        for wrong in ["Zg", "Zg=", "Z===", "Zg==Zg==", "Zm9v="] {
            assert_eq!(read(wrong.as_bytes(), true), None, "{wrong}");
        }
    }
}
