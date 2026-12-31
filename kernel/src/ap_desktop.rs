//! Desktop programs on the application processors (ADR-0360).
//!
//! The BSP keeps the desktop, its input and every decision about a
//! process. Each application processor (AP) the desktop uses is a slice
//! executor: it waits for an order in its own mailbox, loads the ordered
//! process's root, enters CPL3 with its own TSS stack, and comes back when
//! the program makes a system call, faults, or its local APIC timer ends
//! the slice. It then loads the boot root again and hands the program's
//! registers back. The BSP alone serves the call, keeps the process's
//! owner ledger, and frees anything. What needs nothing but the program's
//! own registers and memory the AP answers by itself (ADR-0565).
//!
//! - A process is placed on one CPU at spawn and may move between its
//!   slices (ADR-0361). Every slice on an AP ends with a write of the boot
//!   CR3 there: with PCID off, that drops every user translation the AP
//!   held. A process that ran on more than one CPU ends with a retirement
//!   TLB round: each AP it ran on, while idle, reloads its boot CR3 again
//!   after the round is published and records that in the round itself
//!   (`FLUSH`), before any frame goes back.
//! - Mailbox ownership moves with its state: the BSP writes an order only
//!   while the mailbox is idle, the AP writes the registers back only
//!   before it says done, each side publishing with Release and reading
//!   with Acquire.
//! - An AP with nothing to do halts and is rung awake by an IPI when an
//!   order or a TLB round is put in its mailbox (ADR-0461).
//! - The local APIC is reached through one uncached kernel-half page the
//!   BSP maps before any AP starts, so it stays mapped under every process
//!   root. x2APIC, a missing or unusual local APIC, or any check failing
//!   leaves the desktop on the BSP alone, as before.

use core::{
    arch::{asm, global_asm},
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering},
};
use limine::{memmap::Entry, mp::MpInfo};
use x86_64::{
    PhysAddr, VirtAddr,
    registers::{control::Cr3, model_specific::Msr},
    structures::paging::{FrameAllocator, Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate},
};

use wolfos_model::program_trap::{Own, State, VECTOR_CLOCK};

use crate::{
    core_rest::Rest,
    ipi_layout, lapic_layout, lapic_mmio, lapic_probe, pmm, x2apic_layout,
    smp::MAX_BOOT_CPUS,
    tlb_shootdown::{Round, ShootdownBarrier},
    user_app::{Bases, SHORT_CODE, answered, go_on, set_bases, state_of, user_segments},
    user_copy,
    user_syscall_abi::UserSyscallFrame,
};

/// A retirement round an AP is asked to acknowledge, and the barrier it
/// belongs to: the BSP's until it says FLUSH, the AP's until FLUSHED.
type FlushRequest = Option<(*mut ShootdownBarrier<CPUS>, Round)>;

/// Application processors the desktop uses at most: with the BSP, sixteen
/// CPUs (ADR-0363). Further APs stay parked as before.
pub const MAX_APS: usize = 15;
/// CPUs a process may be placed on: the BSP (0) and the APs (1 to 15).
pub const CPUS: usize = MAX_APS + 1;

// WolfMonitor shows exactly these processors.
const _: () = assert!(CPUS == crate::desktop_shell::CORES);
/// The local APIC timer's vector on the APs, and the spurious vector.
pub const TIMER_VECTOR: u8 = 0xe6;
/// The fixed IPI the BSP sends to end a running slice at once (ADR-0362).
pub const RECALL_VECTOR: u8 = 0xe8;
/// The fixed IPI the BSP wakes a sleeping AP with (ADR-0461).
pub const WAKE_VECTOR: u8 = 0xe9;
pub const SPURIOUS_VECTOR: u8 = 0xff;
/// Where the local APIC page is mapped, uncached, in the kernel half.
const VA: u64 = 0xffff_c000_0000_5000;
const ID: usize = 0x20;
const EOI: usize = 0xb0;
const SVR: usize = 0xf0;
const LVT_TIMER: usize = 0x320;
const INITIAL_COUNT: usize = 0x380;
const CURRENT_COUNT: usize = 0x390;
const DIVIDE: usize = 0x3e0;
/// Divide by 16.
const DIVIDE_16: u32 = 0b0011;
const MASKED: u32 = 1 << 16;
/// A slice on an AP lasts two clock ticks, as on the BSP.
const SLICE_TICKS: u64 = 2;
/// The kernel stack a trap from CPL3 lands on, one per AP.
const RSP0_BYTES: usize = 16 * 1024;
/// Spins an AP waits for the clock while it calibrates its timer.
const CALIBRATE_SPINS: u64 = 400_000_000;
/// Looks an AP takes for new work after a slice or a flush before it
/// sleeps. A program's system call is mostly answered with its next slice
/// well within them, so that calls in a row need no IPI each.
const LINGER_SPINS: u32 = 2_000;
/// How long the BSP waits for its interrupt command register to be free.
const ICR_SPINS: u32 = 100_000;

/// A mailbox's states.
pub const IDLE: u8 = 0;
pub const ORDERED: u8 = 1;
pub const LOADED: u8 = 2;
pub const GO: u8 = 3;
pub const ABORT: u8 = 4;
pub const DONE: u8 = 5;
/// The BSP asks the idle AP to flush its TLB for a published retirement
/// round and record it there; the AP says it did.
pub const FLUSH: u8 = 6;
pub const FLUSHED: u8 = 7;
/// The BSP asks the idle AP to keep its state and stop, for the machine is to
/// sleep (ADR-0506); it is `DOZING` until it is started and back, and `IDLE`.
#[cfg(protected_desktop)]
pub const DOZE: u8 = 8;
#[cfg(protected_desktop)]
pub const DOZING: u8 = 9;

/// Whether the mailbox holds work for its AP.
fn work(state: u8) -> bool {
    #[cfg(protected_desktop)]
    if state == DOZE {
        return true;
    }
    matches!(state, ORDERED | FLUSH)
}

/// Why a slice on an AP ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trap {
    /// INT 0x80: the registers hold a system call.
    Syscall,
    /// The slice's time ran out.
    Timer,
    /// The BSP called the slice back with an IPI (ADR-0362).
    Recalled,
    /// A fault at CPL3.
    Fault(crate::user_trap::Fault),
    /// The order was taken back before the program ran, or the AP could
    /// not time a slice: nothing ran.
    Refused,
}

const KIND_SYSCALL: u8 = 1;
const KIND_TIMER: u8 = 2;
const KIND_FAULT: u8 = 3;
const KIND_REFUSED: u8 = 4;
const KIND_RECALLED: u8 = 5;

#[repr(C, align(16))]
struct Stack([u8; RSP0_BYTES]);

struct Stacks(UnsafeCell<[Stack; MAX_APS]>);
// SAFETY: each AP's stack is used only by that AP's traps from CPL3.
unsafe impl Sync for Stacks {}
static STACKS: Stacks = Stacks(UnsafeCell::new([const { Stack([0; RSP0_BYTES]) }; MAX_APS]));

