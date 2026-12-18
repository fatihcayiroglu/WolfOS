//! Isolated QEMU proof: two native ELF guests on two different APs.
//! Both use the same user virtual addresses, but every user page and
//! page-table page is physically disjoint. Both authenticated first
//! INT80s must overlap while the two private roots are active. Only then
//! do they return to CPL3, write different second values, exit and restore
//! their respective boot CR3. BSP alone audits and releases all 14 frames.
//! This fixed, IF=0 test is a prerequisite for general SMP user scheduling.
use core::arch::{asm, x86_64::__cpuid};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use limine::mp::MpInfo;
use x86_64::{
    VirtAddr,
    instructions::{interrupts as irq, segmentation::{CS, Segment}},
    registers::control::{Cr3, Cr4, Cr4Flags},
};
#[cfg(not(feature = "ap-ring3-context-migration-smoke"))]
use x86_64::structures::idt::InterruptStackFrame;
use crate::{elf64_page_image, elf64_preflight, interrupts, kernel_half_shadow,
            pmm, serial, user_ring_entry::{self, Ring3Entry}};

const GUESTS: usize = 2;
const BOTH: usize = (1 << GUESTS) - 1;
const FRAMES: usize = 7;
const TOTAL: usize = GUESTS * FRAMES;
const PAGE: u64 = 4096;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const ACCESSED: u64 = 1 << 5;
const DIRTY: u64 = 1 << 6;
const NX: u64 = 1 << 63;
const CODE: u64 = 0x401000;
const DATA: u64 = 0x402000;
const STACK: u64 = 0x403000;
const RSP0_BYTES: usize = 16 * 1024;
const CANARY: u64 = 0x574f_4c46_4455_414c;
const SPINS: usize = 400_000_000;
const FIRST_NONCE: [u8; GUESTS] = [0x11, 0x33];
const SECOND_NONCE: [u8; GUESTS] = [0x22, 0x44];
#[cfg(not(feature = "ap-ring3-context-migration-smoke"))]
const ELFS: [&[u8]; GUESTS] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-ap-ring3.elf")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-ap-ring3-peer.elf")),
];

#[cfg(feature = "ap-ring3-context-migration-smoke")]
const ELFS: [&[u8]; GUESTS] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-ap-migrate-0.elf")),
    include_bytes!(concat!(env!("OUT_DIR"), "/wolfos-ap-migrate-1.elf")),
];
const TEXT_BYTES: u64 = if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { 0x147 }
    else if cfg!(feature = "ap-ring3-fx-migration-smoke") { 0x140 }
    else if cfg!(feature = "ap-ring3-timer-migration-smoke") { 0x79 }
    else if cfg!(feature = "ap-ring3-context-migration-smoke") { 0x6d } else { 20 };
const DATA_BYTES: u64 = if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { 0x159 }
    else if cfg!(feature = "ap-ring3-fx-migration-smoke") { 0x158 }
    else if cfg!(feature = "ap-ring3-timer-migration-smoke") { 2 } else { 1 };
#[cfg(feature = "ap-ring3-context-migration-smoke")]
#[path = "ap_ring3_context_migration.rs"]
mod migration;
#[cfg(feature = "ap-ring3-context-migration-smoke")]
pub(crate) use migration::migration_address;
#[cfg(feature = "ap-ring3-timer-migration-smoke")]
pub(crate) use migration::{prepare_timer_bsp, timer_address, timer_spurious, TIMER_VECTOR};

#[repr(align(16))]
struct Stack([u8; RSP0_BYTES]);
struct StackBank(UnsafeCell<[Stack; GUESTS]>);
// SAFETY: BSP initializes once before publishing the plan. The AP owning
// each slot exclusively uses its stack until terminal CR3 departure.
unsafe impl Sync for StackBank {}
static STACKS: StackBank = StackBank(UnsafeCell::new([const { Stack([0; RSP0_BYTES]) }; GUESTS]));

