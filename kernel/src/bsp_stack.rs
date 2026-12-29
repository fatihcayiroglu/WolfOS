//! WolfOS-owned, guarded kernel stack for the bootstrap processor
//! (ADR-0145).
//!
//! Limine starts the BSP on a bootloader stack with nothing below it that
//! faults on overflow. Early in `kmain`, after the IDT and its IST stacks
//! are live, the BSP removes the 4 KiB guard page under a 256 KiB stack in
//! kernel BSS from the active page tables, reads that back, and moves onto
//! that stack for good through a never-returning switch. An overflow then
//! raises #PF on the guard; pushing that frame also faults, so the CPU
//! takes #DF on its IST stack instead of corrupting the memory below.
//! The bootloader's HHDM alias of the same physical frames stays mapped
//! and is not guarded.
//!
//! The protected desktop's session has a second stack like it (ADR-0494):
//! the drivers' frames, which are below the session on the first one, can
//! then end while the session waits, and be made anew.

use core::arch::asm;
use core::cell::UnsafeCell;

use crate::ap_stack::{self, GuardRefusal};

pub const BSP_STACK_SIZE: usize = 256 * 1024;
pub const BSP_GUARD_SIZE: usize = ap_stack::GUARD_SIZE;
const BSP_STACK_CANARY: u64 = 0x574F_4C46_4253_5053;

#[repr(C, align(4096))]
struct Slot {
    guard: [u8; BSP_GUARD_SIZE],
    stack: [u8; BSP_STACK_SIZE],
}

const _: () = {
    assert!(core::mem::size_of::<Slot>() == BSP_GUARD_SIZE + BSP_STACK_SIZE);
    assert!(core::mem::offset_of!(Slot, stack) == BSP_GUARD_SIZE);
    assert!(BSP_STACK_SIZE % BSP_GUARD_SIZE == 0);
};

struct BspSlot(UnsafeCell<Slot>);

// SAFETY: only the BSP touches this slot, once, before any AP starts; the
// guard page is never read or written through this static.
unsafe impl Sync for BspSlot {}

static SLOT: BspSlot = BspSlot(UnsafeCell::new(Slot {
    guard: [0; BSP_GUARD_SIZE],
    stack: [0; BSP_STACK_SIZE],
}));

/// What the switch did, printed on the new stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BspStackReport {
    pub guarded: bool,
    pub refusal: Option<GuardRefusal>,
}

#[cfg(protected_desktop)]
static SESSION: BspSlot = BspSlot(UnsafeCell::new(Slot {
    guard: [0; BSP_GUARD_SIZE],
    stack: [0; BSP_STACK_SIZE],
}));

/// The session's stack: its first byte and size.
#[cfg(protected_desktop)]
pub(crate) fn session_range() -> (usize, usize) {
    // SAFETY: address arithmetic only, as in `guard_address`.
    let guard = unsafe { core::ptr::addr_of_mut!((*SESSION.0.get()).guard) } as usize;
    (guard + BSP_GUARD_SIZE, BSP_STACK_SIZE)
}

fn guard_address() -> usize {
    // Address arithmetic only; no reference to the slot is created.
    unsafe { core::ptr::addr_of_mut!((*SLOT.0.get()).guard) }.cast::<u8>() as usize
}

fn bottom() -> usize {
    guard_address() + BSP_GUARD_SIZE
}

/// The BSP stack's first byte and size, for ADR-0198's HHDM alias.
pub(crate) fn stack_range() -> (usize, usize) {
    (bottom(), BSP_STACK_SIZE)
}

fn top() -> usize {
    bottom() + BSP_STACK_SIZE
}

/// Guard the BSP stack, then move the BSP onto it and run `next` there.
/// Never returns to the bootloader stack.
///
/// # Safety
/// BSP only, IF=0, called once, after the IDT (with its #DF IST stack) is
/// loaded and before any AP is started. No Rust reference into the
/// bootloader stack may be used by `next`.
pub unsafe fn enter(hhdm_offset: Option<u64>, next: extern "C" fn(u64) -> !) -> ! {
    let refusal = match hhdm_offset {
        // SAFETY: BSP only, IF=0, no AP started; the guard page is BSS
        // that nothing uses.
        Some(offset) => unsafe { ap_stack::guard_below_stack(offset, guard_address(), BSP_STACK_SIZE) }.err(),
        None => Some(GuardRefusal::BadSlot),
    };
    #[cfg(protected_desktop)]
    let refusal = refusal.or_else(|| {
        // SAFETY: as above, for the session's stack.
        unsafe { ap_stack::guard_below_stack(hhdm_offset?, session_range().0 - BSP_GUARD_SIZE, BSP_STACK_SIZE) }.err()
    });
    let report = BspStackReport { guarded: refusal.is_none(), refusal };
    let top = top();
    debug_assert!(top % 16 == 0);
    // SAFETY: the canary word is the lowest stack word, below any frame.
    unsafe { (bottom() as *mut u64).write_volatile(BSP_STACK_CANARY) };
    // SAFETY: `top` is the 16-byte aligned end of a mapped stack this CPU
    // alone owns. `call` leaves RSP at 8 mod 16 on entry, as the SysV ABI
    // expects; `next` never returns, so nothing runs after it.
    unsafe {
        asm!(
            "mov rsp, {top}",
            "xor ebp, ebp",
            "call {next}",
            "ud2",
            top = in(reg) top,
            next = in(reg) next,
            in("rdi") report_word(report),
            options(noreturn),
        )
    }
}