/// One AP's mailbox.
struct Mailbox {
    state: AtomicU8,
    online: AtomicBool,
    /// While a program runs on it: sampled by the BSP's clock.
    busy: AtomicBool,
    busy_ticks: AtomicU64,
    slices: AtomicU64,
    lapic_id: AtomicU32,
    root: AtomicU64,
    /// What the AP answers by itself (ADR-0565), handed over like `frame`.
    own: UnsafeCell<Own>,
    /// Whether the program may have 32-bit code (ADR-0545).
    loader: AtomicBool,
    /// The CR3 the AP read after loading the ordered root, then after
    /// loading the boot root again.
    cr3: AtomicU64,
    kind: AtomicU8,
    fault_vector: AtomicU8,
    fault_error: AtomicU64,
    fault_address: AtomicU64,
    /// The program's registers: the BSP's while idle or done, the AP's in
    /// between.
    frame: UnsafeCell<MaybeUninit<UserSyscallFrame>>,
    /// The AP's kernel stack pointer to come back to (AP only).
    resume: UnsafeCell<u64>,
    /// Local APIC timer counts per clock tick (AP only).
    per_tick: UnsafeCell<u32>,
    user_cs: AtomicU64,
    user_ss: AtomicU64,
    /// The round to acknowledge, written by the BSP before FLUSH.
    flush: UnsafeCell<FlushRequest>,
    /// Whether the AP flushed and the round took its acknowledgement.
    flushed_ok: AtomicBool,
    /// Set by the BSP while nothing else waits for this AP: a slice that
    /// runs out of time goes straight on, rather than waiting for the
    /// BSP to order the same process again.
    keep: AtomicBool,
    /// The program's x87, SSE and AVX registers, handed over like `frame`
    /// (ADR-0369).
    fpu: UnsafeCell<crate::fpu_state::Area>,
    /// The AP's heartbeat (ADR-0367): it counts each time it looks for
    /// work, while it waits for a slice to be let run, and at each slice
    /// and clock interrupt.
    beat: AtomicU64,
    /// Whether the AP sleeps, and so must be rung (ADR-0461).
    rest: Rest,
    /// The page the AP keeps its state in while the machine sleeps.
    #[cfg(protected_desktop)]
    page: AtomicU64,
}

// SAFETY: the UnsafeCell fields are handed over by `state` (see the module
// documentation); the AP-only ones are touched by that AP alone.
unsafe impl Sync for Mailbox {}

static MAILBOXES: [Mailbox; MAX_APS] = [const {
    Mailbox {
        state: AtomicU8::new(IDLE),
        online: AtomicBool::new(false),
        busy: AtomicBool::new(false),
        busy_ticks: AtomicU64::new(0),
        slices: AtomicU64::new(0),
        lapic_id: AtomicU32::new(u32::MAX),
        root: AtomicU64::new(0),
        own: UnsafeCell::new(Own::NONE),
        loader: AtomicBool::new(false),
        cr3: AtomicU64::new(0),
        kind: AtomicU8::new(0),
        fault_vector: AtomicU8::new(0),
        fault_error: AtomicU64::new(0),
        fault_address: AtomicU64::new(0),
        frame: UnsafeCell::new(MaybeUninit::zeroed()),
        resume: UnsafeCell::new(0),
        per_tick: UnsafeCell::new(0),
        user_cs: AtomicU64::new(0),
        user_ss: AtomicU64::new(0),
        flush: UnsafeCell::new(None),
        flushed_ok: AtomicBool::new(false),
        keep: AtomicBool::new(false),
        fpu: UnsafeCell::new(crate::fpu_state::Area::initial()),
        beat: AtomicU64::new(0),
        rest: Rest::new(),
        #[cfg(protected_desktop)]
        page: AtomicU64::new(0),
    }
}; MAX_APS];

/// Which mailbox each Limine CPU index uses, plus one (0: none).
static SLOT_OF: [AtomicUsize; MAX_BOOT_CPUS] = [const { AtomicUsize::new(0) }; MAX_BOOT_CPUS];
static PREPARED: AtomicBool = AtomicBool::new(false);
static BASE: AtomicU64 = AtomicU64::new(0);
/// Whether the local APICs are in x2APIC mode, where the registers are MSRs
/// and the page at `VA` is not mapped (ADR-0601). Every processor is in the
/// mode the BSP is in, or the APs are not used.
static X2APIC: AtomicBool = AtomicBool::new(false);
/// The BSP's local APIC, and whether it sleeps.
static BSP_ID: AtomicU32 = AtomicU32::new(0);
static BSP_REST: Rest = Rest::new();
static BOOT_CR3: AtomicU64 = AtomicU64::new(0);
/// Where all memory is mapped.
static HHDM: AtomicU64 = AtomicU64::new(0);
static PRESENT: AtomicUsize = AtomicUsize::new(0);
static BSP_BUSY_TICKS: AtomicU64 = AtomicU64::new(0);
static ALL_TICKS: AtomicU64 = AtomicU64::new(0);

struct Tables;
// SAFETY: the BSP is the only page-table writer before any AP starts.
unsafe impl FrameAllocator<Size4KiB> for Tables {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        Some(PhysFrame::containing_address(PhysAddr::new(pmm::allocate_frame()?)))
    }
}

/// A local APIC register. In x2APIC mode one the mode does not have, such as
/// the destination format, reads 0.
fn read(offset: usize) -> u32 {
    if X2APIC.load(Ordering::Relaxed) {
        // SAFETY: the processor is in x2APIC mode, in which these MSRs are
        // its local APIC's registers and reading one has no side effects.
        return x2apic_layout::msr(offset).map_or(0, |msr| unsafe { Msr::new(msr).read() } as u32);
    }
    // SAFETY: VA maps the local APIC page, uncached, once PREPARED.
    unsafe { ((VA as usize + offset) as *const u32).read_volatile() }
}
/// In x2APIC mode a register the mode has not, or keeps read-only, such as
/// the logical destination, is left as it is.
fn write(offset: usize, value: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        if let Some(msr) = x2apic_layout::writable(offset) {
            // SAFETY: as in `read`; the register is writable in this mode.
            unsafe { Msr::new(msr).write(u64::from(value)) };
        }
        return;
    }
    // SAFETY: as in `read`; each CPU reaches its own local APIC there.
    unsafe { ((VA as usize + offset) as *mut u32).write_volatile(value) }
}
/// The interrupt command with a destination, whichever the mode.
fn command(destination: u32, low: u32) {
    if X2APIC.load(Ordering::Relaxed) {
        // SAFETY: x2APIC mode; writing the command MSR sends it.
        unsafe { Msr::new(x2apic_layout::COMMAND).write(x2apic_layout::command(destination, low)) };
    } else {
        // The destination first: writing the low word sends.
        write(ipi_layout::ICR_HIGH_OFFSET, destination << 24);
        write(ipi_layout::ICR_LOW_OFFSET, low);
    }
}
fn local_id() -> u32 {
    if X2APIC.load(Ordering::Relaxed) { read(ID) } else { read(ID) >> 24 }
}

/// Map the local APIC, once, before the APs start.
pub fn map_own(hhdm: u64, bsp_id: u32, entries: &[&Entry]) -> bool {
    let Some((base, x2apic)) = lapic_probe::bsp_base(bsp_id) else { return false };
    if x2apic {
        // The registers are MSRs; the page is not used.
        X2APIC.store(true, Ordering::Relaxed);
        BSP_ID.store(bsp_id, Ordering::Relaxed);
        BASE.store(base, Ordering::Release);
        return local_id() == bsp_id;
    }
    if !lapic_mmio::safe_mmio_region(base, entries) {
        return false;
    }
    // SAFETY: no AP runs yet, and no other mapper lives meanwhile.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else { return false };
    let va = VirtAddr::new(VA);
    if mapper.translate_addr(va).is_some() {
        return false;
    }
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let page = Page::<Size4KiB>::containing_address(va);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(base));
    // SAFETY: the page is unused; the base is the enabled xAPIC's, checked
    // not to overlap RAM or firmware memory.
    let Ok(flush) = (unsafe { mapper.map_to(page, frame, flags, &mut Tables) }) else { return false };
    flush.flush();
    if mapper.translate_addr(va).map(|a| a.as_u64()) != Some(base) {
        return false;
    }
    BSP_ID.store(bsp_id, Ordering::Relaxed);
    BASE.store(base, Ordering::Release);
    if local_id() != bsp_id {
        return false;
    }
    true
}

