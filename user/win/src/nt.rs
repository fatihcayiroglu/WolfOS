//! What programs call in ntdll, with NTSTATUS as the answer.

use crate::Word;
use crate::files::error::*;
use crate::object::Overlapped;
use crate::{io, kernel, thread};

/// Windows' errors and the native numbers for them.
const BOTH: [(u32, u32); 28] = [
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
    (ALREADY_EXISTS, 0xc000_0035),
    (NO_MORE_FILES, 0x8000_0006),
    (DIR_NOT_EMPTY, 0xc000_0101),
    (INVALID_NAME, 0xc000_0033),
    (NAME_TOO_LONG, 0xc000_0106),
    (INSUFFICIENT_BUFFER, 0xc000_0023),
    (WAIT_TIMEOUT, 0x102),
    (MOD_NOT_FOUND, 0xc000_0135),
    (PROC_NOT_FOUND, 0xc000_0139),
    (TOO_MANY_OPEN, 0xc000_011f),
    // An address that is not what it should be, and a privilege.
    (487, 0xc000_0018),
    (1314, 0xc000_0061),
];

pub fn status(code: u32) -> u32 {
    BOTH.iter().find(|(error, _)| *error == code).map_or(0xc000_0001, |&(_, status)| status)
}
pub extern "win64" fn error(status: u32) -> u32 {
    BOTH.iter().find(|(_, s)| *s == status).map_or(317, |&(error, _)| error)
}

pub extern "win64" fn close(handle: Word) -> u32 {
    if io::close(handle) != 0 { 0 } else { status(thread::error()) }
}
pub extern "win64" fn terminate(handle: Word, code: u32) -> u32 {
    // With no handle it is the other threads that end.
    if handle == 0 {
        thread::alone();
        return 0;
    }
    if kernel::terminate_process(handle, code) != 0 { 0 } else { status(thread::error()) }
}

/// Where to begin and how it went, in the native way: the place is a pointer.
type Transfer = fn(Word, *mut u8, u32, *mut u32, *mut Overlapped) -> u32;
fn transfer(does: Transfer, handle: Word, told: [Word; 3], result: *mut Word, bytes: *mut u8, count: u32, at: *const i64) -> u32 {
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
pub extern "win64" fn read(handle: Word, event: Word, call: Word, with: Word, result: *mut Word, to: *mut u8, count: u32, at: *const i64, _key: Word) -> u32 {
    transfer(|h, b, n, d, o| io::read(h, b, n, d, o), handle, [event, call, with], result, to, count, at)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn write(handle: Word, event: Word, call: Word, with: Word, result: *mut Word, from: *mut u8, count: u32, at: *const i64, _key: Word) -> u32 {
    transfer(|h, b, n, d, o| io::write(h, b, n, d, o), handle, [event, call, with], result, from, count, at)
}
