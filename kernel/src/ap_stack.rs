//! Dedicated, permanent WolfOS-owned 32 KiB kernel stack for each secondary CPU.
//!
//! Limine gives an AP an initial bootstrap stack. Switch to an independently
//! allocated kernel stack through a tiny never-returning x86-64 trampoline.
//! There is no Rust stack frame alive across the assembly stack switch.
//! This is NOT a context switch or production scheduler: no stack growth,
//! user mode or APIC interrupt delivery yet.
//!
//! Each stack sits directly above a page-aligned guard page in the same
//! slot (ADR-0138). Before any AP is started, the BSP removes that guard
//! page's 4 KiB leaf from the live kernel mapping, so a stack overflow
//! faults instead of silently writing into the slot below. The bootloader's
//! HHDM alias of the same physical frame stays mapped and is not guarded.

use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use limine::mp::MpInfo;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{Mapper, OffsetPageTable, Page, PageTable, Size4KiB, Translate};
use x86_64::VirtAddr;
use crate::smp::MAX_BOOT_CPUS;

pub const KERNEL_STACK_SIZE: usize = 32 * 1024;
pub const GUARD_SIZE: usize = 4096;
const STACK_CANARY: u64 = 0x574F_4C46_5354_414B;

/// One slot: a guard page, then the stack. The page alignment puts the
/// guard on its own 4 KiB page and the stack's lowest byte right above it.
#[repr(C, align(4096))]
struct Stack {
    guard: [u8; GUARD_SIZE],
    stack: [u8; KERNEL_STACK_SIZE],
}

const _: () = {
    assert!(core::mem::size_of::<Stack>() == GUARD_SIZE + KERNEL_STACK_SIZE);
    assert!(core::mem::offset_of!(Stack, stack) == GUARD_SIZE);
    assert!(KERNEL_STACK_SIZE % GUARD_SIZE == 0);
};

struct StackBank(UnsafeCell<[Stack; MAX_BOOT_CPUS]>);

// SAFETY: CPU indices are checked for uniqueness by the BSP before releasing
// any AP. Exactly one AP owns each stack slot. The BSP initializes the
// canary before bootstrap and does not modify slots afterward.
unsafe impl Sync for StackBank {}

static STACKS: StackBank = StackBank(UnsafeCell::new(
    [const { Stack { guard: [0; GUARD_SIZE], stack: [0; KERNEL_STACK_SIZE] } }; MAX_BOOT_CPUS]
));

fn guard_page(index: usize) -> Option<usize> {
    if index >= MAX_BOOT_CPUS { return None; }
    // SAFETY: the pointer is used for address calculation only; it does not
    // create a shared or mutable Rust reference to an actively used stack.
    let ptr = unsafe { core::ptr::addr_of_mut!((*STACKS.0.get())[index].guard) };
    Some(ptr.cast::<u8>() as usize)
}

fn stack_bottom(index: usize) -> Option<usize> {
    guard_page(index)?.checked_add(GUARD_SIZE)
}

/// AP slot `index`'s kernel stack: its first byte and size, for
/// ADR-0198's HHDM alias.
pub(crate) fn stack_range(index: usize) -> Option<(usize, usize)> {
    Some((stack_bottom(index)?, KERNEL_STACK_SIZE))
}

/// Why one slot's guard page was not installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardRefusal {
    /// The slot index or its addresses are out of range.
    BadSlot,
    /// The page is not mapped at all, so the layout is not the one this
    /// code expects; nothing is changed.
    GuardNotMapped,
    /// The page lies inside a 2 MiB or 1 GiB leaf. Splitting it would mean
    /// rebuilding a bootloader table, which this code does not do.
    HugeLeaf,
    /// The page tables changed in a way the readback did not expect.
    Readback,
}

/// Outcome of `install_guards`, printed by the BSP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuardReport {
    pub slots: usize,
    pub guarded: usize,
    pub first_refusal: Option<GuardRefusal>,
}

