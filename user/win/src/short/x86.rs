//! What only programs for x86 ask for (ADR-0545): what their compilers name in
//! their own way, and the pieces of code they leave to the C library.

use core::arch::naked_asm;

use crate::library::Table;
use crate::{crt, fault, math};

/// Of whichever library, in the order of their bytes.
pub static MACHINE: Table<53> = Table([
    ("??1type_info@@UAE@XZ", crt::nothing as *const ()),
    ("??2@YAPAXI@Z", crt::new as *const ()),
    ("??3@YAXPAX@Z", crt::free as *const ()),
    ("??3@YAXPAXI@Z", crt::free as *const ()),
    ("??_U@YAPAXI@Z", crt::new as *const ()),
    ("??_V@YAXPAX@Z", crt::free as *const ()),
    ("??_V@YAXPAXI@Z", crt::free as *const ()),
    ("InterlockedCompareExchange", one::compare_exchange as *const ()),
    ("InterlockedCompareExchange64", one::compare_exchange_long as *const ()),
    ("InterlockedDecrement", one::decrement as *const ()),
    ("InterlockedExchange", one::exchange as *const ()),
    ("InterlockedExchangeAdd", one::exchange_add as *const ()),
    ("InterlockedIncrement", one::increment as *const ()),
    ("_CIacos", ci_acos as *const ()),
    ("_CIasin", ci_asin as *const ()),
    ("_CIatan", ci_atan as *const ()),
    ("_CIatan2", ci_atan2 as *const ()),
    ("_CIcos", ci_cos as *const ()),
    ("_CIcosh", ci_cosh as *const ()),
    ("_CIexp", ci_exp as *const ()),
    ("_CIfmod", ci_fmod as *const ()),
    ("_CIlog", ci_log as *const ()),
    ("_CIlog10", ci_log10 as *const ()),
    ("_CIpow", ci_pow as *const ()),
    ("_CIsin", ci_sin as *const ()),
    ("_CIsinh", ci_sinh as *const ()),
    ("_CIsqrt", ci_sqrt as *const ()),
    ("_CItan", ci_tan as *const ()),
    ("_CItanh", ci_tanh as *const ()),
    ("_adjust_fdiv", (&raw const OLD_FAULT).cast()),
    ("_alldiv", long::alldiv as *const ()),
    ("_alldvrm", long::alldvrm as *const ()),
    ("_allmul", long::allmul as *const ()),
    ("_alloca_probe", chkstk as *const ()),
    ("_allrem", long::allrem as *const ()),
    ("_allshl", long::allshl as *const ()),
    ("_allshr", long::allshr as *const ()),
    ("_aulldiv", long::aulldiv as *const ()),
    ("_aulldvrm", long::aulldvrm as *const ()),
    ("_aullrem", long::aullrem as *const ()),
    ("_aullshr", long::aullshr as *const ()),
    ("_chkstk", chkstk as *const ()),
    ("_crt_debugger_hook", crt::nothing as *const ()),
    ("_except_handler2", fault::handler3 as *const ()),
    ("_except_handler3", fault::handler3 as *const ()),
    ("_except_handler4_common", fault::handler4 as *const ()),
    ("_ftol", ftol as *const ()),
    ("_ftol2", ftol as *const ()),
    ("_global_unwind2", fault::global_unwind2 as *const ()),
    ("_invoke_watson", crt::invalid_parameter as *const ()),
    ("_local_unwind2", fault::local_unwind2 as *const ()),
    ("_local_unwind4", fault::local_unwind4 as *const ()),
    ("_setjmp3", fault::win_setjmp3 as *const ()),
]);

/// Whether the processor divides wrongly, as one of 1994 did.
static OLD_FAULT: u32 = 0;

// Functions whose arguments and answer are in the x87 registers.
macro_rules! ones {
    ($($name:ident $does:ident)*) => {$(
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!("sub esp, 12", "fstp qword ptr [esp]", "call {does}", "add esp, 12", "ret", does = sym math::$does)
        }
    )*};
}
macro_rules! twos {
    ($($name:ident $does:ident)*) => {$(
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!(
                "sub esp, 28", "fstp qword ptr [esp + 8]", "fstp qword ptr [esp]", "call {does}", "add esp, 28", "ret",
                does = sym math::$does,
            )
        }
    )*};
}
ones! {
    ci_acos acos ci_asin asin ci_atan atan ci_cos cos ci_cosh cosh ci_exp exp ci_log log ci_log10 log10 ci_sin sin ci_sinh sinh
    ci_sqrt sqrt ci_tan tan ci_tanh tanh
}
twos! { ci_atan2 atan2 ci_fmod fmod ci_pow pow }

/// A number in an x87 register as a whole one in EDX and EAX, its rest cut off.
#[unsafe(naked)]
extern "C" fn ftol() {
    naked_asm!(
        "sub esp, 12",
        "fnstcw [esp]",
        "movzx eax, word ptr [esp]",
        "or eax, 0xc00",
        "mov [esp + 2], ax",
        "fldcw [esp + 2]",
        "fistp qword ptr [esp + 4]",
        "fldcw [esp]",
        "mov eax, [esp + 4]",
        "mov edx, [esp + 8]",
        "add esp, 12",
        "ret",
    )
}