/// BSP, before the APs start: map the local APIC and give mailboxes to up
/// to `MAX_APS` APs. False leaves every AP parked as before.
pub fn prepare_bsp(hhdm: u64, bsp_id: u32, entries: &[&Entry], cpus: &[&MpInfo]) -> bool {
    if PREPARED.load(Ordering::Acquire) || cpus.len() < 2 || cpus.len() > MAX_BOOT_CPUS {
        return false;
    }
    if !map_own(hhdm, bsp_id, entries) {
        return false;
    }
    let mut next = 0;
    for (index, cpu) in cpus.iter().enumerate() {
        if cpu.lapic_id == bsp_id || next == MAX_APS {
            continue;
        }
        MAILBOXES[next].lapic_id.store(cpu.lapic_id, Ordering::Relaxed);
        SLOT_OF[index].store(next + 1, Ordering::Relaxed);
        next += 1;
    }
    HHDM.store(hhdm, Ordering::Relaxed);
    BOOT_CR3.store(Cr3::read().0.start_address().as_u64(), Ordering::Relaxed);
    PRESENT.store(cpus.len(), Ordering::Relaxed);
    PREPARED.store(true, Ordering::Release);
    true
}

/// The boot CPU's local interrupt entries LINT0 and LINT1 as the firmware
/// left them (Intel SDM, the local vector table at 0x350 and 0x360), once
/// the local APIC is reachable here. Only read.
pub fn local_interrupts() -> Option<(u32, u32)> {
    const LINT0: usize = 0x350;
    const LINT1: usize = 0x360;
    (PREPARED.load(Ordering::Acquire) && BASE.load(Ordering::Acquire) != 0).then(|| (read(LINT0), read(LINT1)))
}

/// How many CPUs the bootloader reported, the BSP included: 1 until
/// `prepare_bsp` succeeds.
pub fn present() -> usize {
    PRESENT.load(Ordering::Relaxed).max(1)
}

/// How many APs were given mailboxes: 0 until `prepare_bsp` succeeds.
pub fn assigned() -> usize {
    if !PREPARED.load(Ordering::Acquire) {
        return 0;
    }
    SLOT_OF.iter().filter(|slot| slot.load(Ordering::Relaxed) != 0).count()
}

/// The mailbox of Limine CPU `index`, if the desktop uses that AP.
fn slot_of(index: usize) -> Option<usize> {
    if !PREPARED.load(Ordering::Acquire) {
        return None;
    }
    SLOT_OF.get(index)?.load(Ordering::Relaxed).checked_sub(1)
}

/// The top of AP `index`'s CPL3 trap stack, if it is one the desktop uses.
pub fn rsp0_top(index: usize) -> Option<u64> {
    let slot = slot_of(index)?;
    // SAFETY: only the address is taken; the stack is the AP's alone.
    let base = unsafe { (*STACKS.0.get()).as_ptr().add(slot) } as u64;
    Some(base + RSP0_BYTES as u64)
}

/// AP `index` publishes the user selectors of the GDT it loaded.
pub fn record_selectors(index: usize, user_cs: u16, user_ss: u16) {
    if let Some(slot) = slot_of(index) {
        MAILBOXES[slot].user_cs.store(u64::from(user_cs), Ordering::Relaxed);
        MAILBOXES[slot].user_ss.store(u64::from(user_ss), Ordering::Relaxed);
    }
}

/// The mailbox of the AP this runs on, from its local APIC id.
fn this_slot() -> Option<usize> {
    let id = local_id();
    MAILBOXES.iter().position(|m| m.lapic_id.load(Ordering::Relaxed) == id)
}

/// AP `index`, after its own start-up work: serve the BSP's orders for
/// ever. An AP the desktop doesn't use returns and parks as before; one
/// whose checks fail halts.
pub fn secondary(index: usize) {
    x86_64::instructions::interrupts::disable();
    let Some(slot) = slot_of(index) else { return };
    let mailbox = &MAILBOXES[slot];
    if !identity_ok(mailbox) || mailbox.user_cs.load(Ordering::Relaxed) == 0 {
        crate::halt_forever();
    }
    // Software-enable the local APIC with the spurious vector; the timer
    // starts masked.
    write(SVR, read(SVR) & !0xff | 1 << 8 | u32::from(SPURIOUS_VECTOR));
    write(DIVIDE, DIVIDE_16);
    write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
    write(INITIAL_COUNT, 0);
    // Time the timer before taking any program, so that an AP that cannot
    // be timed never holds one: wait for the desktop's clock to start,
    // then measure. An AP that fails stays parked and offline.
    let started = crate::user_app::ticks();
    while crate::user_app::ticks() == started {
        core::hint::spin_loop();
    }
    let Some(per_tick) = calibrate() else { return };
    // Programs' registers and identifiers are kept the BSP's way, or this
    // AP runs none.
    if !crate::fpu_state::setup_ap() || !crate::pcid::setup_ap() {
        return;
    }
    // SAFETY: AP-only field, written before `online` publishes this AP.
    unsafe { *mailbox.per_tick.get() = per_tick };
    let mut pace = crate::cpu_speed::Pace::start(cpu_of(slot));
    mailbox.online.store(true, Ordering::Release);
    let mut linger = 0;
    loop {
        mailbox.beat.fetch_add(1, Ordering::Relaxed);
        match mailbox.state.load(Ordering::Acquire) {
            ORDERED => {
                pace.follow();
                slice(mailbox);
            }
            FLUSH => flush(mailbox, cpu_of(slot)),
            #[cfg(protected_desktop)]
            DOZE => {
                machine_sleep::doze(mailbox);
                pace = crate::cpu_speed::Pace::start(cpu_of(slot));
                mailbox.state.store(IDLE, Ordering::Release);
            }
            _ if linger > 0 => {
                linger -= 1;
                core::hint::spin_loop();
                continue;
            }
            _ => {
                pace.follow();
                mailbox.rest.sleep(|| work(mailbox.state.load(Ordering::SeqCst)), halt);
                continue;
            }
        }
        linger = LINGER_SPINS;
    }
}

/// Sleep until an interrupt, which is taken here, in the kernel. Interrupts
/// are off before and after: `sti` lets none in before the `hlt`, so one
/// that came since the last look for work ends the halt at once.
fn halt() {
    crate::cpu_speed::sleep();
    x86_64::instructions::interrupts::disable();
}

fn identity_ok(mailbox: &Mailbox) -> bool {
    let (low, high): (u32, u32);
    // SAFETY: reading IA32_APIC_BASE has no side effects.
    unsafe {
        asm!("rdmsr", in("ecx") lapic_layout::IA32_APIC_BASE_MSR, out("eax") low, out("edx") high,
             options(nomem, nostack, preserves_flags));
    }
    lapic_layout::parse_apic_base(u64::from(high) << 32 | u64::from(low))
        .is_ok_and(|b| {
            !b.bsp && b.x2apic == X2APIC.load(Ordering::Relaxed) && b.physical_address == BASE.load(Ordering::Acquire)
        })
        && local_id() == mailbox.lapic_id.load(Ordering::Relaxed)
}

