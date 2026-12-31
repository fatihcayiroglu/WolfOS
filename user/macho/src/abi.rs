//! Darwin's numbers and records beside Linux'.

/// Numbers for what can go wrong: the same up to 34, but for one.
pub mod errno {
    pub const EPERM: i32 = 1;
    pub const ENOENT: i32 = 2;
    pub const ESRCH: i32 = 3;
    pub const EINTR: i32 = 4;
    pub const EIO: i32 = 5;
    pub const EBADF: i32 = 9;
    pub const EDEADLK: i32 = 11;
    pub const ENOMEM: i32 = 12;
    pub const EFAULT: i32 = 14;
    pub const EBUSY: i32 = 16;
    pub const EINVAL: i32 = 22;
    pub const ENOTTY: i32 = 25;
    pub const EDOM: i32 = 33;
    pub const ERANGE: i32 = 34;
    pub const EAGAIN: i32 = 35;
    pub const ECANCELED: i32 = 89;
    pub const ENOTSUP: i32 = 45;
    pub const ETIMEDOUT: i32 = 60;
    pub const ENAMETOOLONG: i32 = 63;
    pub const ENOSYS: i32 = 78;
    pub const EOVERFLOW: i32 = 84;
    pub const EILSEQ: i32 = 92;
}

/// Linux', Darwin's, and what Darwin says about it.
const ERRORS: [(i32, i32, &str); 80] = [
    (1, 1, "Operation not permitted"),
    (2, 2, "No such file or directory"),
    (3, 3, "No such process"),
    (4, 4, "Interrupted system call"),
    (5, 5, "Input/output error"),
    (6, 6, "Device not configured"),
    (7, 7, "Argument list too long"),
    (8, 8, "Exec format error"),
    (9, 9, "Bad file descriptor"),
    (10, 10, "No child processes"),
    (11, 35, "Resource temporarily unavailable"),
    (12, 12, "Cannot allocate memory"),
    (13, 13, "Permission denied"),
    (14, 14, "Bad address"),
    (15, 15, "Block device required"),
    (16, 16, "Resource busy"),
    (17, 17, "File exists"),
    (18, 18, "Cross-device link"),
    (19, 19, "Operation not supported by device"),
    (20, 20, "Not a directory"),
    (21, 21, "Is a directory"),
    (22, 22, "Invalid argument"),
    (23, 23, "Too many open files in system"),
    (24, 24, "Too many open files"),
    (25, 25, "Inappropriate ioctl for device"),
    (26, 26, "Text file busy"),
    (27, 27, "File too large"),
    (28, 28, "No space left on device"),
    (29, 29, "Illegal seek"),
    (30, 30, "Read-only file system"),
    (31, 31, "Too many links"),
    (32, 32, "Broken pipe"),
    (33, 33, "Numerical argument out of domain"),
    (34, 34, "Result too large"),
    (35, 11, "Resource deadlock avoided"),
    (36, 63, "File name too long"),
    (37, 77, "No locks available"),
    (38, 78, "Function not implemented"),
    (39, 66, "Directory not empty"),
    (40, 62, "Too many levels of symbolic links"),
    (42, 91, "No message of desired type"),
    (43, 90, "Identifier removed"),
    (61, 96, "No message available on STREAM"),
    (62, 101, "STREAM ioctl timeout"),
    (71, 100, "Protocol error"),
    (72, 95, "EMULTIHOP (Reserved)"),
    (74, 94, "Bad message"),
    (75, 84, "Value too large to be stored in data type"),
    (84, 92, "Illegal byte sequence"),
    (87, 68, "Too many users"),
    (88, 38, "Socket operation on non-socket"),
    (89, 39, "Destination address required"),
    (90, 40, "Message too long"),
    (91, 41, "Protocol wrong type for socket"),
    (92, 42, "Protocol not available"),
    (93, 43, "Protocol not supported"),
    (94, 44, "Socket type not supported"),
    (95, 45, "Operation not supported"),
    (96, 46, "Protocol family not supported"),
    (97, 47, "Address family not supported by protocol family"),
    (98, 48, "Address already in use"),
    (99, 49, "Can't assign requested address"),
    (100, 50, "Network is down"),
    (101, 51, "Network is unreachable"),
    (102, 52, "Network dropped connection on reset"),
    (103, 53, "Software caused connection abort"),
    (104, 54, "Connection reset by peer"),
    (105, 55, "No buffer space available"),
    (106, 56, "Socket is already connected"),
    (107, 57, "Socket is not connected"),
    (108, 58, "Can't send after socket shutdown"),
    (109, 59, "Too many references: can't splice"),
    (110, 60, "Operation timed out"),
    (111, 61, "Connection refused"),
    (112, 64, "Host is down"),
    (113, 65, "No route to host"),
    (114, 37, "Operation already in progress"),
    (115, 36, "Operation now in progress"),
    (116, 70, "Stale NFS file handle"),
    (122, 69, "Disc quota exceeded"),
];