/// The most one of these stacks has held since the start: they were all zeros,
/// so what is still zero from the bottom up was never used.
#[cfg(wolfos_desktop)]
pub fn deepest() -> usize {
    let held = |bottom: usize| {
        let words = BSP_STACK_SIZE / 8;
        let unused = (1..words)
            // SAFETY: mapped memory of this stack, read a word at a time.
            .take_while(|&at| unsafe { (bottom as *const u64).add(at).read_volatile() } == 0)
            .count();
        BSP_STACK_SIZE - 8 * (unused + 1)
    };
    #[cfg(protected_desktop)]
    return held(bottom()).max(held(session_range().0));
    #[cfg(not(protected_desktop))]
    held(bottom())
}

// `BspStackReport` crosses the switch in RDI as one word.
fn report_word(report: BspStackReport) -> u64 {
    match report.refusal {
        None => 0,
        Some(GuardRefusal::BadSlot) => 1,
        Some(GuardRefusal::GuardNotMapped) => 2,
        Some(GuardRefusal::HugeLeaf) => 3,
        Some(GuardRefusal::Readback) => 4,
    }
}

/// Decode the word `enter` passed in RDI.
pub fn report_from_word(word: u64) -> BspStackReport {
    let refusal = match word {
        0 => None,
        1 => Some(GuardRefusal::BadSlot),
        2 => Some(GuardRefusal::GuardNotMapped),
        3 => Some(GuardRefusal::HugeLeaf),
        _ => Some(GuardRefusal::Readback),
    };
    BspStackReport { guarded: refusal.is_none(), refusal }
}

/// Called on the new stack: RSP lies inside it with room to spare, and the
/// canary at its bottom is intact.
pub fn verify_active() -> bool {
    let rsp: usize;
    // SAFETY: reading RSP changes no state.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)) };
    let bottom = bottom();
    // SAFETY: the canary word is below every live frame on this stack.
    rsp >= bottom + 4096
        && rsp < top()
        && unsafe { (bottom as *const u64).read_volatile() } == BSP_STACK_CANARY
}

pub fn refusal_name(refusal: Option<GuardRefusal>) -> &'static str {
    match refusal {
        None => "none",
        Some(GuardRefusal::BadSlot) => "bad_slot",
        Some(GuardRefusal::GuardNotMapped) => "guard_not_mapped",
        Some(GuardRefusal::HugeLeaf) => "huge_leaf",
        Some(GuardRefusal::Readback) => "readback",
    }
}

/// QEMU-only negative proof (ADR-0145): the BSP pushes from just above its
/// stack bottom into the guard page. The CPU cannot store the #PF frame on
/// the guard, so it takes #DF on the BSP's IST stack; that handler checks
/// what it saw and ends the run.
#[cfg(any(feature = "bsp-stack-guard-overflow-smoke", feature = "bsp-ist-guard-overflow-smoke"))]
pub mod overflow {
    use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    static ARMED: AtomicBool = AtomicBool::new(false);
    static FAULTS: AtomicUsize = AtomicUsize::new(0);

    pub fn armed() -> bool {
        ARMED.load(Ordering::Acquire)
    }

    /// Counts #DF entries while armed; returns how many came before.
    pub fn count_fault() -> usize {
        FAULTS.fetch_add(1, Ordering::AcqRel)
    }

    /// (guard start, stack bottom).
    pub fn guard_range() -> (u64, u64) {
        (super::guard_address() as u64, super::bottom() as u64)
    }

    /// BSP only, IF=0, on the guarded stack. Never returns. Only the two
    /// words above the bottom are overwritten before the third push hits
    /// the non-present guard; nothing below the bottom is written.
    pub fn run() -> ! {
        ARMED.store(true, Ordering::Release);
        let start = super::bottom() + 16;
        // SAFETY: the BSP abandons its current frames for good; the #DF
        // handler on the IST stack ends the run.
        unsafe {
            core::arch::asm!(
                "mov rsp, {start}",
                "2:",
                "push rax",
                "jmp 2b",
                start = in(reg) start,
                options(noreturn)
            );
        }
    }
}
