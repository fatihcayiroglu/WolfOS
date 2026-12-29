//! What programs call in ntdll, with NTSTATUS as the answer.

use crate::files::error::*;
use crate::object::Overlapped;
use crate::{fault, io, kernel, thread};

/// Windows' errors and the native numbers for them.
const BOTH: [(u32, u32); 16] = [
    (0, 0),
    (HANDLE_EOF, 0xc000_0011),
    (INVALID_HANDLE, 0xc000_0008),
    (INVALID_PARAMETER, 0xc000_000d),
    (ACCESS_DENIED, 0xc000_0022),
    (NOT_ENOUGH_MEMORY, 0xc000_0017),
    (FILE_NOT_FOUND, 0xc000_0034),
    (PATH_NOT_FOUND, 0xc000_003a),
    (FILE_EXISTS, 0xc000_0035),
    (SHARING_VIOLATION, 0xc000_0043),
    (BROKEN_PIPE, 0xc000_014b),
    (NO_DATA, 0xc000_00b1),
    (DISK_FULL, 0xc000_007f),
    (NOT_SUPPORTED, 0xc000_00bb),
    (IO_PENDING, 0x103),
    (IO_DEVICE, 0xc000_0185),
];

fn status(code: u32) -> u32 {
    BOTH.iter().find(|(error, _)| *error == code).map_or(0xc000_0001, |&(_, status)| status)
}
pub extern "win64" fn error(status: u32) -> u32 {
    BOTH.iter().find(|(_, s)| *s == status).map_or(317, |&(error, _)| error)
}

pub extern "win64" fn close(handle: u64) -> u32 {
    if io::close(handle) != 0 { 0 } else { status(thread::error()) }
}
pub extern "win64" fn terminate(handle: u64, code: u32) -> u32 {
    // With no handle it is the other threads that end.
    if handle == 0 {
        thread::alone();
        return 0;
    }
    if kernel::terminate_process(handle, code) != 0 { 0 } else { status(thread::error()) }
}

/// Where to begin and how it went, in the native way: the place is a pointer.
type Transfer = fn(u64, *mut u8, u32, *mut u32, *mut Overlapped) -> u32;
fn transfer(does: Transfer, handle: u64, told: [u64; 3], result: *mut u64, bytes: *mut u8, count: u32, at: *const i64) -> u32 {
    // An event, or a function to call later, is for reading without waiting.
    if told != [0; 3] {
        return status(NOT_SUPPORTED);
    }
    if !at.is_null() {
        // SAFETY: the program's. -2 is where the file is.
        let at = unsafe { at.read_unaligned() };
        if at >= 0 && io::set_pointer_ex(handle, at, core::ptr::null_mut(), 0) == 0 {
            return status(thread::error());
        }
    }
    let mut done = 0;
    let fine = does(handle, bytes, count, &mut done, core::ptr::null_mut()) != 0;
    let status = match (fine, done) {
        (true, 0) if count != 0 => status(HANDLE_EOF),
        (true, _) => 0,
        (false, _) => status(thread::error()),
    };
    // SAFETY: the program's IO_STATUS_BLOCK.
    unsafe {
        result.write(status.into());
        result.add(1).write(done.into());
    }
    status
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn read(handle: u64, event: u64, call: u64, with: u64, result: *mut u64, to: *mut u8, count: u32, at: *const i64, _key: u64) -> u32 {
    transfer(|h, b, n, d, o| io::read(h, b, n, d, o), handle, [event, call, with], result, to, count, at)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn write(handle: u64, event: u64, call: u64, with: u64, result: *mut u64, from: *mut u8, count: u32, at: *const i64, _key: u64) -> u32 {
    transfer(|h, b, n, d, o| io::write(h, b, n, d, o), handle, [event, call, with], result, from, count, at)
}

// `RtlRaiseException`: the record's code, flags and words are what
// `RaiseException` takes.
core::arch::global_asm!(
    ".global win_raise_record",
    "win_raise_record:",
    "    mov rax, rcx",
    "    mov ecx, [rax]",
    "    mov edx, [rax + 4]",
    "    mov r8d, [rax + 24]",
    "    lea r9, [rax + 32]",
    "    jmp {raise}",
    raise = sym fault::win_raise,
);
unsafe extern "C" {
    pub fn win_raise_record();
}