/// Time the local APIC timer against the BSP's clock: counts per tick, or
/// none if the clock does not move.
fn calibrate() -> Option<u32> {
    write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
    write(INITIAL_COUNT, u32::MAX);
    let edge = |after: u64| {
        let mut spins = 0;
        while crate::user_app::ticks() <= after {
            spins += 1;
            if spins > CALIBRATE_SPINS {
                return false;
            }
            core::hint::spin_loop();
        }
        true
    };
    let start = crate::user_app::ticks();
    if !edge(start) {
        return None;
    }
    let first = read(CURRENT_COUNT);
    let from = crate::user_app::ticks();
    if !edge(from + 1) {
        return None;
    }
    let second = read(CURRENT_COUNT);
    write(INITIAL_COUNT, 0);
    let per_tick = first.checked_sub(second)? / 2;
    (per_tick > 0).then_some(per_tick)
}

/// One ordered slice on this AP.
fn slice(mailbox: &Mailbox) {
    // SAFETY: AP-only field, set once before this AP went online.
    let per_tick = unsafe { *mailbox.per_tick.get() };
    let root = mailbox.root.load(Ordering::Acquire);
    // SAFETY: the BSP published this root and reserved this CPU on its
    // owner; it maps the kernel half as the boot root does.
    unsafe { load_cr3(root) };
    mailbox.cr3.store(Cr3::read().0.start_address().as_u64(), Ordering::Release);
    tell(mailbox, LOADED);
    loop {
        mailbox.beat.fetch_add(1, Ordering::Relaxed);
        match mailbox.state.load(Ordering::Acquire) {
            GO => break,
            ABORT => {
                // SAFETY: the boot root maps the whole kernel.
                unsafe { load_cr3(BOOT_CR3.load(Ordering::Relaxed)) };
                return finish(mailbox, KIND_REFUSED);
            }
            _ => core::hint::spin_loop(),
        }
    }
    // SAFETY: the BSP wrote the frame before ORDERED and waits for DONE.
    let frame = unsafe { (*mailbox.frame.get()).assume_init() };
    // SAFETY: as the frame: the BSP wrote it before ORDERED.
    crate::fpu_state::restore(unsafe { &*mailbox.fpu.get() });
    // SAFETY: as the frame.
    let bases = Bases::of(unsafe { &*mailbox.own.get() });
    set_bases(Bases::NONE, bases);
    let loader = mailbox.loader.load(Ordering::Relaxed);
    if loader {
        user_segments(frame.hardware.ss, bases);
    }
    mailbox.busy.store(true, Ordering::Relaxed);
    write(INITIAL_COUNT, 0);
    write(LVT_TIMER, u32::from(TIMER_VECTOR));
    write(INITIAL_COUNT, per_tick.saturating_mul(SLICE_TICKS as u32));
    // SAFETY: the frame passed the BSP's checks; every way back loads the
    // boot root and resumes here through wolfos_app_resume.
    unsafe { crate::user_app::enter(&frame, mailbox.resume.get()) };
    // SAFETY: the AP owns it until it says done.
    set_bases(Bases::of(unsafe { &*mailbox.own.get() }), Bases::NONE);
    // The kernel is soft-float: the registers are still the program's.
    // SAFETY: the AP owns the area until it says done.
    crate::fpu_state::save(unsafe { &mut *mailbox.fpu.get() });
    mailbox.busy.store(false, Ordering::Relaxed);
    write(LVT_TIMER, MASKED | u32::from(TIMER_VECTOR));
    write(INITIAL_COUNT, 0);
    crate::user_app::kernel_segments();
    let kind = mailbox.kind.load(Ordering::Relaxed);
    finish(mailbox, kind);
}

/// Acknowledge the retirement round the BSP published, as CPU `cpu`, after
/// a local flush of every non-global translation of every identifier
/// (ADR-0368): this AP is on the boot root between slices.
fn flush(mailbox: &Mailbox, cpu: usize) {
    // SAFETY: the BSP wrote the request before FLUSH and does not touch it,
    // or the barrier it names, until FLUSHED.
    let request = unsafe { (*mailbox.flush.get()).take() };
    let boot = BOOT_CR3.load(Ordering::Relaxed);
    let (root, _) = Cr3::read();
    let mut ok = false;
    if let Some((barrier, round)) = request {
        if root.start_address().as_u64() == boot {
            // The local flush: every identifier's translations (ADR-0368),
            // or a reload of the boot root without PCID.
            crate::pcid::flush_all();
            // SAFETY: this code runs on AP `cpu`, after observing this
            // round and the flush above; the BSP holds off the barrier.
            ok = unsafe { (*barrier).acknowledge_after_local_flush(round, cpu) }.is_ok();
        }
    }
    mailbox.flushed_ok.store(ok, Ordering::Relaxed);
    tell(mailbox, FLUSHED);
}

fn finish(mailbox: &Mailbox, kind: u8) {
    mailbox.kind.store(kind, Ordering::Relaxed);
    mailbox.cr3.store(Cr3::read().0.start_address().as_u64(), Ordering::Relaxed);
    mailbox.slices.fetch_add(1, Ordering::Relaxed);
    tell(mailbox, DONE);
}

/// Let the BSP see `state`, and wake it if it sleeps until there is something
/// to see (ADR-0507).
fn tell(mailbox: &Mailbox, state: u8) {
    mailbox.state.store(state, Ordering::SeqCst);
    if BSP_REST.must_ring() {
        // Not sent: it looks at its next tick.
        let _ = send_to(BSP_ID.load(Ordering::Relaxed), WAKE_VECTOR);
    }
}

/// SAFETY: `root` must map the kernel half as the boot root does.
unsafe fn load_cr3(root: u64) {
    // SAFETY: as the caller promises.
    unsafe { asm!("mov cr3, {}", in(reg) root, options(nostack, preserves_flags)) };
}

/// Leave CPL3 for good on this AP: boot root first, then back to `slice`.
fn back(mailbox: &Mailbox, kind: u8) -> ! {
    mailbox.kind.store(kind, Ordering::Relaxed);
    // SAFETY: the boot root maps the whole kernel.
    unsafe { load_cr3(BOOT_CR3.load(Ordering::Relaxed)) };
    // SAFETY: resume holds the stack pointer `enter` saved on this AP; that
    // stack was not used while the program ran (traps use RSP0).
    unsafe { crate::user_app::resume(*mailbox.resume.get()) }
}

