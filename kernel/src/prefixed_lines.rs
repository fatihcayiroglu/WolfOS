//! Line-buffered `fmt::Write` adapter that prints each finished line with a
//! fixed prefix, so multi-line text (such as the Recovery explanation) can
//! go to the serial console as machine-checkable, one-per-line records.
//!
//! No allocation. A line that does not fit the buffer, or that holds
//! non-ASCII or control characters, is an error: text is never cut or
//! rewritten silently.
#![cfg_attr(not(test), allow(dead_code))]

/// Collects `fmt` output and hands each finished line, with its prefix and
/// newline, to `emit`. A line longer than the buffer, or non-ASCII or
/// control text, is an error, never silently cut.
pub struct PrefixedLines<'a, const N: usize, F: FnMut(&str)> {
    prefix: &'a str,
    line: [u8; N],
    len: usize,
    emit: F,
    /// Lines handed to `emit` so far.
    pub lines: usize,
}

impl<'a, const N: usize, F: FnMut(&str)> PrefixedLines<'a, N, F> {
    pub const fn new(prefix: &'a str, emit: F) -> Self {
        Self { prefix, line: [0; N], len: 0, emit, lines: 0 }
    }

    /// True if no partial line is left over.
    pub const fn finished(&self) -> bool {
        self.len == 0
    }
}

impl<const N: usize, F: FnMut(&str)> core::fmt::Write for PrefixedLines<'_, N, F> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        for byte in text.bytes() {
            if byte == b'\n' {
                let line = core::str::from_utf8(&self.line[..self.len])
                    .map_err(|_| core::fmt::Error)?;
                (self.emit)(self.prefix);
                (self.emit)(line);
                (self.emit)("\n");
                self.len = 0;
                self.lines += 1;
            } else if !byte.is_ascii() || byte.is_ascii_control() || self.len == N {
                return Err(core::fmt::Error);
            } else {
                self.line[self.len] = byte;
                self.len += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::PrefixedLines;
    use core::fmt::Write;

    fn run<const N: usize>(text: &str) -> (Result<(), core::fmt::Error>, String, usize, bool) {
        let mut out = String::new();
        let (result, lines, finished) = {
            let mut writer = PrefixedLines::<N, _>::new("P ", |t: &str| out.push_str(t));
            let result = writer.write_str(text);
            (result, writer.lines, writer.finished())
        };
        (result, out, lines, finished)
    }

    #[test]
    fn prefixes_each_finished_line() {
        let (result, out, lines, finished) = run::<16>("one\ntwo\n");
        assert_eq!(result, Ok(()));
        assert_eq!(out, "P one\nP two\n");
        assert_eq!(lines, 2);
        assert!(finished);
    }

    #[test]
    fn keeps_a_partial_line_until_its_newline() {
        let mut out = String::new();
        {
            let mut writer = PrefixedLines::<16, _>::new("P ", |t: &str| out.push_str(t));
            write!(writer, "a{}", 7).unwrap();
            assert!(!writer.finished());
            assert_eq!(writer.lines, 0);
            writer.write_str("b\n").unwrap();
            assert!(writer.finished());
            assert_eq!(writer.lines, 1);
        }
        assert_eq!(out, "P a7b\n");
    }

    #[test]
    fn unfinished_text_is_reported_not_printed() {
        let (result, out, lines, finished) = run::<16>("done\nhalf");
        assert_eq!(result, Ok(()));
        assert_eq!(out, "P done\n");
        assert_eq!(lines, 1);
        assert!(!finished);
    }

    #[test]
    fn a_line_that_exactly_fills_the_buffer_is_kept_whole() {
        let (result, out, _, _) = run::<4>("abcd\n");
        assert_eq!(result, Ok(()));
        assert_eq!(out, "P abcd\n");
    }

    #[test]
    fn a_line_longer_than_the_buffer_is_an_error() {
        let (result, out, lines, _) = run::<4>("abcde\n");
        assert_eq!(result, Err(core::fmt::Error));
        assert_eq!(out, "");
        assert_eq!(lines, 0);
    }

    #[test]
    fn non_ascii_and_control_characters_are_errors() {
        assert_eq!(run::<16>("ça\n").0, Err(core::fmt::Error));
        assert_eq!(run::<16>("a\rb\n").0, Err(core::fmt::Error));
        assert_eq!(run::<16>("a\tb\n").0, Err(core::fmt::Error));
    }

    #[test]
    fn an_empty_line_still_carries_the_prefix() {
        let (result, out, lines, _) = run::<4>("\n");
        assert_eq!(result, Ok(()));
        assert_eq!(out, "P \n");
        assert_eq!(lines, 1);
    }
}
