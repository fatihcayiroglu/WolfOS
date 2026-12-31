//! What older programs ask of the system besides: atomic changes by functions,
//! digests, small tables, and Mach's messages, disks and rights, of which there
//! are none here and which say so as Apple documents it (ADR-0582).

use alloc::{collections::BTreeMap, vec::Vec};
use core::{
    ptr::null_mut,
    sync::atomic::{AtomicI32, AtomicI64, Ordering::*, fence},
};

use crate::{
    lock::{Lock, Shared},
    objc::{self, Id},
    raw::{self, get, put},
    string,
    sys::{fail, sys},
};
use wolfos_macho::abi::errno;
use wolfos_winpe::digest::{Digest, Kind};

// Atomic changes. Each is at least as strict as its name says.

fn whole<'a>(at: *mut i32) -> &'a AtomicI32 {
    // SAFETY: the program has one there, which it only changes so.
    unsafe { &*at.cast() }
}
fn long<'a>(at: *mut i64) -> &'a AtomicI64 {
    // SAFETY: as above.
    unsafe { &*at.cast() }
}
extern "C" fn add32(by: i32, at: *mut i32) -> i32 {
    whole(at).fetch_add(by, SeqCst).wrapping_add(by)
}
extern "C" fn add64(by: i64, at: *mut i64) -> i64 {
    long(at).fetch_add(by, SeqCst).wrapping_add(by)
}
extern "C" fn more32(at: *mut i32) -> i32 {
    add32(1, at)
}
extern "C" fn less32(at: *mut i32) -> i32 {
    add32(-1, at)
}
extern "C" fn more64(at: *mut i64) -> i64 {
    add64(1, at)
}
extern "C" fn less64(at: *mut i64) -> i64 {
    add64(-1, at)
}
extern "C" fn or32(bits: u32, at: *mut i32) -> i32 {
    whole(at).fetch_or(bits as i32, SeqCst) | bits as i32
}
extern "C" fn and32(bits: u32, at: *mut i32) -> i32 {
    whole(at).fetch_and(bits as i32, SeqCst) & bits as i32
}
extern "C" fn swap32(old: i32, new: i32, at: *mut i32) -> bool {
    whole(at).compare_exchange(old, new, SeqCst, SeqCst).is_ok()
}
extern "C" fn swap64(old: i64, new: i64, at: *mut i64) -> bool {
    long(at).compare_exchange(old, new, SeqCst, SeqCst).is_ok()
}
/// A bit by its number, the highest of each byte first: what it was.
fn bit(n: u32, at: *mut u8, set: bool) -> bool {
    // SAFETY: as above.
    let byte: &core::sync::atomic::AtomicU8 = unsafe { &*at.wrapping_add(n as usize / 8).cast() };
    let mask = 0x80 >> (n % 8);
    let was = if set { byte.fetch_or(mask, SeqCst) } else { byte.fetch_and(!mask, SeqCst) };
    was & mask != 0
}
extern "C" fn test_and_set(n: u32, at: *mut u8) -> bool {
    bit(n, at, true)
}
extern "C" fn test_and_clear(n: u32, at: *mut u8) -> bool {
    bit(n, at, false)
}
extern "C" fn barrier() {
    fence(SeqCst);
}
extern "C" fn shut(at: *mut u32) {
    Lock::at(at).shut();
}
extern "C" fn open(at: *mut u32) {
    Lock::at(at).open();
}
extern "C" fn attempt(at: *mut u32) -> bool {
    Lock::at(at).attempt()
}
/// Lists whose last is the first to go. All of them are changed here only, one at
/// a time: so nobody sees one that has gone and come back.
static LISTS: Shared<()> = Shared::new(());
extern "C" fn enqueue(list: *mut usize, new: usize, next: usize) {
    let _one = LISTS.take();
    put((new + next) as *mut usize, get(list));
    put(list, new);
}
extern "C" fn dequeue(list: *mut usize, next: usize) -> usize {
    let _one = LISTS.take();
    let first = get(list);
    if first != 0 {
        put(list, get((first + next) as *const usize));
    }
    first
}