/// BSP only, IF=0, before any AP is started and after every slot it will
/// use has been prepared. Removes each listed slot's guard page from the
/// active page tables and reads back that the guard is gone and the stack's
/// first and last pages are still mapped. A slot that cannot be guarded keeps
/// only its canary; the report says so.
pub fn install_guards(hhdm_offset: u64, slots: impl Iterator<Item = usize>) -> GuardReport {
    let mut report = GuardReport { slots: 0, guarded: 0, first_refusal: None };
    // SAFETY: only the BSP runs; no AP has been started (see `active_mapper`).
    let Some(mut mapper) = (unsafe { active_mapper(hhdm_offset) }) else {
        report.first_refusal = Some(GuardRefusal::BadSlot);
        return report;
    };
    for index in slots {
        report.slots += 1;
        match guard_one(&mut mapper, index) {
            Ok(()) => report.guarded += 1,
            Err(refusal) => {
                report.first_refusal.get_or_insert(refusal);
            }
        }
    }
    report
}

/// The active kernel page tables, reached through Limine's HHDM.
///
/// # Safety
/// The caller is the only CPU that can walk or cache the entries it will
/// change (BSP, IF=0, no AP started), and holds no other live mapper.
unsafe fn active_mapper(hhdm_offset: u64) -> Option<OffsetPageTable<'static>> {
    let (root, _) = Cr3::read();
    let root_virtual = hhdm_offset
        .checked_add(root.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    // SAFETY: Limine's HHDM maps the active PML4 and every page-table page
    // below it; exclusivity is the caller's contract.
    Some(unsafe {
        OffsetPageTable::new(&mut *root_virtual.as_mut_ptr::<PageTable>(), VirtAddr::new(hhdm_offset))
    })
}

/// Remove the 4 KiB guard page directly below one stack of `stack_size`
/// bytes and read back that the guard is gone and the stack's first and
/// last bytes still translate (ADR-0138, ADR-0145).
///
/// # Safety
/// As for `active_mapper`, and the guard page holds no live data.
pub(crate) unsafe fn guard_below_stack(
    hhdm_offset: u64,
    guard: usize,
    stack_size: usize,
) -> Result<(), GuardRefusal> {
    // SAFETY: forwarded caller contract.
    let mut mapper = unsafe { active_mapper(hhdm_offset) }.ok_or(GuardRefusal::BadSlot)?;
    guard_region(&mut mapper, guard, stack_size)
}

fn guard_one(mapper: &mut OffsetPageTable<'_>, index: usize) -> Result<(), GuardRefusal> {
    let guard = guard_page(index).ok_or(GuardRefusal::BadSlot)?;
    guard_region(mapper, guard, KERNEL_STACK_SIZE)
}

fn guard_region(
    mapper: &mut OffsetPageTable<'_>,
    guard: usize,
    stack_size: usize,
) -> Result<(), GuardRefusal> {
    if stack_size == 0 || stack_size % GUARD_SIZE != 0 {
        return Err(GuardRefusal::BadSlot);
    }
    let bottom = guard.checked_add(GUARD_SIZE).ok_or(GuardRefusal::BadSlot)?;
    let last = bottom.checked_add(stack_size - 1).ok_or(GuardRefusal::BadSlot)?;
    let guard = VirtAddr::try_new(guard as u64).map_err(|_| GuardRefusal::BadSlot)?;
    let bottom = VirtAddr::try_new(bottom as u64).map_err(|_| GuardRefusal::BadSlot)?;
    let last = VirtAddr::try_new(last as u64).map_err(|_| GuardRefusal::BadSlot)?;
    if !guard.is_aligned(GUARD_SIZE as u64) {
        return Err(GuardRefusal::BadSlot);
    }
    if mapper.translate_addr(guard).is_none() {
        return Err(GuardRefusal::GuardNotMapped);
    }
    let page = Page::<Size4KiB>::containing_address(guard);
    // `unmap` refuses (and changes nothing) when a parent entry is a huge
    // leaf, so a 2 MiB or 1 GiB kernel mapping is never split here.
    let (_, flush) = mapper.unmap(page).map_err(|error| match error {
        x86_64::structures::paging::mapper::UnmapError::ParentEntryHugePage => GuardRefusal::HugeLeaf,
        _ => GuardRefusal::Readback,
    })?;
    flush.flush();
    if mapper.translate_addr(guard).is_some()
        || mapper.translate_addr(bottom).is_none()
        || mapper.translate_addr(last).is_none()
    {
        return Err(GuardRefusal::Readback);
    }
    Ok(())
}

/// BSP only, before starting the corresponding secondary processor.
pub fn prepare(index: usize) -> Option<usize> {
    let bottom = stack_bottom(index)?;
    let top = bottom.checked_add(KERNEL_STACK_SIZE)?;
    if bottom % 16 != 0 || top % 16 != 0 { return None; }
    // SAFETY: unique slot is not yet used by the AP and backing BSS is mapped.
    unsafe { (bottom as *mut u64).write_volatile(STACK_CANARY ^ index as u64); }
    Some(top)
}

