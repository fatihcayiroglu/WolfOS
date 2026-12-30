//! Linux' system calls, with Darwin's numbers for what went wrong.

use core::arch::asm;

use crate::thread;
use wolfos_macho::abi::{self, errno};

/// `Err` has one of Darwin's numbers.
pub type Answer = Result<u64, i32>;

pub fn call(number: u64, with: [u64; 6]) -> Answer {
    let answer: i64;
    // SAFETY: what it changes of the program's memory is what the caller, or
    // the program by its own function, said.
    unsafe {
        asm!("syscall", inlateout("rax") number as i64 => answer, in("rdi") with[0], in("rsi") with[1], in("rdx") with[2],
            in("r10") with[3], in("r8") with[4], in("r9") with[5], lateout("rcx") _, lateout("r11") _, options(nostack))
    };
    if (-4095..0).contains(&answer) { Err(abi::errno(-answer as i32)) } else { Ok(answer as u64) }
}

/// A call by its number, with as many words as are given.
macro_rules! sys {
    ($number:expr $(, $word:expr)*) => {{
        let words = [$($word as u64),*];
        let mut all = [0; 6];
        all[..words.len()].copy_from_slice(&words);
        $crate::sys::call($number, all)
    }};
}
pub(crate) use sys;

/// As C's functions say it: -1, and `errno`.
pub fn told(answer: Answer) -> i64 {
    match answer {
        Ok(value) => value as i64,
        Err(errno) => fail(errno),
    }
}
pub fn fail(errno: i32) -> i64 {
    thread::me().errno.set(errno);
    -1
}
/// As the functions of threads say it: 0, or what is wrong.
pub fn plain(answer: Answer) -> i32 {
    answer.err().unwrap_or(0)
}

pub fn write(file: i32, bytes: &[u8]) -> Answer {
    sys!(1, file, bytes.as_ptr(), bytes.len())
}
/// All of it, with as many calls as it takes.
pub fn write_all(file: i32, mut bytes: &[u8]) -> Result<(), i32> {
    while !bytes.is_empty() {
        match write(file, bytes) {
            Ok(count) => bytes = &bytes[count as usize..],
            Err(errno::EINTR) => {}
            Err(errno) => return Err(errno),
        }
    }
    Ok(())
}
/// End the process, with nothing more done.
pub fn leave(status: i32) -> ! {
    loop {
        let _ = sys!(231, status);
    }
}

pub const PAGE: usize = 4096;
/// Fresh memory to read and write; None if there is none.
pub fn map(size: usize) -> Option<*mut u8> {
    sys!(9, 0, size, 3, 0x22, -1i64, 0).ok().map(|at| at as *mut u8)
}
pub fn unmap(at: *mut u8, size: usize) {
    let _ = sys!(11, at, size);
}