// Digests. The program keeps the state, where there is room for an address.

fn begin(state: *mut *mut Digest, kind: Kind) -> i32 {
    put(state, alloc::boxed::Box::into_raw(alloc::boxed::Box::new(Digest::new(kind))));
    1
}
extern "C" fn sha1_begin(state: *mut *mut Digest) -> i32 {
    begin(state, Kind::Sha1)
}
extern "C" fn sha256_begin(state: *mut *mut Digest) -> i32 {
    begin(state, Kind::Sha256)
}
extern "C" fn md5_begin(state: *mut *mut Digest) -> i32 {
    begin(state, Kind::Md5)
}
extern "C" fn digest_more(state: *mut *mut Digest, from: *const u8, count: u32) -> i32 {
    // SAFETY: `begin` put one there, which `digest_end` takes.
    if let Some(digest) = unsafe { get(state).as_mut() } {
        digest.add(raw::bytes(from, count as usize));
    }
    1
}
extern "C" fn digest_end(to: *mut u8, state: *mut *mut Digest) -> i32 {
    let there = get(state);
    put(state, null_mut());
    if !there.is_null() {
        // SAFETY: it is this one's now.
        let all = unsafe { alloc::boxed::Box::from_raw(there) }.end();
        raw::room(to, all.len()).copy_from_slice(&all);
    }
    1
}
fn digest(kind: Kind, from: *const u8, count: u32, to: *mut u8) -> *mut u8 {
    let mut digest = Digest::new(kind);
    digest.add(raw::bytes(from, count as usize));
    let all = digest.end();
    if !to.is_null() {
        raw::room(to, all.len()).copy_from_slice(&all);
    }
    to
}
extern "C" fn sha1(from: *const u8, count: u32, to: *mut u8) -> *mut u8 {
    digest(Kind::Sha1, from, count, to)
}
extern "C" fn sha256(from: *const u8, count: u32, to: *mut u8) -> *mut u8 {
    digest(Kind::Sha256, from, count, to)
}
extern "C" fn md5(from: *const u8, count: u32, to: *mut u8) -> *mut u8 {
    digest(Kind::Md5, from, count, to)
}

// The C library's tables by texts.

type Table = BTreeMap<Vec<u8>, usize>;
extern "C" fn table_new(_: i32) -> *mut Table {
    alloc::boxed::Box::into_raw(alloc::boxed::Box::default())
}
/// What is there for a text, and what is put there if nothing was or if it is to
/// be replaced.
extern "C" fn table_find(table: *mut Table, key: *const u8, new: usize, replace: Option<extern "C" fn(usize)>) -> usize {
    // SAFETY: `table_new` made it, and the program sees to it that one at a time does this.
    let table = unsafe { &mut *table };
    let key = raw::text(key);
    match table.get_mut(key) {
        Some(there) => {
            if let Some(gone) = replace {
                gone(*there);
                *there = new;
            }
            *there
        }
        None => {
            if new != 0 {
                table.insert(key.to_vec(), new);
            }
            new
        }
    }
}

// Mach. There are no ports: who asks for one hears that there is none.

