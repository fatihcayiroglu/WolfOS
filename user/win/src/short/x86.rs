//! What only programs for x86 ask for (ADR-0545): what their compilers name in
//! their own way, and the pieces of code they leave to the C library.

use core::arch::naked_asm;

use crate::library::Table;
use crate::{crt, fault, math};

/// Of whichever library, in the order of their bytes.
pub static MACHINE: Table<34> = Table([
    ("??1type_info@@UAE@XZ", crt::nothing as *const ()),
    ("??2@YAPAXI@Z", crt::new as *const ()),
    ("??3@YAXPAX@Z", crt::free as *const ()),
    ("??3@YAXPAXI@Z", crt::free as *const ()),
    ("??_U@YAPAXI@Z", crt::new as *const ()),
    ("??_V@YAXPAX@Z", crt::free as *const ()),
    ("??_V@YAXPAXI@Z", crt::free as *const ()),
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
    ("_chkstk", chkstk as *const ()),
    ("_except_handler2", fault::handler3 as *const ()),
    ("_except_handler3", fault::handler3 as *const ()),
    ("_except_handler4_common", fault::handler4 as *const ()),
    ("_ftol", ftol as *const ()),
    ("_ftol2", ftol as *const ()),
    ("_global_unwind2", fault::global_unwind2 as *const ()),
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
