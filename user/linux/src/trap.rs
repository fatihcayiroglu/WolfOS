//! Between the Linux program and this one: every fault, every `syscall` and,
//! with more than one thread, every tick come here with all registers
//! (ADR-0514), and one of the program's threads goes on from here.

use core::arch::global_asm;
use core::sync::atomic::{AtomicU8, AtomicU64, Ordering};

use crate::linux::LINUX;
use wolfos::sys;
use wolfos_linuxabi::signal::State;

/// What a trap leaves: the state, and why.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct Trap {
    pub state: State,
    pub vector: u64,
    pub error: u64,
    pub address: u64,
}

pub const CLOCK: u64 = 0x100;
const STACK: usize = 64 * 1024;
/// The x87, SSE and AVX registers as XSAVE writes them.
pub const VECTORS: usize = 4096;

#[repr(C, align(4096))]
struct Traps {
    vectors: [u8; VECTORS],
    stack: [u8; STACK],
    record: Trap,
    next: State,
}

const ZERO: State = State { r: [0; 15], rip: 0, flags: 0, rsp: 0 };
static mut TRAPS: Traps = Traps { vectors: [0; VECTORS], stack: [0; STACK], record: Trap { state: ZERO, vector: 0, error: 0, address: 0 }, next: ZERO };

/// The registers XSAVE is asked for; 0 without it, when FXSAVE is used.
static SAVED: AtomicU64 = AtomicU64::new(0);
/// What the first trap is for: nothing, a program or a copy.
static BEGINS: AtomicU8 = AtomicU8::new(0);

global_asm!(
    // The kernel comes here with RDI the record. Before anything else touches
    // them, the vector registers are kept. The lowest bit of this address is a
    // flag for the kernel.
    ".balign 16",
    ".global linux_trap",
    "linux_trap:",
    // The stack is as after a call.
    "    sub rsp, 8",
    "    mov rbx, rdi",
    "    lea rdi, [rip + {traps}]",
    "    mov rax, [rip + {saved}]",
    "    test rax, rax",
    "    jz 2f",
    "    mov rdx, rax",
    "    shr rdx, 32",
    "    xsave64 [rdi]",
    "    jmp 3f",
    "2:  fxsave64 [rdi]",
    // This program's own way of counting.
    "3:  fninit",
    "    push 0x1f80",
    "    ldmxcsr [rsp]",
    "    add rsp, 8",
    "    mov rdi, rbx",
    "    call {trapped}",
    "    ud2",
    // RDI: a state to go on with; the vector registers are where they were kept.
    ".global linux_go",
    "linux_go:",
    "    lea rsi, [rip + {traps}]",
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
    fn linux_trap() -> !;
    fn linux_go(state: *const State) -> !;
}

/// The parts XSAVE keeps here.
pub fn saved() -> u64 {
    SAVED.load(Ordering::Relaxed)
}

/// How many bytes they take.
pub fn size() -> usize {
    match saved() {
        0 => 512,
        // XSAVE is there, and with it this leaf.
        _ => (core::arch::x86_64::__cpuid_count(13, 0).ebx as usize).min(VECTORS),
    }
}

/// The running thread's vector registers.
pub fn vectors() -> &'static mut [u8; VECTORS] {
    // SAFETY: only this program's one thread uses them, between `linux_trap`
    // and `linux_go`, and nobody keeps the reference.
    unsafe { &mut *(&raw mut TRAPS.vectors) }
}

/// Vector registers as a new program finds them.
pub fn fresh(to: &mut [u8; VECTORS]) {
    to.fill(0);
    to[..2].copy_from_slice(&0x37fu16.to_le_bytes());
    to[24..28].copy_from_slice(&0x1f80u32.to_le_bytes());
    // In XSAVE's header: that x87 and SSE are there.
    to[512] = 3;
}

/// Have the kernel send faults here, and the clock too with `clock`.
pub fn ask(clock: bool) {
    let record = (&raw const TRAPS).wrapping_byte_add(core::mem::offset_of!(Traps, record)) as u64;
    if wolfos::call(sys::TRAPS, linux_trap as *const () as u64 | u64::from(clock), record, 0) < 0 {
        println!("{}: WolfOS does not hand over its faults", crate::kind::name());
        wolfos::exit(1);
    }
}

/// Go on with the first thread, or the one of a copy with its registers.
pub fn begin(copy: bool) -> ! {
    // SAFETY: CPUID; XGETBV only where the first says that it is there.
    let mask = unsafe {
        let leaf = core::arch::x86_64::__cpuid(1);
        if leaf.ecx & 1 << 27 != 0 && core::arch::x86_64::__cpuid_count(13, 0).ebx as usize <= VECTORS {
            let (low, high): (u32, u32);
            core::arch::asm!("xgetbv", in("ecx") 0, out("eax") low, out("edx") high, options(nomem, nostack));
            u64::from(low) | u64::from(high) << 32
        } else {
            0
        }
    };
    SAVED.store(mask, Ordering::Relaxed);
    BEGINS.store(1 + u8::from(copy), Ordering::Relaxed);
    ask(false);
    // From inside a trap, where the clock doesn't come: `next` may ask for it,
    // and one that came before the thread goes on would take this program's own
    // registers for the thread's.
    // SAFETY: the kernel hands this fault to `linux_trap`.
    unsafe { core::arch::asm!("ud2", options(noreturn)) }
}

extern "C" fn trapped(trap: &Trap) -> ! {
    let begins = BEGINS.swap(0, Ordering::Relaxed);
    if begins != 0 {
        fresh(vectors());
    }
    if let Some(linux) = LINUX.get().as_mut() {
        match begins {
            0 => linux.trapped(trap),
            1 => {}
            _ => linux.begin_copy(),
        }
    }
    go_on()
}

fn go_on() -> ! {
    let next = match LINUX.get().as_mut() {
        Some(linux) => linux.next(),
        None => wolfos::exit(1),
    };
    // SAFETY: nobody else uses it; see `vectors`. The state is one the program
    // may have: the kernel checks it.
    unsafe {
        TRAPS.next = next;
        linux_go(&raw const TRAPS.next)
    }
}