#[derive(Clone, Copy)]
struct Guest {
    index: usize,
    lapic: u32,
    frames: [u64; FRAMES],
    grafts: usize,
}
#[derive(Clone, Copy)]
struct Plan {
    count: usize,
    bsp: u32,
    boot: u64,
    hhdm: u64,
    user_slot: usize,
    before: usize,
    guests: [Guest; GUESTS],
}
impl Plan {
    fn base(self) -> u64 { (self.user_slot as u64) << 39 }
    fn slot(self, index: usize) -> Option<usize> {
        self.guests.iter().position(|guest| guest.index == index)
    }
}
struct PlanCell(UnsafeCell<Option<Plan>>);
// SAFETY: written once by BSP before PREPARED's release, thereafter
// immutable, even after revocation. No AP can get a plan before acquire.
unsafe impl Sync for PlanCell {}
static PLAN: PlanCell = PlanCell(UnsafeCell::new(None));
static PREPARED: AtomicBool = AtomicBool::new(false);
static ERROR: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static FIRST: AtomicUsize = AtomicUsize::new(0);
static OVERLAP: AtomicBool = AtomicBool::new(false);
static DONE: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicBool = AtomicBool::new(false);
static RELEASE_HELD: AtomicBool = AtomicBool::new(false);
static PHASE: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static FIRST_VALUE: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];
static FINAL_VALUE: [AtomicUsize; GUESTS] = [const { AtomicUsize::new(0) }; GUESTS];

fn plan() -> Option<Plan> {
    if !PREPARED.load(Ordering::Acquire) { return None; }
    // SAFETY: immutable after publication. Return a value, never a reference.
    unsafe { *PLAN.0.get() }
}
fn lapic() -> u32 { (__cpuid(1).ebx >> 24) & 255 }
fn cr3() -> u64 { Cr3::read().0.start_address().as_u64() }
fn local_ok() -> bool { !irq::are_enabled() && !Cr4::read().contains(Cr4Flags::PCID) }
fn ptr(hhdm: u64, frame: u64) -> Option<*mut u8> {
    VirtAddr::try_new(hhdm.checked_add(frame)?).ok().map(|v| v.as_mut_ptr::<u8>())
}
fn fail_ap(stage: usize) -> ! {
    let _ = ERROR.compare_exchange(0, stage, Ordering::AcqRel, Ordering::Acquire);
    crate::halt_forever()
}
fn fail_bsp(stage: &str) -> bool {
    serial::write_fmt(format_args!(
        "WOLFOS_AP_RING3_DUAL_ERROR stage={} ap_error={} active={} first={} done={}\n",
        stage, ERROR.load(Ordering::Acquire), ACTIVE.load(Ordering::Acquire),
        FIRST.load(Ordering::Acquire), DONE.load(Ordering::Acquire)));
    false
}
fn bounds(slot: usize) -> (u64, u64) {
    // SAFETY: fixed array; slot always selected from the two-plan directory.
    let low = unsafe { core::ptr::addr_of_mut!((*STACKS.0.get())[slot].0) }.cast::<u8>() as u64;
    (low, low + RSP0_BYTES as u64)
}
fn canary(slot: usize) -> u64 { CANARY ^ slot as u64 }
fn guard_ok(slot: usize) -> bool {
    let (low, high) = bounds(slot);
    low & 15 == 0 && high & 15 == 0 && unsafe {
        (low as *const u64).read_volatile() == canary(slot)
            && (low as *const u64).add(1).read_volatile() == !canary(slot)
    }
}
pub(crate) fn is_target(index: usize) -> bool {
    plan().is_some_and(|p| p.slot(index).is_some())
}
pub(crate) fn rsp0_bounds_for(index: usize) -> Option<(u64, u64)> {
    Some(bounds(plan()?.slot(index)?))
}
pub(crate) fn rsp0_guard_ok_for(index: usize) -> bool {
    plan().and_then(|p| p.slot(index)).is_some_and(guard_ok)
}