/// Darwin's number for Linux'; one that Darwin has not is an error of the device.
pub fn errno(linux: i32) -> i32 {
    ERRORS.iter().find(|e| e.0 == linux).map_or(errno::EIO, |e| e.1)
}
pub fn message(darwin: i32) -> Option<&'static str> {
    if darwin == 0 {
        return Some("Undefined error: 0");
    }
    ERRORS.iter().find(|e| e.1 == darwin).map(|e| e.2)
}

/// Darwin's signals; Linux' are in the same places.
const SIGNALS: [(u32, u32, &str); 29] = [
    (1, 1, "Hangup"),
    (2, 2, "Interrupt"),
    (3, 3, "Quit"),
    (4, 4, "Illegal instruction"),
    (5, 5, "Trace/BPT trap"),
    (6, 6, "Abort trap"),
    (8, 8, "Floating point exception"),
    (9, 9, "Killed"),
    (10, 7, "Bus error"),
    (11, 11, "Segmentation fault"),
    (12, 31, "Bad system call"),
    (13, 13, "Broken pipe"),
    (14, 14, "Alarm clock"),
    (15, 15, "Terminated"),
    (16, 23, "Urgent I/O condition"),
    (17, 19, "Suspended (signal)"),
    (18, 20, "Suspended"),
    (19, 18, "Continued"),
    (20, 17, "Child exited"),
    (21, 21, "Stopped (tty input)"),
    (22, 22, "Stopped (tty output)"),
    (23, 29, "I/O possible"),
    (24, 24, "Cputime limit exceeded"),
    (25, 25, "Filesize limit exceeded"),
    (26, 26, "Virtual timer expired"),
    (27, 27, "Profiling timer expired"),
    (28, 28, "Window size changes"),
    (30, 10, "User defined signal 1"),
    (31, 12, "User defined signal 2"),
];

pub fn signal_to_linux(darwin: u32) -> Option<u32> {
    SIGNALS.iter().find(|s| s.0 == darwin).map(|s| s.1)
}
/// 0 for one that Darwin has not.
pub fn signal_from_linux(linux: u32) -> u32 {
    SIGNALS.iter().find(|s| s.1 == linux).map_or(0, |s| s.0)
}
pub fn signal_text(darwin: u32) -> Option<&'static str> {
    SIGNALS.iter().find(|s| s.0 == darwin).map(|s| s.2)
}
/// A set of signals: bit `s - 1` is signal `s`.
pub fn set_to_linux(set: u32) -> u64 {
    SIGNALS.iter().filter(|s| set & 1 << (s.0 - 1) != 0).fold(0, |all, s| all | 1 << (s.1 - 1))
}
pub fn set_from_linux(set: u64) -> u32 {
    SIGNALS.iter().filter(|s| set & 1 << (s.1 - 1) != 0).fold(0, |all, s| all | 1 << (s.0 - 1))
}
/// How a process ended, as `wait` tells it.
pub fn status(linux: u32) -> u32 {
    match linux & 0x7f {
        0 => linux,
        signal => linux & !0x7f | signal_from_linux(signal),
    }
}

/// `open`'s: Darwin's flag, Linux'.
const OPEN: [(u32, u32); 10] = [
    (0x4, 0x800),
    (0x8, 0x400),
    (0x80, 0x10_1000),
    (0x100, 0x2_0000),
    (0x200, 0x40),
    (0x400, 0x200),
    (0x800, 0x80),
    (0x2_0000, 0x100),
    (0x10_0000, 0x1_0000),
    (0x100_0000, 0x8_0000),
];
/// Those for locks and events change nothing that is seen here.
const IDLE: u32 = 0x40 | 0x8000;
const LARGE: u32 = 0x8000;

/// None if there is one Linux knows nothing of.
pub fn open_to_linux(darwin: u32) -> Option<u32> {
    let known = OPEN.iter().fold(3 | IDLE, |all, f| all | f.0);
    (darwin & !known == 0).then(|| OPEN.iter().filter(|f| darwin & f.0 != 0).fold(darwin & 3, |all, f| all | f.1))
}
pub fn open_from_linux(linux: u32) -> u32 {
    let linux = linux & !LARGE;
    OPEN.iter().filter(|f| linux & f.1 == f.1).fold(linux & 3, |all, f| all | f.0)
}