/// The trap entries' Rust half: INT 0x80, the timer or the recall IPI
/// from CPL3. It returns, and the stub resumes what was interrupted, for a
/// call the AP answers by itself, a timer interrupt in a slice the BSP lets
/// go on, and for a timer
/// interrupt or a recall that comes only after its slice ended, while this
/// AP sleeps.
#[unsafe(no_mangle)]
extern "C" fn wolfos_ap_desktop_trap(raw: *mut UserSyscallFrame, entry: u64) {
    let Some(slot) = this_slot() else { crate::halt_forever() };
    let mailbox = &MAILBOXES[slot];
    // SAFETY: the entry passes the frame it pushed on this AP's RSP0 stack.
    let frame = unsafe { &mut *raw };
    // The timer and the recall IPI are local APIC interrupts.
    if entry != ENTRY_INT80 {
        write(EOI, 0);
        if frame.hardware.cs & 3 == 0 && !mailbox.busy.load(Ordering::Relaxed) {
            return;
        }
    }
    // The stall test (ADR-0367): AP 2 stops answering at its twentieth
    // trap from CPL3, with interrupts off, as a CPU that hangs while it
    // holds a program.
    #[cfg(feature = "desktop-ap-stall")]
    {
        static TRAPS: AtomicU32 = AtomicU32::new(0);
        if slot == 1 && TRAPS.fetch_add(1, Ordering::Relaxed) >= 20 {
            loop {
                core::hint::spin_loop();
            }
        }
    }
    mailbox.beat.fetch_add(1, Ordering::Relaxed);
    // 32-bit code in a program that may have none is the BSP's to refuse.
    let user_cs = mailbox.user_cs.load(Ordering::Relaxed);
    let is_short = frame.hardware.cs == user_cs + SHORT_CODE;
    if frame.hardware.cs != user_cs && !is_short || !mailbox.busy.load(Ordering::Relaxed) {
        // Otherwise only CPL3 code runs with interrupts on here.
        crate::halt_forever();
    }
    let state = mailbox.state.load(Ordering::Acquire);
    if entry == ENTRY_INT80 && state == GO && fits(mailbox, frame) {
        let registers = &frame.registers;
        // SAFETY: the AP owns it until it says done.
        let own = unsafe { &mut *mailbox.own.get() };
        let before = Bases::of(own);
        let args = [registers.rdi, registers.rsi, registers.rdx];
        if let Some(answer) = own.answer(registers.rax, args, crate::user_app::ticks(), |at, bytes| copy(at, bytes.len(), user_copy::Access::Read, |n, byte| {
            // SAFETY: `copy` found the byte in the program's memory.
            bytes[n] = unsafe { byte.read_volatile() };
        })) {
            answered(frame, user_cs, answer);
            goes_on(own, before, frame);
            return;
        }
    }
    // Only the hardware timer/recall frames may contain transient RF.
    // Normalize it before either the direct IRET or the BSP's saved-frame
    // validation. An otherwise invalid frame must go back for refusal.
    let irq_valid = if matches!(entry, ENTRY_TIMER | ENTRY_RECALL) {
        if let Some(flags) = crate::user_syscall_abi::program_irq_rflags(frame.hardware.rflags, mailbox.loader.load(Ordering::Relaxed)) {
            frame.hardware.rflags = flags;
            frame.hardware.ss == mailbox.user_ss.load(Ordering::Relaxed)
                && (!is_short || mailbox.loader.load(Ordering::Relaxed))
                && (crate::user_ring_entry::USER_MIN..crate::user_ring_entry::USER_END)
                    .contains(&frame.hardware.rip)
        } else {
            false
        }
    } else {
        false
    };
    // Nothing waits for this AP and the BSP has not called the slice
    // back: the same program goes on with a fresh slice, on the same root
    // and ticket. The BSP clears `keep` before it needs the AP between
    // slices, and a recall still ends this slice.
    // One that shares its time out itself is told so instead.
    // SAFETY: the AP owns it until it says done.
    let own = unsafe { &mut *mailbox.own.get() };
    if entry == ENTRY_TIMER && irq_valid && mailbox.keep.load(Ordering::Acquire) && state == GO
        && (own.traps.takes(VECTOR_CLOCK).is_none() || hand(own, frame, user_cs, (VECTOR_CLOCK, 0, 0)))
    {
        // SAFETY: AP-only field, set once before this AP went online.
        let per_tick = unsafe { *mailbox.per_tick.get() };
        write(INITIAL_COUNT, per_tick.saturating_mul(SLICE_TICKS as u32));
        return;
    }
    // SAFETY: the AP owns the frame until it says done.
    unsafe { (*mailbox.frame.get()).write(*frame) };
    let kind = match entry {
        ENTRY_TIMER => KIND_TIMER,
        ENTRY_RECALL => KIND_RECALLED,
        _ => KIND_SYSCALL,
    };
    back(mailbox, kind)
}

/// Whether a program may go on with `frame`: what the BSP asks of one that comes
/// back to it.
fn fits(mailbox: &Mailbox, frame: &UserSyscallFrame) -> bool {
    let hardware = &frame.hardware;
    let loader = mailbox.loader.load(Ordering::Relaxed);
    let user_cs = mailbox.user_cs.load(Ordering::Relaxed);
    (hardware.cs == user_cs || loader && hardware.cs == user_cs + SHORT_CODE)
        && hardware.ss == mailbox.user_ss.load(Ordering::Relaxed)
        && (crate::user_ring_entry::USER_MIN..crate::user_ring_entry::USER_END).contains(&hardware.rip)
        && crate::user_syscall_abi::program_rflags(hardware.rflags, loader)
        && hardware.rflags & 0x200 != 0
}

/// `each` byte, by its number, of the running program's memory from `at` on, if
/// it all is there and the program may do that with it. The tables are the ones
/// this processor translates the program's own accesses with, and nobody
/// changes them or frees a page before its slice has ended.
fn copy(at: u64, len: usize, access: user_copy::Access, mut each: impl FnMut(usize, *mut u8)) -> bool {
    let hhdm = HHDM.load(Ordering::Relaxed);
    let root = Cr3::read().0.start_address().as_u64();
    // SAFETY: an entry of a table in use, mapped by the HHDM.
    let entry = |physical: u64| Some(unsafe { ((hhdm + physical) as *const u64).read_volatile() });
    let Ok(parts) = user_copy::locate(root, at, len, access, entry, |physical| Some((hhdm + physical) as *mut u8)) else { return false };
    let mut n = 0;
    for (from, len) in parts.into_iter().flatten() {
        for byte in 0..len {
            each(n, from.wrapping_add(byte));
            n += 1;
        }
    }
    true
}

/// Hand the running program a trap, if it handles that.
fn hand(own: &mut Own, frame: &mut UserSyscallFrame, user_cs: u64, trap: (u64, u64, u64)) -> bool {
    let state: Option<State> = own.hand(&state_of(frame, user_cs), trap, |at, record| {
        copy(at, record.len(), user_copy::Access::Write, |n, byte| {
            // SAFETY: `copy` found the byte in memory the program may write.
            unsafe { byte.write_volatile(record[n]) };
        })
    });
    if let Some(state) = &state {
        go_on(frame, user_cs, state);
        goes_on(own, Bases::of(own), frame);
    }
    state.is_some()
}

/// Its segments and bases, which were `before`, are those it goes on with.
fn goes_on(own: &Own, before: Bases, frame: &UserSyscallFrame) {
    let bases = Bases::of(own);
    if own.short {
        user_segments(frame.hardware.ss, bases);
    } else {
        set_bases(before, bases);
    }
}

/// Which stub called `wolfos_ap_desktop_trap` (its second argument).
const ENTRY_INT80: u64 = 0;
const ENTRY_TIMER: u64 = 1;
const ENTRY_RECALL: u64 = 2;