/// Read every PML4 entry through a volatile snapshot: the active boot root
/// can acquire hardware A bits. Private roots are unpublished or departed.
unsafe fn table_snapshot(p: *const u8) -> [u64; 512] {
    core::array::from_fn(|i| unsafe { p.cast::<u64>().add(i).read_volatile() })
}
fn all_distinct(frames: &[u64], boot: u64) -> bool {
    frames.iter().enumerate().all(|(i, f)| *f != 0 && *f != boot
        && *f & (PAGE - 1) == 0 && *f < 1 << 52 && !frames[..i].contains(f))
}

/// Materialize the independently linked, trusted position-independent
/// test payload into fresh owned frames and audit every leaf before entry.
/// SAFETY: BSP owns all frames exclusively, and no private root is active.
unsafe fn stage(hhdm: u64, source: &[u64; 512], user_slot: usize,
                frames: &[u64; FRAMES], all: &[u64], elf: &[u8]) -> Option<usize> {
    let mut pages = [core::ptr::null_mut::<u8>(); FRAMES];
    for i in 0..FRAMES {
        pages[i] = ptr(hhdm, frames[i])?;
        unsafe { core::ptr::write_bytes(pages[i], 0, PAGE as usize); }
    }
    let image = elf64_preflight::preflight(elf).ok()?;
    let (rx, rw) = (image.segments[0]?, image.segments[1]?);
    if image.len != 2 || image.entry != CODE
        || rx.virtual_address != CODE || rw.virtual_address != DATA
        || rx.page_start != CODE || rx.page_end != CODE + PAGE
        || rw.page_start != DATA || rw.page_end != DATA + PAGE
        || !rx.executable || rx.writable || rw.executable || !rw.writable
        || rx.file_size != TEXT_BYTES || rx.memory_size != TEXT_BYTES
        || rw.file_size != DATA_BYTES || rw.memory_size != DATA_BYTES { return None; }
    unsafe {
        let text = &mut *pages[3].cast::<[u8; 4096]>();
        let data = &mut *pages[4].cast::<[u8; 4096]>();
        let got = elf64_page_image::materialize_batch(
            elf, [(&rx, CODE), (&rw, DATA)], [&mut *text, &mut *data]).ok()?;
        if !got[0].executable || got[0].writable || got[0].copied as u64 != TEXT_BYTES
            || got[1].executable || !got[1].writable || got[1].copied as u64 != DATA_BYTES
            || data[..if cfg!(feature = "ap-ring3-timer-migration-smoke") { 2 } else { 1 }].iter().any(|&v| v != 0)
            || elf64_page_image::audit_materialized_batch(
                elf, [(&rx, CODE), (&rw, DATA)], [&*text, &*data]) != Ok(got)
        { return None; }
        let pdpt = &mut *pages[0].cast::<[u64; 512]>();
        let pd = &mut *pages[1].cast::<[u64; 512]>();
        let pt = &mut *pages[2].cast::<[u64; 512]>();
        let root = &mut *pages[6].cast::<[u64; 512]>();
        let subtree = PRESENT | WRITE | USER;
        pdpt[0] = frames[1] | subtree;
        pd[2] = frames[2] | subtree;
        pt[1] = frames[3] | PRESENT | USER;
        pt[2] = frames[4] | subtree | NX;
        pt[3] = frames[5] | subtree | NX;
        root[user_slot] = frames[0] | subtree;
        let n = kernel_half_shadow::graft_kernel_half(
            source, root, user_slot, frames[0] | subtree, all).ok()?;
        if kernel_half_shadow::audit_kernel_half(
            source, root, user_slot, frames[0] | subtree, all) != Ok(n) { return None; }
        Some(n)
    }
}

