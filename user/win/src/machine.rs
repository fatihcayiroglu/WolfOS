//! What of a thread is the processor's own: its registers, how it is left and
//! gone on with, and where Windows keeps what a program reads of it by itself.
//! `short/machine.rs` is the same for 32-bit code (ADR-0545).

use core::arch::{asm, global_asm, naked_asm};
use core::sync::atomic::{AtomicU64, Ordering};

use crate::Word;
use crate::thread::trapped;
use wolfos::sys;

/// The highest address that programs are told of.
pub const HIGHEST: Word = 0x7fff_fffe_ffff;

/// Places in the TEB, by the numbers x86-64 programs have in them.
pub mod teb {
    pub const STACK_TOP: usize = 0x08;
    pub const STACK_END: usize = 0x10;
    pub const SELF: usize = 0x30;
    pub const PROCESS: usize = 0x40;
    pub const THREAD: usize = 0x48;
    pub const TLS: usize = 0x58;
    pub const PEB: usize = 0x60;
    pub const ERROR: usize = 0x68;
    pub const SLOTS: usize = 0x1480;
}
/// And in the PEB, and the parameters it leads to.
pub mod peb {
    pub const BASE: usize = 0x10;
    pub const PARAMETERS: usize = 0x20;
    pub const HEAP: usize = 0x30;
    pub const STANDARD: usize = 0x20;
    pub const PATH: usize = 0x60;
    pub const COMMAND: usize = 0x70;
    pub const ENVIRONMENT: usize = 0x80;
}

/// The flags new code begins with.
pub const FLAGS: u64 = 0x202;

/// What `TRAP_RETURN` goes on with: R15 to R8, RBP, RDI, RSI, RDX, RCX, RBX,
/// RAX, RIP, RFLAGS, RSP.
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
}

static mut TRAPS: Traps = Traps { vectors: [0; VECTORS], stack: [0; TRAP_STACK], record: Trap { state: State { r: [0; 15], rip: 0, flags: 0, rsp: 0 }, vector: 0, error: 0, address: 0 } };

/// The registers XSAVE is asked for; 0 without it, when FXSAVE is used.
static SAVED: AtomicU64 = AtomicU64::new(0);

global_asm!(
    // The kernel comes here with RDI the record. Before anything else touches
    // them, the vector registers are kept.
    // The lowest bit of its address is a flag for the kernel.
    ".balign 16",
    ".global win_trap",
    "win_trap:",
    // The stack is as after a call.
    "    sub rsp, 8",
    "    mov rbx, rdi",
    "    lea rdi, [rip + {traps}]",
    "    call win_keep",
    "    mov rdi, rbx",
    "    call {trapped}",
    "    ud2",
    // RDI: where to; 64-byte aligned.
    ".global win_keep",
    "win_keep:",
    "    mov rax, [rip + {saved}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    xsave64 [rdi]",
    "    ret",
    "2:  fxsave64 [rdi]",
    "    ret",
    // RDI: a state to go on with; RSI: its vector registers.
    ".global win_go",
    "win_go:",
    "    mov rax, [rip + {saved}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    xrstor64 [rsi]",
    "    jmp 3f",
    "2:  fxrstor64 [rsi]",
    "3:  mov eax, 39",
    "    int 0x80",
    "    ud2",
    traps = sym TRAPS,
    trapped = sym trapped,
    saved = sym SAVED,
);

unsafe extern "C" {
    fn win_trap() -> !;
    fn win_keep(to: *mut u8);
    fn win_go(state: *const State, vectors: *const u8) -> !;
}

/// Stop here, keeping in `save` where to go on, which `on` does.
#[unsafe(naked)]
pub unsafe extern "C" fn stop(save: *mut Word, then: extern "C" fn(usize) -> !, next: usize) {
    naked_asm!(
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "sub rsp, 8", "stmxcsr [rsp]", "fnstcw [rsp + 4]",
        "mov [rdi], rsp",
        "mov rdi, rdx",
        "sub rsp, 8",
        "jmp rsi",
    )
}

/// Go on where `stop` left off, with RSP as it said.
#[unsafe(naked)]
pub unsafe extern "C" fn on() {
    naked_asm!(
        "ldmxcsr [rsp]", "fldcw [rsp + 4]", "add rsp, 8",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "ret",
    )
}

/// Keep the vector registers.
///
/// # Safety
/// There are `VECTORS` bytes at `to`, which is a multiple of 64.
pub unsafe fn keep(to: *mut u8) {
    // SAFETY: the caller's promise.
    unsafe { win_keep(to) }
}
/// Go on with these registers.
///
/// # Safety
/// They are some thread's of the program, as `keep` and a trap left them.
pub unsafe fn go(state: &State, vectors: *const u8) -> ! {
    // SAFETY: the caller's promise.
    unsafe { win_go(state, vectors) }
}

/// The registers of a function that is about to be entered.
pub fn fresh(rip: Word, rsp: Word) -> State {
    State { rip, flags: FLAGS, rsp, ..State::default() }
}
/// The registers of the function that called `stop`, by what that kept; the
/// control words go to `vectors`.
pub fn stopped(rsp: Word, vectors: *mut u8) -> State {
    use crate::raw::{get, put};
    let [words, r15, r14, r13, r12, rbp, rbx, rip] = get(rsp as *const [Word; 8]);
    put(vectors.cast::<u16>(), (words >> 32) as u16);
    put(vectors.wrapping_add(24).cast::<u32>(), words as u32);
    let mut state = fresh(rip, rsp + 64);
    [state.r[0], state.r[1], state.r[2], state.r[3], state.r[8], state.r[13]] = [r15, r14, r13, r12, rbp, rbx];
    state
}
/// Where the last trap's vector registers are.
pub fn trapped_vectors() -> *mut u8 {
    (&raw mut TRAPS).cast()
}

pub use core::arch::x86_64::__cpuid_count as cpuid;
/// See which registers there are to keep.
pub fn begin() {
    // SAFETY: CPUID; XGETBV only where the first says that it is there.
    let mask = unsafe {
        let leaf = core::arch::x86_64::__cpuid(1);
        if leaf.ecx & 1 << 27 != 0 && core::arch::x86_64::__cpuid_count(13, 0).ebx as usize <= VECTORS {
            let (low, high): (u32, u32);
            asm!("xgetbv", in("ecx") 0, out("eax") low, out("edx") high, options(nomem, nostack));
            u64::from(low) | u64::from(high) << 32
        } else {
            0
        }
    };
    SAVED.store(mask, Ordering::Relaxed);
}

/// Go on in `main` on a stack that ends at `top`.
///
/// # Safety
/// Nothing else uses that stack.
pub unsafe fn on_stack(top: Word, main: extern "C" fn(usize) -> !) -> ! {
    // SAFETY: a fresh stack; `main` never returns to it.
    unsafe {
        asm!("mov rsp, {top}", "sub rsp, 8", "xor ebp, ebp", "xor edi, edi", "jmp {main}",
            top = in(reg) top, main = in(reg) main, options(noreturn))
    }
}

/// The traps, with GS at a thread's TEB.
pub fn use_teb(teb: *mut u8) -> Result<u64, u64> {
    let record = (&raw const TRAPS).wrapping_byte_add(core::mem::offset_of!(Traps, record)) as u64;
    wolfos::check(wolfos::call(sys::TRAPS, win_trap as *const () as u64 | 1, record, teb as u64))
}