/// An exception on an AP: a desktop program with a fault at CPL3 goes on at once
/// if it handles that, or its slice ends. False for anything else.
pub fn user_fault(frame: &mut UserSyscallFrame, fault: crate::user_trap::Fault) -> bool {
    let Some(slot) = this_slot() else { return false };
    let mailbox = &MAILBOXES[slot];
    if frame.hardware.cs & 3 != 3 || !mailbox.busy.load(Ordering::Relaxed) {
        return false;
    }
    if mailbox.state.load(Ordering::Acquire) == GO && frame.hardware.ss == mailbox.user_ss.load(Ordering::Relaxed) {
        mailbox.beat.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the AP owns it until it says done.
        let own = unsafe { &mut *mailbox.own.get() };
        if hand(own, frame, mailbox.user_cs.load(Ordering::Relaxed), (fault.vector.into(), fault.error, fault.address)) {
            return true;
        }
    }
    mailbox.fault_vector.store(fault.vector, Ordering::Relaxed);
    mailbox.fault_error.store(fault.error, Ordering::Relaxed);
    mailbox.fault_address.store(fault.address, Ordering::Relaxed);
    // SAFETY: the AP owns the frame until it says done.
    unsafe { (*mailbox.frame.get()).write(*frame) };
    back(mailbox, KIND_FAULT)
}

/// The IPI that ends an AP's sleep: that is all it does. One sent while
/// the AP was waking by itself may land in the program it then runs, which
/// goes on as from any clock interrupt, without the transient resume flag.
pub extern "x86-interrupt" fn wake(mut frame: x86_64::structures::idt::InterruptStackFrame) {
    woken(&mut frame);
}

/// The end of an interrupt that does no more than that.
pub fn woken(frame: &mut x86_64::structures::idt::InterruptStackFrame) {
    write(EOI, 0);
    if frame.code_segment.rpl() == x86_64::PrivilegeLevel::Ring3 {
        // SAFETY: only the resume flag changes, which no program relies on.
        unsafe { frame.as_mut().update(|f| f.cpu_flags.remove(x86_64::registers::rflags::RFlags::RESUME_FLAG)) };
    }
}

/// A spurious local APIC interrupt: no EOI.
pub extern "x86-interrupt" fn spurious(_frame: x86_64::structures::idt::InterruptStackFrame) {}

global_asm!(
    ".section .text",
    ".global wolfos_ap_desktop_int80",
    ".type wolfos_ap_desktop_int80, @function",
    "wolfos_ap_desktop_int80:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "mov rdi, rsp",
    "xor esi, esi",
    // As in the timer stub.
    "mov rbx, rsp",
    "and rsp, -16",
    "cld",
    "call wolfos_ap_desktop_trap",
    "mov rsp, rbx",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".size wolfos_ap_desktop_int80, .-wolfos_ap_desktop_int80",
    ".global wolfos_ap_desktop_timer",
    ".type wolfos_ap_desktop_timer, @function",
    "wolfos_ap_desktop_timer:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "mov rdi, rsp",
    "mov esi, 1",
    // RBX is callee-saved and its program value is on the stack: it keeps
    // the frame's address across the call, for the way straight back.
    "mov rbx, rsp",
    "and rsp, -16",
    "cld",
    "call wolfos_ap_desktop_trap",
    "mov rsp, rbx",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".size wolfos_ap_desktop_timer, .-wolfos_ap_desktop_timer",
    ".global wolfos_ap_desktop_recall",
    ".type wolfos_ap_desktop_recall, @function",
    "wolfos_ap_desktop_recall:",
    "push rax", "push rbx", "push rcx", "push rdx", "push rsi", "push rdi", "push rbp",
    "push r8", "push r9", "push r10", "push r11", "push r12", "push r13", "push r14", "push r15",
    "mov rdi, rsp",
    "mov esi, 2",
    // As in the timer stub.
    "mov rbx, rsp",
    "and rsp, -16",
    "cld",
    "call wolfos_ap_desktop_trap",
    "mov rsp, rbx",
    "pop r15", "pop r14", "pop r13", "pop r12", "pop r11", "pop r10", "pop r9", "pop r8",
    "pop rbp", "pop rdi", "pop rsi", "pop rdx", "pop rcx", "pop rbx", "pop rax",
    "iretq",
    ".size wolfos_ap_desktop_recall, .-wolfos_ap_desktop_recall",
);

unsafe extern "C" {
    fn wolfos_ap_desktop_int80();
    fn wolfos_ap_desktop_timer();
    fn wolfos_ap_desktop_recall();
}

/// The IDT addresses of the two entries.
pub fn int80_address() -> VirtAddr {
    VirtAddr::new(wolfos_ap_desktop_int80 as *const () as usize as u64)
}
pub fn timer_address() -> VirtAddr {
    VirtAddr::new(wolfos_ap_desktop_timer as *const () as usize as u64)
}
pub fn recall_address() -> VirtAddr {
    VirtAddr::new(wolfos_ap_desktop_recall as *const () as usize as u64)
}

// ---- The BSP's side ----

/// The desktop CPU number of mailbox `slot`.
const fn cpu_of(slot: usize) -> usize {
    slot + 1
}

/// Whether desktop CPU `cpu` (1 to `MAX_APS`) is an AP that came online
/// with the BSP's own user selectors.
pub fn online(cpu: usize, user_cs: u64, user_ss: u64) -> bool {
    let Some(mailbox) = mailbox(cpu) else { return false };
    mailbox.online.load(Ordering::Acquire)
        && mailbox.user_cs.load(Ordering::Relaxed) == user_cs
        && mailbox.user_ss.load(Ordering::Relaxed) == user_ss
}

/// Whether AP `cpu` is in its service loop.
#[cfg(protected_desktop)]
pub fn serves(cpu: usize) -> bool {
    mailbox(cpu).is_some_and(|mailbox| mailbox.online.load(Ordering::Acquire))
}

/// The mailbox of desktop CPU `cpu`.
fn mailbox(cpu: usize) -> Option<&'static Mailbox> {
    cpu.checked_sub(1).and_then(|slot| MAILBOXES.get(slot))
}

/// A mailbox's state.
pub fn state(cpu: usize) -> u8 {
    mailbox(cpu).map_or(IDLE, |m| m.state.load(Ordering::Acquire))
}

/// Order a slice of the process with `root` and registers `frame` on `cpu`.
/// The mailbox must be idle.
pub fn order(cpu: usize, root: u64, frame: &UserSyscallFrame, fpu: &crate::fpu_state::Area, own: &Own) -> bool {
    let Some(m) = mailbox(cpu) else { return false };
    if m.state.load(Ordering::Acquire) != IDLE {
        return false;
    }
    // SAFETY: the mailbox is idle: the BSP owns the frame and the area.
    unsafe {
        (*m.frame.get()).write(*frame);
        *m.fpu.get() = *fpu;
        *m.own.get() = *own;
    }
    m.root.store(root, Ordering::Relaxed);
    m.loader.store(own.short, Ordering::Relaxed);
    m.kind.store(0, Ordering::Relaxed);
    publish(m, ORDERED);
    true
}

/// Put work in an idle AP's mailbox and wake it if it sleeps.
fn publish(m: &Mailbox, state: u8) {
    m.state.store(state, Ordering::SeqCst);
    if m.rest.must_ring() {
        // Not sent: the watch rings again (`user_app`).
        let _ = send(m, WAKE_VECTOR);
    }
}

/// Wake AP `cpu`, whatever it is doing: a live one that runs no program
/// counts a beat (ADR-0461).
pub fn ring(cpu: usize) {
    if let Some(m) = mailbox(cpu) {
        let _ = send(m, WAKE_VECTOR);
    }
}