pub(crate) fn prepare_bsp(hhdm: u64, bsp: u32, cpus: &[&MpInfo]) -> bool {
    if !(3..=4).contains(&cpus.len()) || bsp != lapic() || hhdm == 0 || !local_ok()
        || PREPARED.load(Ordering::Relaxed)
        || !cpus.iter().any(|c| c.lapic_id == bsp)
        || cpus.iter().enumerate().any(|(i, c)| c.lapic_id > 255 ||
            cpus[..i].iter().any(|prior| prior.lapic_id == c.lapic_id))
    { return fail_bsp("topology"); }
    let (lo, _hi): (u32, u32);
    unsafe { asm!("rdmsr", in("ecx") 0xc000_0080u32, out("eax") lo, out("edx") _hi,
                  options(nostack, preserves_flags)); }
    if lo & (1 << 11) == 0 { return fail_bsp("nxe"); }
    let mut aps = cpus.iter().enumerate().filter(|(_, cpu)| cpu.lapic_id != bsp);
    let Some((i0, c0)) = aps.next() else { return false; };
    let Some((i1, c1)) = aps.next() else { return false; };
    let boot = cr3();
    let Some(source_ptr) = ptr(hhdm, boot) else { return fail_bsp("boot_pointer"); };
    let source = unsafe { table_snapshot(source_ptr) };
    let Some(user_slot) = (1..256).find(|&i| source[i] == 0) else {
        return fail_bsp("user_slot");
    };
    let before = pmm::statistics().allocated_frames;
    let mut all = [0u64; TOTAL];
    for i in 0..TOTAL {
        let Some(f) = pmm::allocate_frame() else {
            for &old in all[..i].iter().rev() { if pmm::free_frame(old).is_err() { return fail_bsp("allocation_rollback"); } }
            return fail_bsp("allocation");
        };
        all[i] = f;
    }
    if !all_distinct(&all, boot) { return fail_bsp("aliased_lease"); }
    let prepare = || -> Option<Plan> {
        let mut guests = [
            Guest { index: i0, lapic: c0.lapic_id, frames: all[..FRAMES].try_into().ok()?, grafts: 0 },
            Guest { index: i1, lapic: c1.lapic_id, frames: all[FRAMES..].try_into().ok()?, grafts: 0 },
        ];
        if ELFS[0] == ELFS[1] { return None; }
        for (slot, guest) in guests.iter_mut().enumerate() {
            // SAFETY: all frames are distinct and exclusively BSP-owned.
            guest.grafts = unsafe { stage(hhdm, &source, user_slot,
                &guest.frames, &all, ELFS[slot]) }?;
            let (low, _) = bounds(slot);
            unsafe {
                (low as *mut u64).write_volatile(canary(slot));
                (low as *mut u64).add(1).write_volatile(!canary(slot));
            }
            if !guard_ok(slot) { return None; }
        }
        if unsafe { source_ptr.cast::<u64>().add(user_slot).read_volatile() } != 0
            || pmm::statistics().allocated_frames != before + TOTAL { return None; }
        Some(Plan { count: cpus.len(), bsp, boot, hhdm, user_slot, before, guests })
    };
    let Some(p) = prepare() else {
        // Nothing has been published or activated. Scrub only validated
        // mapped pages and free the original lease. Boot still fails closed.
        for &f in all.iter().rev() {
            if let Some(page) = ptr(hhdm, f) { unsafe { core::ptr::write_bytes(page, 0, PAGE as usize); } }
            if pmm::free_frame(f).is_err() { return fail_bsp("stage_rollback"); }
        }
        return fail_bsp("stage");
    };
    unsafe { *PLAN.0.get() = Some(p); }
    PREPARED.store(true, Ordering::Release);
    true
}