/// AP-only: fetch the already prepared stack without modifying its canary.
/// BSP initializes it before publishing the Limine MP entrypoint.
pub fn prepared_top(index: usize) -> Option<usize> {
    let bottom = stack_bottom(index)?;
    let top = bottom.checked_add(KERNEL_STACK_SIZE)?;
    // SAFETY: BSP published the initialized stack before AP execution and
    // will not modify it; this read is before the AP changes RSP.
    let found = unsafe { (bottom as *const u64).read_volatile() };
    if found != STACK_CANARY ^ index as u64 { return None; }
    Some(top)
}

/// Called from the secondary Rust entry after the assembly stack switch.
pub fn verify_active(index: usize) -> bool {
    let Some(bottom) = stack_bottom(index) else { return false; };
    let Some(top) = bottom.checked_add(KERNEL_STACK_SIZE) else { return false; };
    let rsp: usize;
    // SAFETY: reading RSP changes no processor or memory state.
    unsafe { asm!("mov {}, rsp", out(reg) rsp, options(nomem, nostack, preserves_flags)); }
    // Keep room for further Rust frames before the lower boundary.
    if rsp < bottom + 1024 || rsp >= top { return false; }
    // SAFETY: slot is exclusively owned by the calling AP; only the first
    // u64 canary is read. It is outside the active stack frame.
    unsafe {
        (bottom as *const u64).read_volatile() == (STACK_CANARY ^ index as u64)
    }
}

/// QEMU-only negative proof (ADR-0139): one AP runs its real boot stack
/// into the guard page installed by `install_guards`. The CPU cannot push
/// the #PF frame onto the guard, so it raises #DF on the AP's own IST
/// stack. That handler records what it saw; the BSP checks it.
#[cfg(feature = "ap-stack-guard-overflow-smoke")]
pub mod overflow {
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    const NONE: usize = usize::MAX;
    static TARGET: AtomicUsize = AtomicUsize::new(NONE);
    static FAULTS: AtomicUsize = AtomicUsize::new(0);
    static CR2: AtomicU64 = AtomicU64::new(0);
    static SAVED_RSP: AtomicU64 = AtomicU64::new(0);
    static HANDLER_RSP: AtomicU64 = AtomicU64::new(0);
    static ERROR_CODE: AtomicU64 = AtomicU64::new(u64::MAX);
    // ADR-0183: the second #DF, raised when the first handler pushes from
    // just above its IST bottom into the IST guard.
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    static IST_CR2: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    static IST_SAVED_RSP: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    static IST_HANDLER_RSP: AtomicU64 = AtomicU64::new(0);
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    static IST_ERROR_CODE: AtomicU64 = AtomicU64::new(u64::MAX);

    /// BSP, before any AP starts: the one AP that will overflow.
    pub fn choose(index: usize) {
        let _ = TARGET.compare_exchange(NONE, index, Ordering::AcqRel, Ordering::Acquire);
    }

    pub fn target() -> Option<usize> {
        match TARGET.load(Ordering::Acquire) {
            NONE => None,
            index => Some(index),
        }
    }

    /// AP #DF handler only (one AP faults in this smoke). Publishes the
    /// first fault, and with ADR-0183 the second, before counting it, so
    /// the BSP never sees a count without its fields. Later faults only
    /// count. Returns how many faults came before this one.
    pub fn record(cr2: u64, saved_rsp: u64, handler_rsp: u64, error_code: u64) -> usize {
        let before = FAULTS.load(Ordering::Acquire);
        if before == 0 {
            CR2.store(cr2, Ordering::Relaxed);
            SAVED_RSP.store(saved_rsp, Ordering::Relaxed);
            HANDLER_RSP.store(handler_rsp, Ordering::Relaxed);
            ERROR_CODE.store(error_code, Ordering::Relaxed);
        }
        #[cfg(feature = "ap-ist-guard-overflow-smoke")]
        if before == 1 {
            IST_CR2.store(cr2, Ordering::Relaxed);
            IST_SAVED_RSP.store(saved_rsp, Ordering::Relaxed);
            IST_HANDLER_RSP.store(handler_rsp, Ordering::Relaxed);
            IST_ERROR_CODE.store(error_code, Ordering::Relaxed);
        }
        FAULTS.fetch_add(1, Ordering::AcqRel)
    }

