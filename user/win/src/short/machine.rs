//! What `machine.rs` is for 64-bit code, for 32-bit code (ADR-0545): its
//! registers, how a thread is left and gone on with, and where Windows keeps
//! what a program reads of a thread by itself, which here is at FS.

use core::arch::{asm, global_asm, naked_asm};
use core::sync::atomic::{AtomicU32, Ordering};

use crate::Word;
use crate::thread::trapped;
use wolfos::sys;

/// The highest address that programs are told of: the end of the window.
pub const HIGHEST: Word = 0x43f_ffff;

/// Places in the TEB, by the numbers x86 programs have in them.
pub mod teb {
    pub const STACK_TOP: usize = 0x04;
    pub const STACK_END: usize = 0x08;
    pub const SELF: usize = 0x18;
    pub const PROCESS: usize = 0x20;
    pub const THREAD: usize = 0x24;
    pub const TLS: usize = 0x2c;
    pub const PEB: usize = 0x30;
    pub const ERROR: usize = 0x34;
    pub const SLOTS: usize = 0xe10;
}
/// And in the PEB, and the parameters it leads to.
pub mod peb {
    pub const BASE: usize = 0x08;
    pub const PARAMETERS: usize = 0x10;
    pub const HEAP: usize = 0x18;
    pub const STANDARD: usize = 0x18;
    pub const PATH: usize = 0x38;
    pub const COMMAND: usize = 0x40;
    pub const ENVIRONMENT: usize = 0x48;
}

/// The flags new code begins with, and that it is 32-bit code.
pub const FLAGS: u64 = 0x202 | 1 << 32;

/// What `TRAP_RETURN` goes on with: R15 to R8, which are not this code's, then
/// EBP, EDI, ESI, EDX, ECX, EBX, EAX, EIP, the flags and ESP.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct State {
    pub r: [u64; 15],
    pub rip: u64,
    pub flags: u64,
    pub rsp: u64,
}

/// What a trap leaves: the state, and why.
#[repr(C, align(16))]
#[derive(Clone, Copy, Default)]
pub struct Trap {
    pub state: State,
    pub vector: u64,
    pub error: u64,
    pub address: u64,
}

pub const CLOCK: u64 = 0x100;
const TRAP_STACK: usize = 32 * 1024;
/// The x87, SSE and AVX registers as XSAVE writes them.
pub const VECTORS: usize = 4096;

#[repr(C, align(4096))]
struct Traps {
    vectors: [u8; VECTORS],
    stack: [u8; TRAP_STACK],
    record: Trap,
    /// The registers XSAVE is asked for; 0 without it, when FXSAVE is used. No
    /// others exist that 32-bit code has.
    saved: AtomicU32,
}

static mut TRAPS: Traps = Traps {
    vectors: [0; VECTORS],
    stack: [0; TRAP_STACK],
    record: Trap { state: State { r: [0; 15], rip: 0, flags: 0, rsp: 0 }, vector: 0, error: 0, address: 0 },
    saved: AtomicU32::new(0),
};

global_asm!(
    // The kernel comes here in 64-bit code with RDI the record. Before anything
    // else touches them, the vector registers are kept.
    ".balign 16",
    ".global win_trap",
    "win_trap:",
    ".code64",
    "    push 0x3b",
    "    lea rax, [rip + 2f]",
    "    push rax",
    "    retfq",
    ".code32",
    "2:  push dword ptr [edi + {saved}]",
    "    lea eax, [edi - {record}]",
    "    push eax",
    "    call win_keep",
    "    add esp, 8",
    "    push edi",
    "    call {trapped}",
    "    ud2",
    // win_keep(to, which); 64-byte aligned.
    ".global win_keep",
    "win_keep:",
    "    mov ecx, [esp + 4]",
    "    mov eax, [esp + 8]",
    "    test eax, eax",
    "    jz 2f",
    "    xor edx, edx",
    "    xsave [ecx]",
    "    ret",
    "2:  fxsave [ecx]",
    "    ret",
    // win_go(state, vectors, which): TRAP_RETURN's words are on the stack.
    ".global win_go",
    "win_go:",
    "    mov ecx, [esp + 8]",
    "    mov eax, [esp + 12]",
    "    test eax, eax",
    "    jz 2f",
    "    xor edx, edx",
    "    xrstor [ecx]",
    "    jmp 3f",
    "2:  fxrstor [ecx]",
    "3:  mov eax, [esp + 4]",
    "    xor ecx, ecx",
    "    push ecx",
    "    push ecx",
    "    push ecx",
    "    push ecx",
    "    push ecx",
    "    push eax",
    "    mov eax, esp",
    "    push eax",
    "    push {go_on}",
    "    call wolfos_call",
    "    ud2",
    go_on = const sys::TRAP_RETURN as u32,
    record = const core::mem::offset_of!(Traps, record),
    saved = const core::mem::offset_of!(Traps, saved) - core::mem::offset_of!(Traps, record),
    trapped = sym trapped,
);