pub(crate) fn secondary(index: usize) {
    let Some(p) = plan() else { return; };
    let Some(slot) = p.slot(index) else { return; };
    let g = p.guests[slot];
    let Some((cs, ss, rsp0)) = interrupts::ap_ring3_cpu_state(index) else { fail_ap(1); };
    let rip = p.base() + CODE;
    let rsp = p.base() + STACK + PAGE;
    if !local_ok() || cr3() != p.boot || lapic() != g.lapic
        || !guard_ok(slot) || user_ring_entry::validate(Ring3Entry {
            rip, user_rsp: rsp, kernel_rsp0: rsp0, user_cs: cs, user_ss: ss, rflags: 2
        }).is_err() { fail_ap(2); }
    #[cfg(feature = "ap-ring3-fx-migration-smoke")]
    if !migration::prepare_fx_cpu(slot) { fail_ap(70); }
    #[cfg(feature = "ap-ring3-repeated-scheduler-smoke")]
    if !migration::initial_claim(slot) { fail_ap(80); }
    // SAFETY: distinct audited roots and private per-AP TSS.RSP0 stacks;
    // no PCID or user-global mappings. Only this AP installs its root.
    unsafe { asm!("mov cr3, {}", in(reg) g.frames[6], options(nostack, preserves_flags)); }
    if cr3() != g.frames[6] || ACTIVE.fetch_or(1 << slot, Ordering::AcqRel) & (1 << slot) != 0 {
        fail_ap(3);
    }
    // Trusted, IF=0 fixture; the private DPL3 INT80 gate performs return.
    unsafe {
        asm!("push {ss}", "push {sp}", "push 2", "push {cs}", "push {ip}", "iretq",
            ss = in(reg) u64::from(ss), sp = in(reg) rsp, cs = in(reg) u64::from(cs),
            ip = in(reg) rip, options(noreturn));
    }
}

fn nonce(p: Plan, slot: usize) -> Option<u8> {
    let data = ptr(p.hhdm, p.guests[slot].frames[4])?;
    // Caller either owns this process at INT80, or observes both APs'
    // first-trap barrier / terminal acknowledgements with acquire ordering.
    Some(unsafe { data.read_volatile() })
}