/// Room on the stack, EAX bytes. Each page is looked at on the way, so that who
/// needs too much meets the free page below a stack and not what is behind it.
/// The compiler calls it `_alloca` in this library, and so do some programs.
#[unsafe(naked)]
#[unsafe(export_name = "_alloca")]
extern "C" fn chkstk() {
    naked_asm!(
        "push ecx",
        "lea ecx, [esp + 8]",
        "2: cmp eax, 4096",
        "jb 3f",
        "sub ecx, 4096",
        "test [ecx], ecx",
        "sub eax, 4096",
        "jmp 2b",
        "3: sub ecx, eax",
        "test [ecx], ecx",
        "mov eax, esp",
        "mov esp, ecx",
        "mov ecx, [eax]",
        "mov eax, [eax + 4]",
        "push eax",
        "ret",
    )
}

/// `InterlockedIncrement` and its like, which are instructions on x86-64.
mod one {
    use core::sync::atomic::{AtomicI32, AtomicI64, Ordering::SeqCst};

    /// The program's number.
    fn at(place: *mut i32) -> &'static AtomicI32 {
        // SAFETY: aligned, and there as long as the program uses it.
        unsafe { AtomicI32::from_ptr(place) }
    }
    pub extern "stdcall" fn increment(place: *mut i32) -> i32 {
        at(place).fetch_add(1, SeqCst).wrapping_add(1)
    }
    pub extern "stdcall" fn decrement(place: *mut i32) -> i32 {
        at(place).fetch_sub(1, SeqCst).wrapping_sub(1)
    }
    pub extern "stdcall" fn exchange(place: *mut i32, to: i32) -> i32 {
        at(place).swap(to, SeqCst)
    }
    pub extern "stdcall" fn exchange_add(place: *mut i32, by: i32) -> i32 {
        at(place).fetch_add(by, SeqCst)
    }
    pub extern "stdcall" fn compare_exchange(place: *mut i32, to: i32, from: i32) -> i32 {
        at(place).compare_exchange(from, to, SeqCst, SeqCst).unwrap_or_else(|was| was)
    }
    pub extern "stdcall" fn compare_exchange_long(place: *mut i64, to: i64, from: i64) -> i64 {
        // SAFETY: as above.
        unsafe { AtomicI64::from_ptr(place) }.compare_exchange(from, to, SeqCst, SeqCst).unwrap_or_else(|was| was)
    }
}

/// What compilers call for numbers of 64 bits: two words each, and the answer in
/// EDX and EAX.
mod long {
    use core::arch::naked_asm;

    pub extern "stdcall" fn alldiv(a: i64, b: i64) -> i64 {
        if b == 0 { by_zero() } else { a.wrapping_div(b) }
    }
    pub extern "stdcall" fn allrem(a: i64, b: i64) -> i64 {
        if b == 0 { by_zero() } else { a.wrapping_rem(b) }
    }
    pub extern "stdcall" fn aulldiv(a: u64, b: u64) -> u64 {
        a.checked_div(b).unwrap_or_else(by_zero)
    }
    pub extern "stdcall" fn aullrem(a: u64, b: u64) -> u64 {
        a.checked_rem(b).unwrap_or_else(by_zero)
    }
    pub extern "stdcall" fn allmul(a: i64, b: i64) -> i64 {
        a.wrapping_mul(b)
    }
    /// The fault the processor's own division would be.
    fn by_zero<T>() -> T {
        // SAFETY: it only ever ends in the program's handlers.
        unsafe { core::arch::asm!("xor ecx, ecx", "div ecx", "ud2", options(noreturn)) }
    }

    /// Both answers of a division, the second in EBX and ECX: `_alldvrm`'s, whose
    /// numbers have signs, and `_aulldvrm`'s.
    macro_rules! both {
        ($name:ident, $div:ident, $rem:ident) => {
            #[unsafe(naked)]
            pub extern "C" fn $name() {
                naked_asm!(
                    "push dword ptr [esp + 16]",
                    "push dword ptr [esp + 16]",
                    "push dword ptr [esp + 16]",
                    "push dword ptr [esp + 16]",
                    "call {rem}",
                    "push edx",
                    "push eax",
                    "push dword ptr [esp + 24]",
                    "push dword ptr [esp + 24]",
                    "push dword ptr [esp + 24]",
                    "push dword ptr [esp + 24]",
                    "call {div}",
                    "pop ecx",
                    "pop ebx",
                    "ret 16",
                    div = sym $div,
                    rem = sym $rem,
                )
            }
        };
    }
    both!(alldvrm, alldiv, allrem);
    both!(aulldvrm, aulldiv, aullrem);

    /// EDX and EAX moved by CL bits, where the processor's own instructions only
    /// know the lower five of them.
    macro_rules! shift {
        ($name:ident, $($line:literal),*) => {
            #[unsafe(naked)]
            pub extern "C" fn $name() {
                naked_asm!($($line),*)
            }
        };
    }
    shift!(allshl, "cmp cl, 64", "jae 3f", "cmp cl, 32", "jae 2f", "shld edx, eax, cl", "shl eax, cl", "ret",
        "2: mov edx, eax", "xor eax, eax", "shl edx, cl", "ret", "3: xor eax, eax", "xor edx, edx", "ret");
    shift!(aullshr, "cmp cl, 64", "jae 3f", "cmp cl, 32", "jae 2f", "shrd eax, edx, cl", "shr edx, cl", "ret",
        "2: mov eax, edx", "xor edx, edx", "shr eax, cl", "ret", "3: xor eax, eax", "xor edx, edx", "ret");
    shift!(allshr, "cmp cl, 64", "jae 3f", "cmp cl, 32", "jae 2f", "shrd eax, edx, cl", "sar edx, cl", "ret",
        "2: mov eax, edx", "sar edx, 31", "sar eax, cl", "ret", "3: sar edx, 31", "mov eax, edx", "ret");
}
