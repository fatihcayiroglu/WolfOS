//! What the machine and the system are.

use alloc::vec::Vec;

use crate::{
    raw::{self, get, put, room, text},
    sys::{PAGE, fail, sys, told},
    thread,
};
use wolfos_macho::abi::errno;

pub extern "C" fn errno_at() -> *mut i32 {
    thread::me().errno.as_ptr()
}

pub fn processors() -> u64 {
    let mut set = [0u64; 16];
    let count = sys!(204, 0, 128, set.as_mut_ptr()).unwrap_or(0) as usize;
    set[..count / 8].iter().map(|w| u64::from(w.count_ones())).sum::<u64>().max(1)
}
/// All memory there is, and what is free of it.
fn memory() -> (u64, u64) {
    let mut about = [0u64; 14];
    if sys!(99, about.as_mut_ptr()).is_err() {
        return (0, 0);
    }
    let unit = u64::from((about[13] as u32).max(1));
    (about[4] * unit, about[5] * unit)
}

pub extern "C" fn getpagesize() -> i32 {
    PAGE as i32
}
pub extern "C" fn sysconf(what: i32) -> i64 {
    match what {
        1 => 131_072,
        2 => 8,
        3 => 100,
        4 => 16,
        5 => {
            let mut both = [0u64; 2];
            let _ = sys!(97, 7, both.as_mut_ptr());
            both[0] as i64
        }
        6 | 7 => 1,
        8 => 200_112,
        29 => PAGE as i64,
        56 => 1024,
        57 | 58 => processors() as i64,
        70 | 71 => 1024,
        72 => 255,
        85 => 4,
        87 => 512,
        93 => 16384,
        96 => 200_112,
        200 => (memory().0 / PAGE as u64) as i64,
        _ => fail(errno::EINVAL),
    }
}

/// `struct utsname`: the system, the machine's name, two of versions, the
/// processor. The version is that of the calls there are here.
const NAMES: [&str; 5] = ["Darwin", "wolfos", "20.0.0", "WolfDarwin (ADR-0544)", "x86_64"];
pub extern "C" fn uname(to: *mut u8) -> i32 {
    for (n, name) in NAMES.iter().enumerate() {
        raw::give(to.wrapping_add(n * 256), 256, name.as_bytes());
    }
    0
}
pub extern "C" fn gethostname(to: *mut u8, size: usize) -> i32 {
    if raw::give(to, size, NAMES[1].as_bytes()) { 0 } else { fail(errno::ENAMETOOLONG) as i32 }
}

/// What `sysctl` tells: names, numbers for them, and the value.
fn known(name: &[u8]) -> Option<Vec<u8>> {
    let word = |n: u64| Some((n as u32).to_le_bytes().into());
    let line = |text: &str| Some([text.as_bytes(), b"\0"].concat());
    match name {
        b"hw.ncpu" | b"hw.logicalcpu" | b"hw.physicalcpu" | b"hw.activecpu" | b"hw.availcpu" | b"hw.logicalcpu_max" | b"hw.physicalcpu_max" => word(processors()),
        b"hw.memsize" => Some(memory().0.to_le_bytes().into()),
        b"hw.pagesize" => Some((PAGE as u64).to_le_bytes().into()),
        b"hw.cachelinesize" => Some(64u64.to_le_bytes().into()),
        b"hw.byteorder" => word(1234),
        b"hw.machine" => line(NAMES[4]),
        b"kern.ostype" => line(NAMES[0]),
        b"kern.hostname" => line(NAMES[1]),
        b"kern.osrelease" => line(NAMES[2]),
        b"kern.version" => line(NAMES[3]),
        b"kern.argmax" => word(131_072),
        _ => None,
    }
}
fn give(value: Option<Vec<u8>>, to: *mut u8, size: *mut usize, new: *const u8) -> i32 {
    let Some(value) = value else { return fail(errno::ENOENT) as i32 };
    if !new.is_null() {
        return fail(errno::EPERM) as i32;
    }
    if size.is_null() {
        return 0;
    }
    if !to.is_null() {
        let most = get(size).min(value.len());
        room(to, most).copy_from_slice(&value[..most]);
        if most < value.len() {
            put(size, most);
            return fail(errno::ENOMEM) as i32;
        }
    }
    put(size, value.len());
    0
}
pub extern "C" fn sysctlbyname(name: *const u8, to: *mut u8, size: *mut usize, new: *const u8, _: usize) -> i32 {
    give(known(text(name)), to, size, new)
}
pub extern "C" fn sysctl(name: *const i32, count: u32, to: *mut u8, size: *mut usize, new: *const u8, _: usize) -> i32 {
    let numbers: Vec<i32> = (0..count.min(24) as usize).map(|n| get(name.wrapping_add(n))).collect();
    let name: &[u8] = match numbers[..] {
        [1, 1] => b"kern.ostype",
        [1, 2] => b"kern.osrelease",
        [1, 4] => b"kern.version",
        [1, 8] => b"kern.argmax",
        [1, 10] => b"kern.hostname",
        [6, 1] => b"hw.machine",
        [6, 3] => b"hw.ncpu",
        [6, 4] => b"hw.byteorder",
        [6, 7] => b"hw.pagesize",
        [6, 24] => b"hw.memsize",
        [6, 25] => b"hw.availcpu",
        _ => b"",
    };
    // A page's size has four bytes when it is asked for by number.
    let value = known(name).map(|v| if numbers == [6, 7] { v[..4].into() } else { v });
    give(value, to, size, new)
}
pub extern "C" fn getloadavg(_: *mut f64, _: i32) -> i32 {
    // It is not counted.
    -1
}
pub extern "C" fn sync() {
    let _ = told(sys!(162));
}