#[cfg(not(feature = "ap-ring3-context-migration-smoke"))]
pub extern "x86-interrupt" fn interrupt_80(frame: InterruptStackFrame) {
    let Some(p) = plan() else { fail_ap(4); };
    let Some(slot) = p.guests.iter().position(|g| g.lapic == lapic()) else { fail_ap(5); };
    let g = p.guests[slot];
    let Some((cs, ss, rsp0)) = interrupts::ap_ring3_cpu_state(g.index) else { fail_ap(6); };
    let phase = PHASE[slot].load(Ordering::Acquire);
    let observed = nonce(p, slot);
    let bit = 1 << slot;
    let kernel_rsp: u64;
    unsafe { asm!("mov {}, rsp", out(reg) kernel_rsp, options(nomem, nostack, preserves_flags)); }
    if phase >= 2 || !local_ok() || cr3() != g.frames[6] || ACTIVE.load(Ordering::Acquire) & bit == 0
        || CS::get_reg().0 != 8 || frame.code_segment.0 != cs || frame.stack_segment.0 != ss
        || frame.instruction_pointer.as_u64() != p.base() + CODE + if phase == 0 { 9 } else { 18 }
        || frame.stack_pointer.as_u64() != p.base() + STACK + PAGE
        || frame.cpu_flags.bits() != 2
        || kernel_rsp < rsp0 - RSP0_BYTES as u64 || kernel_rsp >= rsp0 || !guard_ok(slot)
        || observed != Some(if phase == 0 { FIRST_NONCE[slot] } else { SECOND_NONCE[slot] })
    { fail_ap(7); }
    if phase == 0 {
        FIRST_VALUE[slot].store(usize::from(observed.unwrap_or(0)), Ordering::Release);
        if PHASE[slot].compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_err() { fail_ap(8); }
        let prior = FIRST.fetch_or(bit, Ordering::AcqRel);
        if prior & bit != 0 { fail_ap(9); }
        if prior == (BOTH ^ bit) {
            // The earlier AP cannot leave its first trap until OVERLAP.
            // Both authenticated CPL3 writes and active CR3s are now live.
            if ACTIVE.load(Ordering::Acquire) != BOTH || DONE.load(Ordering::Acquire) != 0
                || nonce(p, 0) != Some(FIRST_NONCE[0]) || nonce(p, 1) != Some(FIRST_NONCE[1])
            { fail_ap(10); }
            OVERLAP.store(true, Ordering::Release);
        }
        for _ in 0..SPINS {
            if OVERLAP.load(Ordering::Acquire) { break; }
            if ERROR.load(Ordering::Acquire) != 0 { fail_ap(11); }
            core::hint::spin_loop();
        }
        if !OVERLAP.load(Ordering::Acquire) || cr3() != g.frames[6] { fail_ap(12); }
        return; // hardware IRETQ resumes the original CPL3 guest
    }
    if !OVERLAP.load(Ordering::Acquire) || FIRST.load(Ordering::Acquire) != BOTH
        || PHASE[slot].compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire).is_err()
    { fail_ap(13); }
    FINAL_VALUE[slot].store(usize::from(observed.unwrap_or(0)), Ordering::Release);
    if slot == 1 {
        // Deliberately hold the peer at its terminal syscall with its real
        // private CR3 still loaded. BSP must first refuse reclamation.
        if cr3() != g.frames[6] { fail_ap(16); }
        HELD.store(true, Ordering::Release);
        for _ in 0..SPINS {
            if RELEASE_HELD.load(Ordering::Acquire) { break; }
            if ERROR.load(Ordering::Acquire) != 0 { fail_ap(17); }
            core::hint::spin_loop();
        }
        if !RELEASE_HELD.load(Ordering::Acquire) || cr3() != g.frames[6] { fail_ap(18); }
    }
    // SAFETY: terminal trap never returns to the private user root. The
    // current RSP0 stack is supervisor-mapped in both roots.
    unsafe { asm!("mov cr3, {}", in(reg) p.boot, options(nostack, preserves_flags)); }
    if cr3() != p.boot || ACTIVE.fetch_and(!bit, Ordering::AcqRel) & bit == 0 { fail_ap(14); }
    if DONE.fetch_or(bit, Ordering::AcqRel) & bit != 0 { fail_ap(15); }
    crate::halt_forever();
}

fn exact_table(table: &[u64; 512], expected: &[(usize, u64, u64)]) -> bool {
    table.iter().enumerate().all(|(i, &entry)| {
        match expected.iter().find(|(slot, _, _)| *slot == i) {
            Some(&(_, value, hw_bits)) => entry & !hw_bits == value,
            None => entry == 0,
        }
    })
}
fn audit_departed(p: Plan, slot: usize, source: &[u64; 512], all: &[u64]) -> bool {
    let g = p.guests[slot];
    let f = g.frames;
    let snapshots = |i: usize| ptr(p.hhdm, f[i]).map(|v| unsafe { table_snapshot(v) });
    let (Some(pdpt), Some(pd), Some(pt), Some(root)) =
        (snapshots(0), snapshots(1), snapshots(2), snapshots(6)) else { return false; };
    let subtree = PRESENT | WRITE | USER;
    if !exact_table(&pdpt, &[(0, f[1] | subtree, ACCESSED)])
        || !exact_table(&pd, &[(2, f[2] | subtree, ACCESSED)])
        || !exact_table(&pt, &[(1, f[3] | PRESENT | USER, ACCESSED),
            (2, f[4] | subtree | NX, ACCESSED | DIRTY),
            (3, f[5] | subtree | NX, ACCESSED | DIRTY)])
        || root[..256].iter().enumerate().any(|(i, &v)|
            if i == p.user_slot { v & !ACCESSED != f[0] | subtree } else { v != 0 })
        || source[256..].iter().filter(|&&v| v != 0).count() != g.grafts
        || g.grafts == 0 || !guard_ok(slot) || nonce(p, slot) != Some(SECOND_NONCE[slot])
    { return false; }
    #[cfg(feature = "ap-ring3-context-migration-smoke")]
    if !migration::stack_ok(p, slot) { return false; }
    source[256..].iter().zip(root[256..].iter()).all(|(&boot, &private)| {
        if boot == 0 { return private == 0; }
        let phys = boot & kernel_half_shadow::PHYS_MASK;
        boot & PRESENT != 0 && boot & (1 << 7) == 0 && phys != 0 && !all.contains(&phys)
            && private & USER == 0 && private & !ACCESSED == (boot & !USER) & !ACCESSED
    })
}