/// `struct termios`: what a terminal does with what is typed and written, and
/// Linux', which has fewer keys in another order.
pub const TERMIOS: usize = 72;
pub const TERMIOS_LINUX: usize = 36;
/// Of input, output and lines. Those of the hardware are Linux' moved by four.
const TYPED: [(u32, u32); 14] = [
    (1, 1), (2, 2), (4, 4), (8, 8), (0x10, 0x10), (0x20, 0x20), (0x40, 0x40), (0x80, 0x80), (0x100, 0x100),
    (0x200, 0x400), (0x400, 0x1000), (0x800, 0x800), (0x2000, 0x2000), (0x4000, 0x4000),
];
const WRITTEN: [(u32, u32); 6] = [(1, 1), (2, 4), (4, 0x1800), (0x10, 8), (0x20, 0x10), (0x40, 0x20)];
const LINES: [(u32, u32); 13] = [
    (1, 0x800), (2, 0x10), (4, 0x20), (8, 8), (0x10, 0x40), (0x20, 0x400), (0x40, 0x200), (0x80, 1), (0x100, 2), (0x400, 0x8000),
    (0x40_0000, 0x100), (0x2000_0000, 0x4000), (0x8000_0000, 0x80),
];
/// Where Linux has each of Darwin's keys.
const KEYS: [usize; 18] = [4, 11, 16, 2, 14, 3, 12, 18, 0, 1, 10, 17, 8, 9, 15, 13, 6, 5];
/// How many bytes, and how long: numbers, no keys.
const NUMBERS: [usize; 2] = [16, 17];
const HARDWARE: u32 = 0xff00;
/// 38400, which nobody measures.
const SPEED: u32 = 0o17;