    /// What the BSP observed, after a bounded wait.
    pub struct Observation {
        pub faults: usize,
        pub cr2: u64,
        pub saved_rsp: u64,
        pub handler_rsp: u64,
        pub error_code: u64,
        #[cfg(feature = "ap-ist-guard-overflow-smoke")]
        pub ist: Fault,
    }

    /// The second #DF's view (ADR-0183).
    #[cfg(feature = "ap-ist-guard-overflow-smoke")]
    pub struct Fault {
        pub cr2: u64,
        pub saved_rsp: u64,
        pub handler_rsp: u64,
        pub error_code: u64,
    }

    /// Wait until `faults` #DFs were recorded or the budget runs out.
    pub fn wait(faults: usize, spins: u64) -> Observation {
        let mut left = spins;
        while FAULTS.load(Ordering::Acquire) < faults && left > 0 {
            core::hint::spin_loop();
            left -= 1;
        }
        let error_code = ERROR_CODE.load(Ordering::Acquire);
        Observation {
            faults: FAULTS.load(Ordering::Acquire),
            cr2: CR2.load(Ordering::Relaxed),
            saved_rsp: SAVED_RSP.load(Ordering::Relaxed),
            handler_rsp: HANDLER_RSP.load(Ordering::Relaxed),
            error_code,
            #[cfg(feature = "ap-ist-guard-overflow-smoke")]
            ist: Fault {
                cr2: IST_CR2.load(Ordering::Relaxed),
                saved_rsp: IST_SAVED_RSP.load(Ordering::Relaxed),
                handler_rsp: IST_HANDLER_RSP.load(Ordering::Relaxed),
                error_code: IST_ERROR_CODE.load(Ordering::Relaxed),
            },
        }
    }

    /// (guard start, stack bottom) of a slot.
    pub fn guard_range(index: usize) -> Option<(u64, u64)> {
        Some((super::guard_page(index)? as u64, super::stack_bottom(index)? as u64))
    }

    /// AP only, after its boot work is published. Moves RSP to 16 bytes
    /// above its own stack bottom and pushes until the guard faults.
    /// Nothing below the bottom is ever written: the third push targets
    /// the non-present guard page.
    pub fn run(index: usize) -> ! {
        let Some(bottom) = super::stack_bottom(index) else { crate::halt_forever() };
        // SAFETY: QEMU-only negative test on this AP's own stack. Every
        // frame above is abandoned; the AP never returns from here. The
        // guard page is non-present, so the third push faults instead of
        // writing, and the resulting #DF runs on this AP's IST stack.
        unsafe {
            core::arch::asm!(
                "mov rsp, {start}",
                "2:",
                "push rax",
                "jmp 2b",
                start = in(reg) bottom + 16,
                options(noreturn)
            );
        }
    }
}

// System V x86-64 ABI: rdi=MpInfo*, rsi=CPU directory index, rdx=stack top.
// The trampoline aligns the stack to 16 bytes before CALL, which establishes
// the required RSP % 16 == 8 inside wolfos_ap_stack_rust. It never returns.
// No Rust code executes between modifying RSP and calling the new entry.
global_asm!(
    ".global wolfos_ap_stack_enter",
    ".type wolfos_ap_stack_enter, @function",
    "wolfos_ap_stack_enter:",
    "mov rsp, rdx",
    "and rsp, -16",
    "xor rbp, rbp",
    "call wolfos_ap_stack_rust",
    "ud2",
);

unsafe extern "C" {
    fn wolfos_ap_stack_enter(
        info: *const MpInfo,
        index: usize,
        stack_top: usize,
    ) -> !;
}

/// # Safety
/// - info must point to a live Limine MpInfo for the duration of the AP.
/// - index is the unique CPU slot whose stack was prepared by the BSP.
/// - stack_top must be the corresponding valid, 16-byte-aligned top.
/// - this function never returns to the old Limine stack.
pub unsafe fn enter(info: &MpInfo, index: usize, stack_top: usize) -> ! {
    // SAFETY: validated during BSP CPU enumeration, backing static kernel
    // stack remains allocated forever, trampoline never returns.
    unsafe { wolfos_ap_stack_enter(info as *const MpInfo, index, stack_top) }
}