const NO_SPACE: i32 = 3;
const NOT_THERE: i32 = 0x1000_0003;
static OWN_TASK: u32 = 0x103;
/// How numbers are written in messages: as this processor has them.
static HOW_NUMBERS: [u8; 8] = [0, 0, 0, 0, 1, 0, 0, 0];
extern "C" fn port_new(_: u32, _: u32, to: *mut u32) -> i32 {
    raw::maybe(to, 0);
    NO_SPACE
}
extern "C" fn port_end(_: u32, name: u32) -> i32 {
    // KERN_SUCCESS for none, KERN_INVALID_NAME for others.
    if name == 0 { 0 } else { 15 }
}
extern "C" fn port_right(_: u32, _: u32, _: u32, _: u32) -> i32 {
    15
}
extern "C" fn message() -> i32 {
    NOT_THERE
}
extern "C" fn no_port() -> u32 {
    0
}
extern "C" fn no_more(_: u32) {}
extern "C" fn room_back(_: u32, at: usize, count: usize) -> i32 {
    if sys!(11, at, count).is_ok() { 0 } else { 1 }
}
extern "C" fn mach_says(code: i32) -> *const u8 {
    let said: &core::ffi::CStr = match code {
        0 => c"(os/kern) successful",
        1 => c"(os/kern) invalid address",
        2 => c"(os/kern) protection failure",
        NO_SPACE => c"(os/kern) no space available",
        4 => c"(os/kern) invalid argument",
        5 => c"(os/kern) failure",
        15 => c"(os/kern) invalid name",
        NOT_THERE => c"(ipc/send) invalid destination port",
        _ => c"unknown error code",
    };
    said.as_ptr().cast()
}
/// A text of at most so many bytes, with its zero among them: how many.
extern "C" fn mig_copy(to: *mut u8, from: *const u8, most: i32) -> i32 {
    let Ok(most @ 1..) = usize::try_from(most) else { return 0 };
    let text = raw::text(from);
    let count = text.len().min(most - 1);
    raw::room(to, count).copy_from_slice(&text[..count]);
    put(to.wrapping_add(count), 0);
    count as i32 + 1
}
extern "C" fn mig_copy_zeros(to: *mut u8, from: *const u8, most: i32) -> i32 {
    let count = mig_copy(to, from, most);
    raw::room(to.wrapping_add(count as usize), (most.max(count) - count) as usize).fill(0);
    count
}
extern "C" fn no_file(_: u32) -> i32 {
    fail(errno::EBADF) as i32
}
extern "C" fn no(_: usize) -> bool {
    false
}
extern "C" fn good_size(size: usize) -> usize {
    size.max(1).next_multiple_of(16)
}
/// `devname_r`: what is not known by a name is `??`.
extern "C" fn device_name(_: i32, _: u32, to: *mut u8, room: i32) -> *mut u8 {
    if room < 3 {
        return null_mut();
    }
    raw::room(to, 3).copy_from_slice(b"??\0");
    to
}

// Rights and helpers of an administrator: nobody gives them here.

const DENIED: i32 = -60005;
extern "C" fn rights_new(_: *const u8, _: *const u8, _: u32, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    DENIED
}
extern "C" fn rights_say(_: Id, _: u32) -> i32 {
    DENIED
}
extern "C" fn rights_out(_: Id, to: *mut u8) -> i32 {
    if !to.is_null() {
        raw::room(to, 32).fill(0);
    }
    DENIED
}
extern "C" fn helper_new(_: Id, _: Id, _: Id, error: *mut Id) -> bool {
    crate::found::put_error(error, "CFErrorDomainLaunchd", 4);
    if !error.is_null() {
        // The caller lets go of it.
        objc::retain(get(error));
    }
    false
}
extern "C" fn helper_gone(_: Id, _: Id, _: Id, _: bool, error: *mut Id) -> bool {
    helper_new(null_mut(), null_mut(), null_mut(), error)
}
extern "C" fn helper_told(_: Id, _: Id) -> Id {
    null_mut()
}

extern "C" fn rights_ask(_: Id, _: *const u8, _: *const u8, _: u32, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    DENIED
}
/// Doing something as somebody else, which nobody may.
extern "C" fn rights_run(_: Id, _: *const u8, _: u32, _: *const *const u8, _: *mut Id) -> i32 {
    DENIED
}

// What is not there, and says so as Apple documents it.

/// `errSecUnimplemented` and `unimpErr`
const NOT_HERE: i32 = -4;
/// Who signed a program is not looked at: nobody is told that it is good.
extern "C" fn code_of(_: Id, _: u32, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    NOT_HERE
}
extern "C" fn code_self(_: u32, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    NOT_HERE
}
extern "C" fn code_told(_: Id, _: u32, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    NOT_HERE
}
extern "C" fn code_good(_: Id, _: u32, _: Id, wrong: *mut Id) -> i32 {
    raw::maybe(wrong, null_mut());
    NOT_HERE
}
extern "C" fn keys_in(_: Id, _: Id, _: *mut u32, _: *mut u32, _: u32, _: *const u8, _: Id, to: *mut Id) -> i32 {
    raw::maybe(to, null_mut());
    NOT_HERE
}
/// Those that would begin work on data: there is none of it.
extern "C" fn no_transform() -> Id {
    null_mut()
}
extern "C" fn no_run(_: Id, wrong: *mut Id) -> Id {
    crate::found::put_error(wrong, "NSOSStatusErrorDomain", NOT_HERE.into());
    null_mut()
}
extern "C" fn no_reading(_: Id, _: usize) -> i32 {
    NOT_HERE
}