pub fn termios_to_linux(darwin: &[u8; TERMIOS]) -> [u8; TERMIOS_LINUX] {
    let flags = |n: usize, table: &[(u32, u32)]| {
        let is = u32::from_le_bytes([darwin[n * 8], darwin[n * 8 + 1], darwin[n * 8 + 2], darwin[n * 8 + 3]]);
        table.iter().filter(|f| is & f.0 != 0).fold(0, |all, f| all | f.1)
    };
    let hardware = u32::from_le_bytes([darwin[16], darwin[17], darwin[18], darwin[19]]);
    let mut linux = [0; TERMIOS_LINUX];
    for (n, word) in [flags(0, &TYPED), flags(1, &WRITTEN), (hardware & HARDWARE) >> 4 | SPEED, flags(3, &LINES)].into_iter().enumerate() {
        linux[n * 4..n * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    for (own, &at) in KEYS.iter().enumerate() {
        let key = darwin[32 + own];
        // No key is 255 here and 0 there.
        linux[17 + at] = if key == 0xff && !NUMBERS.contains(&own) { 0 } else { key };
    }
    linux
}

pub fn termios(linux: &[u8; TERMIOS_LINUX]) -> [u8; TERMIOS] {
    let word = |n: usize| u32::from_le_bytes([linux[n * 4], linux[n * 4 + 1], linux[n * 4 + 2], linux[n * 4 + 3]]);
    let flags = |n: usize, table: &[(u32, u32)]| table.iter().filter(|f| word(n) & f.1 == f.1).fold(0, |all, f| all | f.0);
    let mut darwin = [0; TERMIOS];
    for (n, word) in [flags(0, &TYPED), flags(1, &WRITTEN), word(2) << 4 & HARDWARE, flags(3, &LINES)].into_iter().enumerate() {
        darwin[n * 8..n * 8 + 4].copy_from_slice(&word.to_le_bytes());
    }
    for (own, &at) in KEYS.iter().enumerate() {
        let key = linux[17 + at];
        darwin[32 + own] = if key == 0 && !NUMBERS.contains(&own) { 0xff } else { key };
    }
    for at in [56, 64] {
        darwin[at..at + 4].copy_from_slice(&38400u32.to_le_bytes());
    }
    darwin
}

/// `mmap`'s.
pub fn map_to_linux(darwin: u32) -> Option<u32> {
    // Shared, private, fixed; without swap, for a just-in-time compiler: nothing
    // that is seen.
    let (same, anonymous, idle) = (0x13, 0x1000, 0x40 | 0x800);
    (darwin & !(same | anonymous | idle) == 0).then_some(darwin & same | if darwin & anonymous != 0 { 0x20 } else { 0 })
}

pub const STAT: usize = 144;
/// Linux' `stat` as Darwin's with long file numbers.
pub fn stat(linux: &[u8; STAT]) -> [u8; STAT] {
    let long = |at: usize| u64::from_le_bytes(linux[at..at + 8].try_into().unwrap_or([0; 8]));
    let word = |at: usize| u32::from_le_bytes(linux[at..at + 4].try_into().unwrap_or([0; 4]));
    let mut out = [0; STAT];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &(long(0) as u32).to_le_bytes());
    put(4, &(word(24) as u16).to_le_bytes());
    put(6, &(long(16) as u16).to_le_bytes());
    put(8, &long(8).to_le_bytes());
    put(16, &word(28).to_le_bytes());
    put(20, &word(32).to_le_bytes());
    put(24, &(long(40) as u32).to_le_bytes());
    // Read, written, changed; when it was made is not known: not after either.
    for (to, from) in [(32, 72), (48, 88), (64, 104), (80, 88)] {
        put(to, &long(from).to_le_bytes());
        put(to + 8, &long(from + 8).to_le_bytes());
    }
    put(96, &long(48).to_le_bytes());
    put(104, &long(64).to_le_bytes());
    put(112, &(long(56) as u32).to_le_bytes());
    out
}

pub const STATFS: usize = 2168;
/// Linux' `statfs` as Darwin's with long file numbers: `at` is where the volume is.
pub fn statfs(linux: &[u8; 120], at: &[u8]) -> [u8; STATFS] {
    let long = |at: usize| u64::from_le_bytes(linux[at..at + 8].try_into().unwrap_or([0; 8]));
    let mut out = [0; STATFS];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &(long(8) as u32).to_le_bytes());
    put(4, &(long(8) as u32).to_le_bytes());
    // Blocks: all, free, free for this one; files, and room for how many.
    for n in 0..5 {
        put(8 + n * 8, &long(16 + n * 8).to_le_bytes());
    }
    put(48, &long(56).to_le_bytes());
    // MNT_LOCAL, and MNT_RDONLY for what is only read.
    put(64, &(0x1000 | (long(80) as u32 & 1)).to_le_bytes());
    put(72, b"wolffs");
    let at = &at[..at.len().min(1023)];
    put(88, at);
    put(1112, b"wolffs");
    out
}
pub const STATVFS: usize = 64;
/// The same as Darwin's `statvfs`, whose numbers of blocks have 32 bits.
pub fn statvfs(linux: &[u8; 120]) -> [u8; STATVFS] {
    let long = |at: usize| u64::from_le_bytes(linux[at..at + 8].try_into().unwrap_or([0; 8]));
    let mut out = [0; STATVFS];
    let mut put = |at: usize, bytes: &[u8]| out[at..at + bytes.len()].copy_from_slice(bytes);
    for (to, from) in [(0, 8), (8, 72), (40, 56), (56, 64)] {
        put(to, &long(from).to_le_bytes());
    }
    for (to, from) in [(16, 16), (20, 24), (24, 32), (28, 40), (32, 48), (36, 48)] {
        put(to, &u32::try_from(long(from)).unwrap_or(u32::MAX).to_le_bytes());
    }
    put(48, &(long(80) & 1).to_le_bytes());
    out
}

