//! The way back through a program's functions when something is thrown. There is
//! none yet: a program is told that there is nobody above who would take it, and
//! ends as if nobody did.

const END_OF_STACK: i32 = 5;

/// What is thrown: whose it is, how it is given back.
#[repr(C)]
pub struct Thrown {
    _class: u64,
    end: Option<extern "C" fn(i32, *mut Thrown)>,
}

pub extern "C" fn raise(_: *mut Thrown) -> i32 {
    END_OF_STACK
}
pub extern "C" fn delete(thrown: *mut Thrown) {
    if let Some(end) = thrown_at(thrown).end {
        end(1, thrown);
    }
}
fn thrown_at<'a>(at: *mut Thrown) -> &'a Thrown {
    // SAFETY: the program made it.
    unsafe { &*at }
}
pub extern "C" fn backtrace(_: usize, _: *mut u8) -> i32 {
    END_OF_STACK
}
/// These only serve one who is on the way back, so nobody comes here.
pub extern "C" fn resume(_: *mut Thrown) -> ! {
    crate::say("the program goes on with a way back that never began");
    crate::process::abort()
}
pub extern "C" fn nothing(_: *const u8) -> usize {
    0
}