unsafe extern "C" {
    fn win_trap() -> !;
    fn win_keep(to: *mut u8, which: u32);
    fn win_go(state: *const State, vectors: *const u8, which: u32) -> !;
}

fn saved() -> &'static AtomicU32 {
    // SAFETY: the kernel and the trap's code write the other fields only.
    unsafe { &*(&raw const TRAPS.saved) }
}

/// Keep the vector registers.
///
/// # Safety
/// There are `VECTORS` bytes at `to`, which is a multiple of 64.
pub unsafe fn keep(to: *mut u8) {
    // SAFETY: the caller's promise.
    unsafe { win_keep(to, saved().load(Ordering::Relaxed)) }
}
/// Go on with these registers.
///
/// # Safety
/// They are some thread's of the program, as `keep` and a trap left them.
pub unsafe fn go(state: &State, vectors: *const u8) -> ! {
    // SAFETY: the caller's promise.
    unsafe { win_go(state, vectors, saved().load(Ordering::Relaxed)) }
}

/// Stop here, keeping in `save` where to go on, which `on` does.
///
/// # Safety
/// `save` is there to be written, and `then` leaves this stack alone.
#[unsafe(naked)]
pub unsafe extern "C" fn stop(save: *mut Word, then: extern "C" fn(usize) -> !, next: usize) {
    naked_asm!(
        "push ebx", "push ebp", "push edi", "push esi",
        "sub esp, 8", "stmxcsr [esp]", "fnstcw [esp + 4]",
        "mov eax, [esp + 28]",
        "mov ecx, [esp + 32]",
        "mov edx, [esp + 36]",
        "mov [eax], esp",
        "push edx",
        "push 0",
        "jmp ecx",
    )
}

/// Go on where `stop` left off, with ESP as it said.
///
/// # Safety
/// Only by way of a `State`.
#[unsafe(naked)]
pub unsafe extern "C" fn on() {
    naked_asm!(
        "ldmxcsr [esp]", "fldcw [esp + 4]", "add esp, 8",
        "pop esi", "pop edi", "pop ebp", "pop ebx",
        "ret",
    )
}

/// The registers of a function that is about to be entered.
pub fn fresh(rip: Word, rsp: Word) -> State {
    State { rip: rip.into(), flags: FLAGS, rsp: rsp.into(), ..State::default() }
}
/// The registers of the function that called `stop`, by what that kept; the
/// control words go to `vectors`.
pub fn stopped(rsp: Word, vectors: *mut u8) -> State {
    use crate::raw::{get, put};
    let [mxcsr, control, esi, edi, ebp, ebx, eip] = get(rsp as *const [Word; 7]);
    put(vectors.cast::<u16>(), control as u16);
    put(vectors.wrapping_add(24).cast::<u32>(), mxcsr);
    let mut state = fresh(eip, rsp + 28);
    for (n, value) in [(8, ebp), (9, edi), (10, esi), (13, ebx)] {
        state.r[n] = value.into();
    }
    state
}
/// Where the last trap's vector registers are.
pub fn trapped_vectors() -> *mut u8 {
    (&raw mut TRAPS).cast()
}

pub use core::arch::x86::__cpuid_count as cpuid;
/// See which registers there are to keep.
pub fn begin() {
    let leaf = core::arch::x86::__cpuid(1);
    if leaf.ecx & 1 << 27 != 0 && core::arch::x86::__cpuid_count(13, 0).ebx as usize <= VECTORS {
        let low: u32;
        // SAFETY: the processor said that XGETBV is there.
        unsafe { asm!("xgetbv", in("ecx") 0, out("eax") low, out("edx") _, options(nomem, nostack)) };
        saved().store(low, Ordering::Relaxed);
    }
}

/// Go on in `main` on a stack that ends at `top`.
///
/// # Safety
/// Nothing else uses that stack.
pub unsafe fn on_stack(top: Word, main: extern "C" fn(usize) -> !) -> ! {
    // SAFETY: a fresh stack; `main` never returns to it.
    unsafe { asm!("mov esp, {top}", "xor ebp, ebp", "push 0", "push 0", "jmp {main}", top = in(reg) top, main = in(reg) main, options(noreturn)) }
}

/// The traps, and FS at a thread's TEB.
pub fn use_teb(teb: *mut u8) -> Result<u64, u64> {
    let record = (&raw const TRAPS).wrapping_byte_add(core::mem::offset_of!(Traps, record)) as u64;
    wolfos::check(wolfos::call(sys::TRAPS, win_trap as *const () as u64 | 1, record, 0))?;
    wolfos::check(wolfos::call(sys::FS_BASE, teb as u64, 0, 0))
}