/// The CR3 the AP reports: after loading the root (LOADED), or after
/// coming back (DONE).
pub fn reported_cr3(cpu: usize) -> u64 {
    mailbox(cpu).map_or(0, |m| m.cr3.load(Ordering::Acquire))
}

/// Clock ticks AP `cpu` has spent running programs so far.
pub fn busy_ticks(cpu: usize) -> u64 {
    mailbox(cpu).map_or(0, |m| m.busy_ticks.load(Ordering::Relaxed))
}

/// Ask idle AP `cpu` to flush its TLB and acknowledge `round` in
/// `barrier`. False if the AP is not idle and online.
///
/// # Safety
/// `barrier` must stay where it is, untouched by the BSP, until
/// `flushed(cpu)` returns.
pub unsafe fn request_flush(cpu: usize, barrier: *mut ShootdownBarrier<CPUS>, round: Round) -> bool {
    let Some(m) = mailbox(cpu) else { return false };
    if !m.online.load(Ordering::Acquire) || m.state.load(Ordering::Acquire) != IDLE {
        return false;
    }
    // SAFETY: the mailbox is idle: the BSP owns the request.
    unsafe { *m.flush.get() = Some((barrier, round)) };
    publish(m, FLUSH);
    true
}

/// Whether AP `cpu` acknowledged the round it was asked to, once it has
/// answered; its mailbox is idle again.
pub fn flushed(cpu: usize) -> Option<bool> {
    let m = mailbox(cpu)?;
    if m.state.load(Ordering::Acquire) != FLUSHED {
        return None;
    }
    let ok = m.flushed_ok.load(Ordering::Relaxed);
    m.state.store(IDLE, Ordering::Release);
    Some(ok)
}

/// BSP: end the slice running on AP `cpu` at once (ADR-0362) with a fixed
/// IPI to that AP's local APIC. False if no slice runs there or the IPI
/// was not sent. A recall that lands just after the slice ended is dropped
/// if the AP sleeps by then, or else ends the next slice early, which costs
/// a slice and nothing else.
pub fn recall(cpu: usize) -> bool {
    let Some(m) = mailbox(cpu) else { return false };
    if !m.online.load(Ordering::Acquire) || m.state.load(Ordering::Acquire) != GO {
        return false;
    }
    send(m, RECALL_VECTOR)
}

/// BSP: send the fixed IPI `vector` to an AP. False if it did not leave.
fn send(m: &Mailbox, vector: u8) -> bool {
    send_to(m.lapic_id.load(Ordering::Relaxed), vector)
}

/// Send the fixed IPI `vector` from this processor to another. Interrupts are
/// off, or nothing in one sends any.
fn send_to(target: u32, vector: u8) -> bool {
    if !icr_idle() {
        return false;
    }
    if X2APIC.load(Ordering::Relaxed) {
        let Ok(ipi) = ipi_layout::x2apic_fixed_ipi(local_id(), target, vector) else { return false };
        command((ipi >> 32) as u32, ipi as u32);
        return true;
    }
    let Ok(ipi) = ipi_layout::directed_fixed_ipi(local_id(), target, vector, read(ipi_layout::ICR_LOW_OFFSET))
    else {
        return false;
    };
    command(ipi.high >> 24, ipi.low);
    icr_idle()
}