/// The classes of the first 128 characters, as `<ctype.h>` has them: letter,
/// control, digit, visible, small, mark, white, large, hexadecimal, blank.
pub fn class(c: u8) -> u32 {
    if !c.is_ascii() {
        return 0;
    }
    [
        (0x100, c.is_ascii_alphabetic()),
        (0x200, c.is_ascii_control()),
        (0x400, c.is_ascii_digit()),
        (0x800, c.is_ascii_graphic()),
        (0x1000, c.is_ascii_lowercase()),
        (0x2000, c.is_ascii_punctuation()),
        (0x4000, matches!(c, b' ' | 9..=13)),
        (0x8000, c.is_ascii_uppercase()),
        (0x1_0000, c.is_ascii_hexdigit()),
        (0x2_0000, matches!(c, b' ' | b'\t')),
        (0x4_0000, matches!(c, b' '..=b'~')),
    ]
    .iter()
    .filter(|class| class.1)
    .fold(0, |all, class| all | class.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn a_terminal_is_set_as_on_the_other_system() {
        // Linux' first settings and what macOS calls the same.
        let mut linux = [0u8; TERMIOS_LINUX];
        linux[..16].copy_from_slice(&[0, 0x45, 0, 0, 5, 0, 0, 0, 0xbf, 8, 0, 0, 0x3b, 0x8a, 0, 0]);
        linux[17..36].copy_from_slice(&[3, 28, 127, 21, 4, 0, 1, 0, 17, 19, 26, 0, 18, 15, 23, 22, 0, 0, 0]);
        let darwin = termios(&linux);
        let word = |n: usize| u64::from_le_bytes(darwin[n * 8..n * 8 + 8].try_into().unwrap());
        // ICRNL, IXON, IUTF8; OPOST, ONLCR; CS8, CREAD, CLOCAL; ECHOKE, ECHOE,
        // ECHOK, ECHO, ECHOCTL, ISIG, ICANON, IEXTEN.
        assert_eq!([word(0), word(1), word(2), word(3)], [0x4300, 3, 0x8b00, 0x5cf]);
        assert_eq!(darwin[32..52], [4, 255, 255, 127, 23, 21, 18, 255, 3, 28, 26, 255, 17, 19, 22, 15, 1, 0, 0, 0]);
        assert_eq!((word(7), word(8)), (38400, 38400));
        assert_eq!(termios_to_linux(&darwin), linux);
        let mut raw = darwin;
        (raw[24], raw[25], raw[8], raw[48], raw[49]) = (0, 0, 0, 0, 5);
        let raw = termios_to_linux(&raw);
        assert_eq!((&raw[4..8], &raw[12..16], raw[17 + 6], raw[17 + 5]), (&[0; 4][..], &[0; 4][..], 0, 5));
    }

    #[test]
    fn no_number_is_there_twice() {
        for count in [ERRORS.iter().map(|e| e.0).collect::<BTreeSet<_>>().len(), ERRORS.iter().map(|e| e.1).collect::<BTreeSet<_>>().len()] {
            assert_eq!(count, ERRORS.len());
        }
        for count in [SIGNALS.iter().map(|e| e.0).collect::<BTreeSet<_>>().len(), SIGNALS.iter().map(|e| e.1).collect::<BTreeSet<_>>().len()] {
            assert_eq!(count, SIGNALS.len());
        }
        assert_eq!([errno(11), errno(110), errno(38), errno(2), errno(999)], [errno::EAGAIN, errno::ETIMEDOUT, errno::ENOSYS, errno::ENOENT, errno::EIO]);
        assert_eq!(message(errno::EAGAIN), Some("Resource temporarily unavailable"));
        assert_eq!(message(1000), None);
    }

    #[test]
    fn signals_and_flags_go_both_ways() {
        for darwin in 1..32 {
            if let Some(linux) = signal_to_linux(darwin) {
                assert_eq!(signal_from_linux(linux), darwin);
                assert_eq!(set_from_linux(set_to_linux(1 << (darwin - 1))), 1 << (darwin - 1));
            }
        }
        assert_eq!(signal_to_linux(29), None);
        // Killed by SIGBUS, with a core; ended with 3.
        assert_eq!((status(0x87), status(0x300)), (0x8a, 0x300));
        for flag in OPEN {
            assert_eq!(open_from_linux(open_to_linux(flag.0 | 1).unwrap()), flag.0 | 1);
        }
        assert_eq!(open_to_linux(0x601), Some(0x241));
        assert_eq!((open_to_linux(0x4000_0000), open_from_linux(0x8402)), (None, 0xa));
        assert_eq!((map_to_linux(0x1002), map_to_linux(0x12), map_to_linux(0x8_0000)), (Some(0x22), Some(0x12), None));
    }

    #[test]
    fn a_stat_is_another() {
        let mut linux = [0; STAT];
        for (at, value) in [(0, 5u64), (8, 0x1234_5678_9abc), (16, 1), (24, 0o100644 | 501 << 32), (32, 20), (48, 77), (56, 4096), (64, 8), (72, 100), (80, 1), (88, 200), (96, 2), (104, 300)] {
            linux[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        let own = stat(&linux);
        let number = |at: usize, size: usize| own[at..at + size].iter().rev().fold(0u64, |all, &b| all << 8 | u64::from(b));
        assert_eq!([number(0, 4), number(4, 2), number(6, 2), number(8, 8), number(16, 4), number(20, 4)], [5, 0o100644, 1, 0x1234_5678_9abc, 501, 20]);
        assert_eq!([number(32, 8), number(40, 8), number(48, 8), number(64, 8), number(96, 8), number(104, 8), number(112, 4)], [100, 1, 200, 300, 77, 8, 4096]);
    }

    #[test]
    fn characters_have_classes() {
        assert_eq!([class(b'a'), class(b'G'), class(b'7'), class(b' '), class(b'\n'), class(b'.'), class(200)], [0x5_1900, 0x4_8900, 0x5_0c00, 0x6_4000, 0x4200, 0x4_2800, 0]);
    }
}
