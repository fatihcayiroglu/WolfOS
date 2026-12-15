//! Assembles typed lines from a byte stream (a serial console), without
//! allocation.
//!
//! CR, LF and CRLF each end one line. Backspace (0x08) and DEL (0x7f)
//! remove the last byte. A line longer than the buffer, or one holding a
//! non-ASCII or other control byte, is reported as such once it ends,
//! never cut or passed on partly.
#![cfg_attr(not(test), allow(dead_code))]

#[derive(Debug, PartialEq, Eq)]
pub enum Line<'a> {
    /// Printable ASCII only.
    Text(&'a str),
    TooLong,
    NotAscii,
}

pub struct LineInput<const N: usize> {
    bytes: [u8; N],
    len: usize,
    too_long: bool,
    not_ascii: bool,
    skip_lf_after_cr: bool,
}

impl<const N: usize> Default for LineInput<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> LineInput<N> {
    pub const fn new() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
            too_long: false,
            not_ascii: false,
            skip_lf_after_cr: false,
        }
    }

    /// Feed one byte. Returns the line when this byte ends one.
    pub fn push(&mut self, byte: u8) -> Option<Line<'_>> {
        let after_cr = core::mem::replace(&mut self.skip_lf_after_cr, byte == b'\r');
        match byte {
            b'\n' if after_cr => None,
            b'\r' | b'\n' => {
                let (len, too_long, not_ascii) = (self.len, self.too_long, self.not_ascii);
                self.len = 0;
                self.too_long = false;
                self.not_ascii = false;
                Some(if not_ascii {
                    Line::NotAscii
                } else if too_long {
                    Line::TooLong
                } else {
                    // Only printable ASCII was stored.
                    Line::Text(core::str::from_utf8(&self.bytes[..len]).unwrap_or(""))
                })
            }
            // A spoiled line stays spoiled: its flag outlives any backspace.
            0x08 | 0x7f => {
                self.len = self.len.saturating_sub(1);
                None
            }
            b' '..=b'~' => {
                if self.len == N {
                    self.too_long = true;
                } else {
                    self.bytes[self.len] = byte;
                    self.len += 1;
                }
                None
            }
            _ => {
                self.not_ascii = true;
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Line, LineInput};

    fn lines<const N: usize>(input: &[u8]) -> Vec<String> {
        let mut reader = LineInput::<N>::new();
        let mut out = Vec::new();
        for &byte in input {
            if let Some(line) = reader.push(byte) {
                out.push(match line {
                    Line::Text(text) => format!("text:{text}"),
                    Line::TooLong => "too_long".into(),
                    Line::NotAscii => "not_ascii".into(),
                });
            }
        }
        out
    }

    #[test]
    fn cr_lf_and_crlf_each_end_one_line() {
        assert_eq!(
            lines::<16>(b"help\r\nstatus\rretry\nx\r\r\n"),
            ["text:help", "text:status", "text:retry", "text:x", "text:"]
        );
    }

    #[test]
    fn lf_lf_is_two_lines_but_cr_lf_is_one() {
        assert_eq!(lines::<16>(b"a\n\n"), ["text:a", "text:"]);
        assert_eq!(lines::<16>(b"a\r\nb\r\n"), ["text:a", "text:b"]);
    }

    #[test]
    fn backspace_and_delete_remove_the_last_byte() {
        assert_eq!(lines::<16>(b"statuz\x08s\r"), ["text:status"]);
        assert_eq!(lines::<16>(b"ab\x7f\x7f\x7fc\r"), ["text:c"]);
    }

    #[test]
    fn a_line_that_fills_the_buffer_is_kept_and_one_more_byte_is_too_long() {
        assert_eq!(lines::<4>(b"abcd\r"), ["text:abcd"]);
        assert_eq!(lines::<4>(b"abcde\rok\r"), ["too_long", "text:ok"]);
        // Backspace cannot turn an overlong line back into a short one.
        assert_eq!(lines::<4>(b"abcde\x08\r"), ["too_long"]);
    }

    #[test]
    fn non_ascii_and_control_bytes_spoil_the_line_only() {
        assert_eq!(lines::<16>("ç\rok\r".as_bytes()), ["not_ascii", "text:ok"]);
        assert_eq!(lines::<16>(b"a\tb\r\x1b[A\r"), ["not_ascii", "not_ascii"]);
        assert_eq!(lines::<16>(b"\x00help\r"), ["not_ascii"]);
    }

    #[test]
    fn nothing_is_returned_before_the_line_ends() {
        let mut reader = LineInput::<8>::new();
        for &byte in b"power of" {
            assert!(reader.push(byte).is_none());
        }
        assert_eq!(reader.push(b'\r'), Some(Line::Text("power of")));
    }
}