fn reap_allowed(p: Plan) -> bool {
    PREPARED.load(Ordering::Acquire) && local_ok() && lapic() == p.bsp && cr3() == p.boot
        && DONE.load(Ordering::Acquire) == BOTH && FIRST.load(Ordering::Acquire) == BOTH
        && ACTIVE.load(Ordering::Acquire) == 0 && OVERLAP.load(Ordering::Acquire)
        && ERROR.load(Ordering::Acquire) == 0
        && PHASE.iter().all(|phase| phase.load(Ordering::Acquire) == 2)
        && (0..GUESTS).all(|slot| FIRST_VALUE[slot].load(Ordering::Acquire) == usize::from(FIRST_NONCE[slot])
            && FINAL_VALUE[slot].load(Ordering::Acquire) == usize::from(SECOND_NONCE[slot]))
        && pmm::statistics().allocated_frames == p.before + TOTAL
}

pub(crate) fn verify_bsp() -> bool {
    let Some(p) = plan() else { return fail_bsp("no_plan"); };
    if !local_ok() || lapic() != p.bsp || cr3() != p.boot { return fail_bsp("bsp_root"); }
    #[cfg(feature = "ap-ring3-context-migration-smoke")]
    if !migration::release_gap(p) { return fail_bsp("migration_gap"); }
    for _ in 0..SPINS {
        if ERROR.load(Ordering::Acquire) != 0 { return fail_bsp("ap"); }
        if HELD.load(Ordering::Acquire) && DONE.load(Ordering::Acquire) == 1 { break; }
        core::hint::spin_loop();
    }
    // The second AP explicitly attested its private CR3 before HELD and
    // cannot leave until RELEASE_HELD. Try the same gate used below
    // while that live root is held. No frame may have been freed.
    if !HELD.load(Ordering::Acquire) || DONE.load(Ordering::Acquire) != 1
        || ACTIVE.load(Ordering::Acquire) != 2 || FIRST.load(Ordering::Acquire) != BOTH
        || !OVERLAP.load(Ordering::Acquire) || reap_allowed(p) || plan().is_none()
        || pmm::statistics().allocated_frames != p.before + TOTAL
    { return fail_bsp("held_refusal"); }
    RELEASE_HELD.store(true, Ordering::Release);
    for _ in 0..SPINS {
        if ERROR.load(Ordering::Acquire) != 0 { return fail_bsp("ap"); }
        if DONE.load(Ordering::Acquire) == BOTH { break; }
        core::hint::spin_loop();
    }
    if !reap_allowed(p) { return fail_bsp("terminal"); }
    let all: [u64; TOTAL] = core::array::from_fn(|i| p.guests[i / FRAMES].frames[i % FRAMES]);
    let Some(boot_ptr) = ptr(p.hhdm, p.boot) else { return fail_bsp("boot_ptr"); };
    let source = unsafe { table_snapshot(boot_ptr) };
    if !all_distinct(&all, p.boot) || source[p.user_slot] != 0 ||
        (0..GUESTS).any(|slot| !audit_departed(p, slot, &source, &all))
    { return fail_bsp("audit"); }
    #[cfg(feature = "ap-ring3-context-migration-smoke")]
    if !migration::verify_and_log(p) { return fail_bsp("migration_evidence"); }
    for (slot, g) in p.guests.iter().enumerate() {
        serial::write_fmt(format_args!(
            "{} slot={} index={} lapic={} root={:#x} data={:#x} rsp0={:#x} first={:#x} final={:#x} traps={} restored=1 lease={:#x},{:#x},{:#x},{:#x},{:#x},{:#x},{:#x}\n",
            if cfg!(feature = "ap-ring3-blocking-scheduler-smoke") { "WOLFOS_AP_RING3_BLOCK_GUEST" }
                else if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { "WOLFOS_AP_RING3_REPEAT_GUEST" }
                else if cfg!(feature = "ap-ring3-timer-migration-smoke") { "WOLFOS_AP_RING3_TIMER_MIGRATE_GUEST" }
                else { "WOLFOS_AP_RING3_DUAL_GUEST" },
            slot, g.index, g.lapic, g.frames[6], g.frames[4], bounds(slot).1,
            FIRST_VALUE[slot].load(Ordering::Acquire), FINAL_VALUE[slot].load(Ordering::Acquire),
            if cfg!(feature = "ap-ring3-blocking-scheduler-smoke") { if slot == 0 { 2 } else { 5 } }
            else if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { 7 }
            else if cfg!(feature = "ap-ring3-timer-migration-smoke") { 3 } else { 2 },
            g.frames[0], g.frames[1], g.frames[2], g.frames[3], g.frames[4], g.frames[5], g.frames[6]));
    }
    // Revoke entry before freeing. Both APs are permanently parked on
    // boot CR3 and no peer ever borrowed a private root.
    PREPARED.store(false, Ordering::Release);
    for &f in all.iter().rev() {
        let Some(page) = ptr(p.hhdm, f) else { return fail_bsp("scrub_ptr"); };
        unsafe { core::ptr::write_bytes(page, 0, PAGE as usize); }
        if (0..PAGE as usize).any(|i| unsafe { page.add(i).read_volatile() } != 0)
            || pmm::free_frame(f).is_err() { return fail_bsp("reap"); }
    }
    if pmm::free_frame(all[0]) != Err(pmm::FreeError::DoubleFree)
        || pmm::statistics().allocated_frames != p.before
        || plan().is_some() || cr3() != p.boot { return fail_bsp("final"); }
    serial::write_fmt(format_args!(
        "{} cpus={} bsp={} boot_root={:#x} user_va={:#x} guests=2 overlap=1 held_refused=1 distinct_roots=2 distinct_frames=14 {} terminal_traps=2 restored=2 scrubbed=14 freed=14 pmm_no_leak=1 revoked=1 double_free_denied=1\n",
        if cfg!(feature = "ap-ring3-blocking-scheduler-smoke") { "WOLFOS_AP_RING3_BLOCK_OK" }
        else if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") { "WOLFOS_AP_RING3_REPEAT_OK" }
        else if cfg!(feature = "ap-ring3-fx-migration-smoke") { "WOLFOS_AP_RING3_FX_MIGRATE_OK" }
        else if cfg!(feature = "ap-ring3-timer-migration-smoke") { "WOLFOS_AP_RING3_TIMER_MIGRATE_OK" }
        else if cfg!(feature = "ap-ring3-context-migration-smoke") { "WOLFOS_AP_RING3_MIGRATE_OK" } else { "WOLFOS_AP_RING3_DUAL_OK" },
        p.count, p.bsp, p.boot, p.base() + DATA,
        if cfg!(feature = "ap-ring3-blocking-scheduler-smoke") {
            "block_traps=1 arm_traps=1 arm_iret_returns=1 timer_traps=3 dispatch_iret_returns=4"
        } else if cfg!(feature = "ap-ring3-repeated-scheduler-smoke") {
            "arm_traps=2 arm_iret_returns=2 timer_traps=10 migration_iret_returns=10"
        } else if cfg!(feature = "ap-ring3-timer-migration-smoke") {
            "arm_traps=2 arm_iret_returns=2 timer_traps=2 migration_iret_returns=2"
        } else { "first_traps=2 iret_returns=2" }));
    true
}
