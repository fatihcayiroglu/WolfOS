//! The terminal: what it does with keys, and whom they are for (ADR-0551).

use crate::{
    file,
    raw::{get, give, put},
    sys::{fail, sys, told},
};
use wolfos_macho::abi::{self, TERMIOS, TERMIOS_LINUX, errno};

type Settings = [u8; TERMIOS];

pub extern "C" fn tcgetattr(file: i32, to: *mut Settings) -> i32 {
    let mut linux = [0; TERMIOS_LINUX];
    match sys!(16, file, 0x5401, linux.as_mut_ptr()) {
        Ok(_) => {
            put(to, abi::termios(&linux));
            0
        }
        Err(errno) => fail(errno) as i32,
    }
}
pub extern "C" fn tcsetattr(file: i32, when: i32, from: *const Settings) -> i32 {
    // Now, once all is written, and without what was typed; 16 leaves the
    // hardware alone, of which there is none.
    let when = when & !16;
    if !(0..=2).contains(&when) {
        return fail(errno::EINVAL) as i32;
    }
    let linux = abi::termios_to_linux(&get(from));
    told(sys!(16, file, 0x5402 + when, linux.as_ptr())) as i32
}
/// `ioctl`'s for the same and for groups: None for others.
pub fn call(file: i32, what: u32, with: u64) -> Option<i32> {
    Some(match what {
        0x4048_7413 => tcgetattr(file, with as *mut Settings),
        0x8048_7414..=0x8048_7416 => tcsetattr(file, (what & 0xff) as i32 - 0x14, with as *const Settings),
        0x4004_7477 => told(sys!(16, file, 0x540f, with)) as i32,
        0x8004_7476 => told(sys!(16, file, 0x5410, with)) as i32,
        0x2000_7461 => told(sys!(16, file, 0x540e, 0)) as i32,
        0x8004_7410 => tcflush(file, get(with as *const i32)),
        _ => return None,
    })
}

pub extern "C" fn tcgetpgrp(file: i32) -> i32 {
    let mut group = 0i32;
    match sys!(16, file, 0x540f, &raw mut group) {
        Ok(_) => group,
        Err(errno) => fail(errno) as i32,
    }
}
pub extern "C" fn tcsetpgrp(file: i32, group: i32) -> i32 {
    told(sys!(16, file, 0x5410, &raw const group)) as i32
}
pub extern "C" fn tcgetsid(file: i32) -> i32 {
    let mut session = 0i32;
    match sys!(16, file, 0x5429, &raw mut session) {
        Ok(_) => session,
        Err(errno) => fail(errno) as i32,
    }
}
/// What came in, what goes out, or both: 1, 2, 3 here and 0, 1, 2 there.
pub extern "C" fn tcflush(file: i32, which: i32) -> i32 {
    if !(1..=3).contains(&which) {
        return fail(errno::EINVAL) as i32;
    }
    told(sys!(16, file, 0x540b, which - 1)) as i32
}
pub extern "C" fn tcdrain(file: i32) -> i32 {
    told(sys!(16, file, 0x5409, 1)) as i32
}

pub extern "C" fn cfmakeraw(at: *mut Settings) {
    let mut settings = get(at);
    let mut change = |n: usize, off: u32, on: u32| {
        let word = &mut settings[n * 8..n * 8 + 4];
        let is = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        word.copy_from_slice(&(is & !off | on).to_le_bytes());
    };
    // No changes to what comes in, what goes out, or by lines; eight bits.
    change(0, 0x3 | 0x8 | 0x20 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800 | 0x2000, 1);
    change(1, 1, 0);
    change(2, 0x300 | 0x1000, 0x300 | 0x800);
    change(3, 0x8 | 0x10 | 0x80 | 0x100 | 0x400, 0);
    (settings[32 + 16], settings[32 + 17]) = (1, 0);
    put(at, settings);
}
pub extern "C" fn cfgetispeed(at: *const Settings) -> u64 {
    get(at.cast::<u64>().wrapping_add(7))
}
pub extern "C" fn cfgetospeed(at: *const Settings) -> u64 {
    get(at.cast::<u64>().wrapping_add(8))
}
pub extern "C" fn cfsetispeed(at: *mut Settings, speed: u64) -> i32 {
    put(at.cast::<u64>().wrapping_add(7), speed);
    0
}
pub extern "C" fn cfsetospeed(at: *mut Settings, speed: u64) -> i32 {
    put(at.cast::<u64>().wrapping_add(8), speed);
    0
}
pub extern "C" fn cfsetspeed(at: *mut Settings, speed: u64) -> i32 {
    cfsetispeed(at, speed);
    cfsetospeed(at, speed)
}

const NAME: &[u8] = b"/dev/tty\0";
/// The one there is.
pub extern "C" fn ttyname(file: i32) -> *const u8 {
    if file::isatty(file) != 0 { NAME.as_ptr() } else { core::ptr::null() }
}
pub extern "C" fn ttyname_r(file: i32, to: *mut u8, size: usize) -> i32 {
    if file::isatty(file) == 0 {
        errno::ENOTTY
    } else if give(to, size, &NAME[..NAME.len() - 1]) {
        0
    } else {
        errno::ERANGE
    }
}