// The journal of the system: programs may write to it, and nobody reads it here.

pub extern "C" fn asl_open(_: *const u8, _: *const u8, _: u32) -> Id {
    null_mut()
}
pub extern "C" fn asl_close(_: Id) {}
pub extern "C" fn asl_new(_: u32) -> Id {
    null_mut()
}
pub extern "C" fn asl_free(_: Id) {}
pub extern "C" fn asl_set(_: Id, _: *const u8, _: *const u8) -> i32 {
    -1
}
pub extern "C" fn asl_send(_: Id, _: Id) -> i32 {
    -1
}
pub extern "C" fn asl_log(_: Id, _: Id, _: i32, _: *const u8) -> i32 {
    -1
}
/// Counters that programs share by a name: there are none here yet, and that is said.
extern "C" fn no_shared_counter(_: *const u8, _: i32) -> isize {
    crate::sys::fail(78) as isize
}
extern "C" fn journal(_: *const u8, _: *const u8) -> Id {
    objc::new("NSObject")
}

// What is kept with files besides.

/// Without what it calls the wanted one that is not there.
fn attribute(done: Result<u64, i32>) -> i64 {
    crate::sys::told(done.map_err(|errno| if errno == 96 { 93 } else { errno }))
}
/// Only at the beginning; links are not followed with 1.
fn attribute_flags(place: u32, flags: i32) -> Option<u64> {
    (place == 0 && flags & !7 == 0).then_some(u64::from(flags & 1 != 0))
}
pub extern "C" fn getxattr(path: *const u8, name: *const u8, to: *mut u8, size: usize, place: u32, flags: i32) -> i64 {
    match attribute_flags(place, flags) {
        Some(link) => attribute(sys!(191 + link, path, name, to, size)),
        None => fail(errno::EINVAL),
    }
}
pub extern "C" fn fgetxattr(file: i32, name: *const u8, to: *mut u8, size: usize, place: u32, flags: i32) -> i64 {
    match attribute_flags(place, flags) {
        Some(_) => attribute(sys!(193, file, name, to, size)),
        None => fail(errno::EINVAL),
    }
}
/// It has to be new with 2 and to be there with 4, which are 1 and 2 of Linux'.
pub extern "C" fn setxattr(path: *const u8, name: *const u8, from: *const u8, size: usize, place: u32, flags: i32) -> i32 {
    match attribute_flags(place, flags) {
        Some(link) => attribute(sys!(188 + link, path, name, from, size, flags >> 1)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn fsetxattr(file: i32, name: *const u8, from: *const u8, size: usize, place: u32, flags: i32) -> i32 {
    match attribute_flags(place, flags) {
        Some(_) => attribute(sys!(190, file, name, from, size, flags >> 1)) as i32,
        None => fail(errno::EINVAL) as i32,
    }
}
pub extern "C" fn listxattr(path: *const u8, to: *mut u8, size: usize, flags: i32) -> i64 {
    attribute(sys!(194 + u64::from(flags & 1 != 0), path, to, size))
}
pub extern "C" fn flistxattr(file: i32, to: *mut u8, size: usize, _: i32) -> i64 {
    attribute(sys!(196, file, to, size))
}
pub extern "C" fn removexattr(path: *const u8, name: *const u8, flags: i32) -> i32 {
    attribute(sys!(197 + u64::from(flags & 1 != 0), path, name)) as i32
}
pub extern "C" fn fremovexattr(file: i32, name: *const u8, _: i32) -> i32 {
    attribute(sys!(199, file, name)) as i32
}
/// Links have no rights of their own.
pub extern "C" fn lchmod(path: *const u8, mode: u32) -> i32 {
    let mut about = [0u64; 18];
    let done = sys!(6, path, about.as_mut_ptr()).and_then(|_| if about[3] as u32 & 0xf000 == 0xa000 { Err(errno::ENOTSUP) } else { sys!(90, path, mode & 0o7777) });
    crate::sys::told(done) as i32
}

/// How high each kind of window lies over others.
extern "C" fn window_height(kind: i32) -> i32 {
    match kind {
        0 => i32::MIN,
        1 => i32::MIN + 1,
        2 => i32::MIN + 21,
        18 => i32::MIN + 41,
        3 => -20,
        5 | 6 => 3,
        7 => 20,
        8 => 24,
        9 => 25,
        10 => 8,
        11 => 101,
        12 => 500,
        13 => 1000,
        14 => i32::MAX - 16,
        15 => 102,
        16 => 200,
        17 => 19,
        19 => i32::MAX - 17,
        20 => 1500,
        _ => 0,
    }
}

// Disks: who listens hears of none.

extern "C" fn disks(_: Id) -> Id {
    objc::new("NSObject")
}
extern "C" fn listen(_: Id, _: Id, _: usize, _: usize) {}
extern "C" fn run_with(_: Id, _: Id, _: Id) {}
extern "C" fn listen_no_more(_: Id, _: usize, _: usize) {}
extern "C" fn disk_told(_: Id) -> Id {
    null_mut()
}

// Numbers of ten bytes, which come and go by the old registers.

macro_rules! rounds {
    ($($name:ident $how:literal;)*) => {$(
        #[unsafe(naked)]
        extern "C" fn $name() {
            core::arch::naked_asm!(
                "fnstcw [rsp - 4]", "movzx eax, word ptr [rsp - 4]", "and eax, 0xf3ff", concat!("or eax, ", $how), "mov [rsp - 2], ax",
                "fldcw [rsp - 2]", "fld tbyte ptr [rsp + 8]", "frndint", "fldcw [rsp - 4]", "ret"
            )
        }
    )*};
}
rounds! { floorl "0x400"; ceill "0x800"; truncl "0xc00"; }
macro_rules! steps {
    ($($name:ident $($step:literal)*;)*) => {$(
        #[unsafe(naked)]
        extern "C" fn $name() {
            core::arch::naked_asm!($($step),*)
        }
    )*};
}
steps! {
    rintl "fld tbyte ptr [rsp + 8]" "frndint" "ret";
    fabsl "fld tbyte ptr [rsp + 8]" "fabs" "ret";
    sqrtl "fld tbyte ptr [rsp + 8]" "fsqrt" "ret";
    // One that is no number gives way to the other.
    fmaxl "fld tbyte ptr [rsp + 8]" "fld tbyte ptr [rsp + 24]" "fucomi st, st(0)" "jp 2f" "fucomi st, st(1)" "jp 3f" "jbe 2f" "3: fstp st(1)" "ret" "2: fstp st(0)" "ret";
    fminl "fld tbyte ptr [rsp + 8]" "fld tbyte ptr [rsp + 24]" "fucomi st, st(0)" "jp 2f" "fucomi st, st(1)" "jp 3f" "jae 2f" "3: fstp st(1)" "ret" "2: fstp st(0)" "ret";
    ldexpl "mov [rsp - 4], edi" "fild dword ptr [rsp - 4]" "fld tbyte ptr [rsp + 8]" "fscale" "fstp st(1)" "ret";
}
/// As near as `strtod` has it.
#[unsafe(naked)]
extern "C" fn strtold() {
    core::arch::naked_asm!(".cfi_startproc", "sub rsp, 8", ".cfi_def_cfa_offset 16", "call {}", "movsd [rsp], xmm0", "fld qword ptr [rsp]", "add rsp, 8", ".cfi_def_cfa_offset 8", "ret", ".cfi_endproc", sym string::strtod)
}
/// A whole number of 16 bytes as one of ten: four parts, the highest first.
#[unsafe(naked)]
extern "C" fn from_wide() {
    core::arch::naked_asm!(
        "mov qword ptr [rsp - 16], 32", "fild qword ptr [rsp - 16]",
        "mov rax, rsi", "shr rax, 32", "mov [rsp - 16], rax", "fild qword ptr [rsp - 16]",
        "fscale", "mov eax, esi", "mov [rsp - 16], rax", "fild qword ptr [rsp - 16]", "faddp",
        "fscale", "mov rax, rdi", "shr rax, 32", "mov [rsp - 16], rax", "fild qword ptr [rsp - 16]", "faddp",
        "fscale", "mov eax, edi", "mov [rsp - 16], rax", "fild qword ptr [rsp - 16]", "faddp",
        "fstp st(1)", "ret"
    )
}

pub fn find(name: &str) -> Option<*const ()> {
    let plain = name.strip_suffix("Barrier").unwrap_or(name);
    Some(match plain {
        "_OSAtomicAdd32" => add32 as *const (),
        "_OSAtomicAdd64" => add64 as *const (),
        "_OSAtomicIncrement32" => more32 as *const (),
        "_OSAtomicDecrement32" => less32 as *const (),
        "_OSAtomicIncrement64" => more64 as *const (),
        "_OSAtomicDecrement64" => less64 as *const (),
        "_OSAtomicOr32" => or32 as *const (),
        "_OSAtomicAnd32" => and32 as *const (),
        "_OSAtomicCompareAndSwap32" | "_OSAtomicCompareAndSwapInt" => swap32 as *const (),
        "_OSAtomicCompareAndSwap64" | "_OSAtomicCompareAndSwapLong" | "_OSAtomicCompareAndSwapPtr" => swap64 as *const (),
        "_OSAtomicTestAndSet" => test_and_set as *const (),
        "_OSAtomicTestAndClear" => test_and_clear as *const (),
        "_OSAtomicEnqueue" => enqueue as *const (),
        "_OSAtomicDequeue" => dequeue as *const (),
        "_OSMemory" => barrier as *const (),
        "_OSSpinLockLock" => shut as *const (),
        "_OSSpinLockUnlock" => open as *const (),
        "_OSSpinLockTry" => attempt as *const (),
        "_CC_SHA1_Init" => sha1_begin as *const (),
        "_CC_SHA256_Init" => sha256_begin as *const (),
        "_CC_MD5_Init" => md5_begin as *const (),
        "_CC_SHA1_Update" | "_CC_SHA256_Update" | "_CC_MD5_Update" => digest_more as *const (),
        "_CC_SHA1_Final" | "_CC_SHA256_Final" | "_CC_MD5_Final" => digest_end as *const (),
        "_CC_SHA1" => sha1 as *const (),
        "_CC_SHA256" => sha256 as *const (),
        "_CC_MD5" => md5 as *const (),
        "_hash_create" => table_new as *const (),
        "_hash_search" => table_find as *const (),
        "_mach_task_self_" => (&raw const OWN_TASK).cast(),
        "_NDR_record" => (&raw const HOW_NUMBERS).cast(),
        "_mach_port_allocate" => port_new as *const (),
        "_mach_port_deallocate" | "_mach_port_destroy" => port_end as *const (),
        "_mach_port_insert_right" => port_right as *const (),
        "_mach_msg" | "_mach_msg_send" | "_mach_msg_receive" => message as *const (),
        "_mach_error_string" => mach_says as *const (),
        "_mig_get_reply_port" => no_port as *const (),
        "_mig_put_reply_port" | "_mig_dealloc_reply_port" => no_more as *const (),
        "_mig_strncpy" => mig_copy as *const (),
        "_mig_strncpy_zerofill" => mig_copy_zeros as *const (),
        "_voucher_mach_msg_set" => no as *const (),
        "_vm_deallocate" | "_mach_vm_deallocate" => room_back as *const (),
        "_sem_open" => no_shared_counter as *const (),
        "_fileport_makefd" => no_file as *const (),
        "_malloc_good_size" => good_size as *const (),
        "_devname_r" => device_name as *const (),
        "_AuthorizationCreate" => rights_new as *const (),
        "_AuthorizationFree" => rights_say as *const (),
        "_AuthorizationMakeExternalForm" => rights_out as *const (),
        "_AuthorizationCopyRights" => rights_ask as *const (),
        "_AuthorizationExecuteWithPrivileges" => rights_run as *const (),
        "_SecStaticCodeCreateWithPath" => code_of as *const (),
        "_SecCodeCopySelf" => code_self as *const (),
        "_SecCodeCopySigningInformation" | "_SecCodeCopyDesignatedRequirement" | "_SecRequirementCopyString" => code_told as *const (),
        "_SecStaticCodeCheckValidityWithErrors" => code_good as *const (),
        "_SecItemImport" => keys_in as *const (),
        "_SecTransformExecute" => no_run as *const (),
        "_SecDigestTransformCreate" | "_SecVerifyTransformCreate" | "_SecTransformCreateGroupTransform" | "_SecTransformCreateReadTransformWithReadStream" | "_SecTransformConnectTransforms" => no_transform as *const (),
        "_FSPathMakeRefWithOptions" | "_FSGetCatalogInfo" | "_FSCopyObjectSync" => no_reading as *const (),
        "_os_log_create" | "__os_log_create" => journal as *const (),
        "__os_log_internal" | "__os_log_impl" => no_more as *const (),
        "_SMJobBless" => helper_new as *const (),
        "_SMJobRemove" => helper_gone as *const (),
        "_SMJobCopyDictionary" => helper_told as *const (),
        "_CGWindowLevelForKey" => window_height as *const (),
        "_kSecDigestSHA1" => crate::found::constant("SHA1 Digest"),
        "_kSecTransformInputAttributeName" => crate::found::constant("INPUT"),
        "_kSecTransformOutputAttributeName" => crate::found::constant("OUTPUT"),
        "_kUTTypeApplication" => crate::found::constant("com.apple.application"),
        "_kUTTypeBundle" => crate::found::constant("com.apple.bundle"),
        "_NSWorkspaceRecycleOperation" => crate::found::constant("recycle"),
        "_NSWorkspaceDestroyOperation" => crate::found::constant("destroy"),
        "_kSMDomainSystemLaunchd" => crate::found::constant("kSMDomainSystemLaunchd"),
        "_DASessionCreate" => disks as *const (),
        "_DARegisterDiskAppearedCallback" | "_DARegisterDiskDisappearedCallback" => listen as *const (),
        "_DASessionScheduleWithRunLoop" | "_DASessionUnscheduleFromRunLoop" => run_with as *const (),
        "_DAUnregisterCallback" => listen_no_more as *const (),
        "_DADiskCopyDescription" | "_DADiskGetBSDName" => disk_told as *const (),
        "_kDADiskDescriptionBusNameKey" => crate::found::constant("DABusName"),
        "_kDADiskDescriptionMediaBSDNameKey" => crate::found::constant("DAMediaBSDName"),
        "_kDADiskDescriptionMediaNameKey" => crate::found::constant("DAMediaName"),
        "_kDADiskDescriptionMediaWholeKey" => crate::found::constant("DAMediaWhole"),
        "_kDADiskDescriptionVolumeNameKey" => crate::found::constant("DAVolumeName"),
        "_kDADiskDescriptionVolumeNetworkKey" => crate::found::constant("DAVolumeNetwork"),
        "_floorl" => floorl as *const (),
        "_ceill" => ceill as *const (),
        "_truncl" => truncl as *const (),
        "_rintl" => rintl as *const (),
        "_fabsl" => fabsl as *const (),
        "_sqrtl" => sqrtl as *const (),
        "_fmaxl" => fmaxl as *const (),
        "_fminl" => fminl as *const (),
        "_ldexpl" | "_scalbnl" => ldexpl as *const (),
        "_strtold" | "_strtold_l" => strtold as *const (),
        "___floatuntixf" => from_wide as *const (),
        _ => return None,
    })
}