/// Whether this processor's last IPI has left its local APIC, waiting a moment.
fn icr_idle() -> bool {
    // An x2APIC command has no delivery status to wait for.
    if X2APIC.load(Ordering::Relaxed) {
        return true;
    }
    for _ in 0..ICR_SPINS {
        if read(ipi_layout::ICR_LOW_OFFSET) & ipi_layout::DELIVERY_PENDING == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// AP `cpu`'s heartbeat so far (ADR-0367).
pub fn beat(cpu: usize) -> u64 {
    mailbox(cpu).map_or(0, |m| m.beat.load(Ordering::Relaxed))
}

/// Let the slice on AP `cpu` go straight on when its time runs out
/// (`on`), or come back to the BSP then.
pub fn keep(cpu: usize, on: bool) {
    if let Some(m) = mailbox(cpu) {
        m.keep.store(on, Ordering::Release);
    }
}

/// Let a loaded slice run, or take it back.
pub fn release(cpu: usize, run: bool) {
    if let Some(m) = mailbox(cpu) {
        if m.state.load(Ordering::Acquire) == LOADED {
            m.state.store(if run { GO } else { ABORT }, Ordering::Release);
        }
    }
}

/// A done slice: why it ended and the program's registers, with its
/// x87, SSE and AVX registers copied into `fpu`, and what the AP answered
/// by itself; the mailbox is idle again.
pub fn collect(cpu: usize, fpu: &mut crate::fpu_state::Area) -> Option<(Trap, UserSyscallFrame, Own)> {
    let m = mailbox(cpu)?;
    if m.state.load(Ordering::Acquire) != DONE {
        return None;
    }
    // SAFETY: the AP said done: the BSP owns the area again. A refused
    // slice never loaded it, so it is still the one ordered.
    *fpu = unsafe { *m.fpu.get() };
    // SAFETY: the AP said done: the BSP owns the frame again.
    // A zeroed frame is a valid one: it holds only integers.
    let (frame, own) = unsafe { ((*m.frame.get()).assume_init(), *m.own.get()) };
    let trap = match m.kind.load(Ordering::Relaxed) {
        KIND_SYSCALL => Trap::Syscall,
        KIND_TIMER => Trap::Timer,
        KIND_RECALLED => Trap::Recalled,
        KIND_FAULT => Trap::Fault(crate::user_trap::Fault {
            vector: m.fault_vector.load(Ordering::Relaxed),
            error: m.fault_error.load(Ordering::Relaxed),
            address: m.fault_address.load(Ordering::Relaxed),
        }),
        _ => Trap::Refused,
    };
    m.state.store(IDLE, Ordering::Release);
    Some((trap, frame, own))
}

/// Whether an AP has something for the BSP.
fn told() -> bool {
    MAILBOXES.iter().any(|m| matches!(m.state.load(Ordering::SeqCst), LOADED | DONE | FLUSHED))
}

/// The BSP: run `halt`, which ends at any interrupt, unless an AP has
/// something for it; one that has something meanwhile sends an interrupt.
/// Interrupts are off before.
pub fn rest(halt: impl FnOnce()) {
    BSP_REST.sleep(told, halt);
}

/// The BSP's local APIC as a device's message names it, once it takes
/// interrupts.
#[cfg(protected_desktop)]
pub fn boot_cpu() -> Option<u8> {
    if BASE.load(Ordering::Acquire) == 0 || read(SVR) & 1 << 8 == 0 {
        return None;
    }
    // A message's destination is an xAPIC one; in x2APIC mode devices are not
    // given the processor (ADR-0601).
    if X2APIC.load(Ordering::Relaxed) {
        return None;
    }
    u8::try_from(BSP_ID.load(Ordering::Relaxed)).ok().filter(|id| *id != 0xff)
}

/// The local APIC's timer of the BSP, which nothing else uses.
pub mod boot_timer {
    use super::*;

    /// Have it run down from `count`, and interrupt at 0 if `rings`. None if
    /// the APIC is not mapped or not in use.
    pub fn start(count: u32, rings: bool) -> Option<()> {
        if BASE.load(Ordering::Acquire) == 0 || read(SVR) & 1 << 8 == 0 {
            return None;
        }
        write(SVR, read(SVR) & !0xff | u32::from(SPURIOUS_VECTOR));
        write(DIVIDE, DIVIDE_16);
        write(LVT_TIMER, if rings { 0 } else { MASKED } | u32::from(WAKE_VECTOR));
        write(INITIAL_COUNT, count);
        Some(())
    }
    pub fn left() -> u32 {
        read(CURRENT_COUNT)
    }
    pub fn stop() {
        write(LVT_TIMER, MASKED | u32::from(WAKE_VECTOR));
        write(INITIAL_COUNT, 0);
    }
}

/// Ticks the BSP slept past, with no program on any processor.
pub fn skip(ticks: u64) {
    ALL_TICKS.fetch_add(ticks, Ordering::Relaxed);
}

/// The BSP's clock tick: count each CPU's busy ticks, the BSP's when
/// `bsp_busy`.
pub fn sample(bsp_busy: bool) {
    ALL_TICKS.fetch_add(1, Ordering::Relaxed);
    if bsp_busy {
        BSP_BUSY_TICKS.fetch_add(1, Ordering::Relaxed);
    }
    for m in &MAILBOXES {
        if m.busy.load(Ordering::Relaxed) {
            m.busy_ticks.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Ticks so far, and each CPU's busy ticks: the BSP's, then the APs',
/// `None` for an AP that is not online.
pub fn usage() -> (u64, [Option<u64>; CPUS]) {
    let mut busy = [None; CPUS];
    busy[0] = Some(BSP_BUSY_TICKS.load(Ordering::Relaxed));
    for (slot, m) in MAILBOXES.iter().enumerate() {
        if m.online.load(Ordering::Acquire) {
            busy[cpu_of(slot)] = Some(m.busy_ticks.load(Ordering::Relaxed));
        }
    }
    (ALL_TICKS.load(Ordering::Relaxed), busy)
}

/// The processors' part in the machine's sleep (ADR-0506).
#[cfg(protected_desktop)]
pub mod machine_sleep {
    use super::*;
    use crate::suspend::{self, Stage};

    /// What a reset clears of a local APIC: the task priority, the logical
    /// destination and its format, and the local vectors. The spurious
    /// register, which turns the APIC on, comes first: a vector written before
    /// that is masked.
    const KEPT: [usize; 11] = [SVR, 0x80, 0xe0, 0xd0, DIVIDE, LVT_TIMER, 0x330, 0x340, 0x350, 0x360, 0x370];

    /// The registers of the processor this runs on.
    pub struct Lapic([u32; KEPT.len()]);

    impl Lapic {
        /// None while the APIC is not mapped or not in the mode it is used in.
        pub fn save() -> Option<Self> {
            (BASE.load(Ordering::Acquire) != 0).then(|| Self(KEPT.map(read)))
        }
        pub fn restore(&self) {
            KEPT.into_iter().zip(self.0).for_each(|(register, value)| write(register, value));
        }
    }

    /// The pages the APs keep their state in: one zeroed frame each, mapped by
    /// the HHDM.
    pub fn set_page(slot: usize, page: u64) {
        MAILBOXES[slot].page.store(page, Ordering::Release);
    }

    /// The AP's side: keep everything and stop, and come back from there.
    pub(super) fn doze(mailbox: &Mailbox) {
        let page = mailbox.page.load(Ordering::Acquire) as *mut u8;
        let Some(lapic) = Lapic::save().filter(|_| !page.is_null()) else { return };
        // SAFETY: the page is this AP's alone, interrupts are off in the
        // service loop, and nothing else runs on this stack.
        unsafe { suspend::doze(page, dozing) };
        lapic.restore();
        write(INITIAL_COUNT, 0);
    }

    extern "C" fn dozing(_page: *mut u8) -> u64 {
        // What the caches hold is lost with the processor's power.
        // SAFETY: writes back and empties this processor's caches.
        unsafe { asm!("wbinvd", options(nostack, preserves_flags)) };
        if let Some(slot) = this_slot() {
            MAILBOXES[slot].state.store(DOZING, Ordering::Release);
        }
        crate::halt_forever()
    }

    /// Wait up to `ms` milliseconds for `done`. Nearly all of it is spent looking at
    /// memory: a BSP that writes to ports without a break keeps QEMU's one lock
    /// from the very processor it waits for. Without a clock, or with one that
    /// stands still, `pause` counts.
    fn waited(ms: u64, done: impl Fn() -> bool) -> bool {
        const LOOKS: u32 = 5_000;
        let since = crate::hpet_clock::now_ms();
        let mut last = since;
        let mut still = 0;
        loop {
            for _ in 0..LOOKS {
                if done() {
                    return true;
                }
                core::hint::spin_loop();
            }
            let now = crate::hpet_clock::now_ms();
            if let (Some(since), Some(now)) = (since, now) && now.saturating_sub(since) >= ms {
                return false;
            }
            if now.is_none() || now == last {
                suspend::pause(50);
                still += 1;
                if still >= 20 * ms {
                    return false;
                }
            }
            last = now;
        }
    }

    fn becomes(cpu: usize, wanted: u8) -> bool {
        waited(1000, || state(cpu) == wanted)
    }

    /// BSP: have an online, idle AP keep its state and stop. False if it does
    /// not say so within a second.
    pub fn stop(cpu: usize) -> bool {
        let Some(m) = mailbox(cpu).filter(|m| m.state.load(Ordering::Acquire) == IDLE) else { return false };
        publish(m, DOZE);
        becomes(cpu, DOZING)
    }

    /// BSP: an INIT for every other processor, whatever it does: also for one
    /// that is not online yet, was given up, or has no mailbox. From then on
    /// it runs nothing and touches no memory until it is started.
    pub fn reset_others() -> bool {
        const ALL_BUT_SELF: u32 = 0b11 << 18;
        write(ipi_layout::ICR_LOW_OFFSET, ALL_BUT_SELF | INIT);
        icr_idle()
    }

    const INIT: u32 = 0x4500;
    const START: u32 = 0x4600;
    fn order(m: &Mailbox, low: u32) -> bool {
        command(m.lapic_id.load(Ordering::Relaxed), low);
        icr_idle()
    }

    /// BSP: start AP `cpu` where `stop` had it: an INIT, which a processor that
    /// was just reset is not hurt by, then the start-up IPI with the
    /// trampoline's page.
    ///
    /// The firmware started all processors too when the machine woke. One that
    /// had no turn on a busy host since then takes the firmware's INIT and this
    /// one for a single one, and may go where the firmware's start-up IPI sent
    /// it, which is nothing any more; another start-up IPI alone would not
    /// reach it. So each try begins with an INIT, but none is sent to a
    /// processor that already has its state back.
    pub fn start(cpu: usize, stage: &Stage) -> bool {
        const TRIES: u32 = 4;
        let Some(m) = mailbox(cpu).filter(|m| m.state.load(Ordering::Acquire) == DOZING) else { return false };
        let page = m.page.load(Ordering::Acquire) as *mut u8;
        stage.aim(page);
        for _ in 0..TRIES {
            if !order(m, INIT) {
                return false;
            }
            waited(10, || false);
            if suspend::is_back(page) {
                // It came as the INIT was sent: nobody knows how far it got.
                return false;
            }
            if !order(m, START | (stage.trampoline >> 12) as u32) {
                return false;
            }
            if waited(500, || suspend::is_back(page)) {
                return becomes(cpu, IDLE);
            }
        }
        // It is given up, and is not to come later by itself.
        order(m, INIT);
        false
    }
}
