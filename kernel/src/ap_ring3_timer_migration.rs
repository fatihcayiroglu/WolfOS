//! Feature-isolated xAPIC source for the actual CPL3 migration test.
//! The alias is supervisor-only, shared by private root grafts and retained
//! until the VM exits. No external device IRQs or source-CPU stack transfer.
use super::*;
use crate::{lapic_irq_layout as irq_layout, lapic_timer_layout as layout,
    lapic_timer_plan, lapic_layout, lapic_probe, lapic_mmio};
use core::sync::atomic::AtomicU64;
use limine::memmap::Entry;
use x86_64::{PhysAddr, structures::paging::{
    FrameAllocator, Mapper, Page, PageTableFlags, PhysFrame, Size4KiB, Translate,
}};

pub(crate) const TIMER_VECTOR: u8 = 0xe5;
const VA: u64 = 0xffff_c000_0000_3000;
const SPURIOUS: u8 = 0xff;
const COUNT: u32 = 262_144;
const TPR: usize = 0x80;
const ISR: usize = 0x100 + ((TIMER_VECTOR as usize / 32) * 16);
const ISR_BIT: u32 = 1 << (TIMER_VECTOR % 32);
static BASE: AtomicU64 = AtomicU64::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static ARMED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static ACKED: AtomicUsize = AtomicUsize::new(0);
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static IRQ_RIP: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
static IRQ_FLAGS: [AtomicU64; GUESTS] = [const { AtomicU64::new(0) }; GUESTS];

struct Tables;
// SAFETY: PMM owns these unique frames; shared kernel MMIO page tables
// remain allocated for the VM lifetime and are outside the user lease.
unsafe impl FrameAllocator<Size4KiB> for Tables {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        Some(PhysFrame::containing_address(PhysAddr::new(pmm::allocate_frame()?)))
    }
}
pub(crate) fn prepare_timer_bsp(hhdm: u64, bsp: u32, entries: &[&Entry]) -> bool {
    if !local_ok() || BASE.load(Ordering::Acquire) != 0 { return false; }
    let Some(base) = lapic_probe::bsp_mmio_base(bsp) else { return false; };
    if !lapic_mmio::safe_mmio_region(base, entries) { return false; }
    // SAFETY: BSP before the AP release. No simultaneous mapper.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else { return false; };
    let va = VirtAddr::new(VA);
    if mapper.translate_addr(va).is_some() { return false; }
    let flags = PageTableFlags::PRESENT | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE | PageTableFlags::WRITE_THROUGH | PageTableFlags::NO_EXECUTE;
    let Ok(flush) = (unsafe { mapper.map_to(Page::<Size4KiB>::containing_address(va),
        PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(base)), flags, &mut Tables) })
    else { return false; };
    flush.flush();
    if mapper.translate_addr(va).map(|v| v.as_u64()) != Some(base) || local_id() != bsp {
        return false;
    }
    BASE.store(base, Ordering::Release);
    true
}
fn read(offset: usize) -> u32 { unsafe { ((VA as usize + offset) as *const u32).read_volatile() } }
fn write(offset: usize, value: u32) { unsafe { ((VA as usize + offset) as *mut u32).write_volatile(value); } }
fn local_id() -> u32 { read(0x20) >> 24 }
fn identity_ok() -> bool {
    let low: u32;
    let high: u32;
    unsafe { asm!("rdmsr", in("ecx") lapic_layout::IA32_APIC_BASE_MSR, out("eax") low, out("edx") high,
        options(nomem, nostack, preserves_flags)); }
    lapic_layout::parse_apic_base((u64::from(high) << 32) | u64::from(low))
        .is_ok_and(|b| !b.bsp && !b.x2apic && b.physical_address == BASE.load(Ordering::Acquire))
        && local_id() == lapic()
}
pub extern "x86-interrupt" fn timer_spurious(_frame: x86_64::structures::idt::InterruptStackFrame) {
    // Unexpected in isolated fixture. Never EOI a spurious vector.
    fail_ap(60)
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn arm(p: Plan, slot: usize, frame: &KernelTrapFrame) -> bool {
    let bit = 1 << slot;
    if !identity_ok() || frame.hardware.rip != p.base() + FIRST_RIP || frame.hardware.rflags != 3
        || frame.registers != expected(slot) || !stack_ok(p, slot) || nonce(p, slot) != Some(FIRST_NONCE[slot])
        || release_byte(p, slot) != Some(0) || ARMED.fetch_or(bit, Ordering::AcqRel) & bit != 0
        || ACKED.load(Ordering::Acquire) & bit != 0 || read(ISR) & ISR_BIT != 0
    { return false; }
    start_local()
}

fn prepare_local() -> Option<lapic_timer_plan::OneShotTimerPlan> {
    if !local_ok() || !identity_ok() || read(ISR) & ISR_BIT != 0 { return None; }
    let Ok(svr) = irq_layout::enabled_svr(read(irq_layout::SPURIOUS_VECTOR_OFFSET), SPURIOUS, TIMER_VECTOR)
    else { return None; };
    let Ok(plan) = lapic_timer_plan::one_shot_timer_plan(TIMER_VECTOR, 16, COUNT) else { return None; };
    // Mask external LINT and all present non-timer LVTs. The fixture
    // owns this AP until halt; no other driver may use this local APIC.
    let max = (read(0x30) >> 16) & 0xff;
    if max < 5 { return None; }
    for offset in [0x330, 0x340, 0x350, 0x360, 0x370] {
        write(offset, read(offset) | layout::LVT_MASKED);
    }
    if max >= 6 { write(0x2f0, read(0x2f0) | layout::LVT_MASKED); }
    write(TPR, 0);
    write(irq_layout::SPURIOUS_VECTOR_OFFSET, svr);
    for op in plan.preparation { write(op.offset, op.value); }
    Some(plan)
}
#[cfg(feature = "ap-ring3-blocking-scheduler-smoke")]
pub(super) fn prepare_stopped_local() -> bool {
    prepare_local().is_some() && stopped_local()
}
pub(super) fn start_local() -> bool {
    let Some(plan) = prepare_local() else { return false; };
    write(plan.arm.offset, plan.arm.value);
    write(plan.start.offset, plan.start.value);
    read(layout::LVT_TIMER_OFFSET) == plan.arm.value
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn capture_valid(p: Plan, slot: usize, frame: &KernelTrapFrame) -> bool {
    let rip = frame.hardware.rip;
    let flags = frame.hardware.rflags;
    // Some emulators expose RF in asynchronous saved frames. It is the
    // only tolerated extra flag; it is not carried into destination IRET.
    let clean = flags & !(1 << 16);
    let offset = rip.checked_sub(p.base());
    let flag_ok = match offset {
        Some(v) if v == FIRST_RIP || v == FIRST_RIP+2 => clean == 0x203 || clean == 0x246,
        Some(v) if v == FIRST_RIP+9 => clean == 0x246,
        _ => false,
    };
    flag_ok && release_byte(p, slot) == Some(0)
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn capture(p: Plan, slot: usize, frame: &KernelTrapFrame) -> bool {
    let bit = 1 << slot;
    if !identity_ok() || !capture_valid(p, slot, frame) || ARMED.load(Ordering::Acquire) & bit == 0
        || ACKED.load(Ordering::Acquire) & bit != 0 || read(ISR) & ISR_BIT == 0
        || read(layout::CURRENT_COUNT_OFFSET) != 0
    { return false; }
    if !ack_local() { return false; }
    IRQ_RIP[slot].store(frame.hardware.rip, Ordering::Relaxed);
    IRQ_FLAGS[slot].store(frame.hardware.rflags, Ordering::Relaxed);
    ACKED.fetch_or(bit, Ordering::AcqRel) & bit == 0
}

pub(super) fn ack_local() -> bool {
    if !local_ok() || !identity_ok() || read(ISR) & ISR_BIT == 0
        || read(layout::CURRENT_COUNT_OFFSET) != 0 { return false; }
    let Ok(lvt) = layout::parse_lvt(read(layout::LVT_TIMER_OFFSET)) else { return false; };
    if lvt.vector != TIMER_VECTOR || lvt.mode != layout::TimerMode::OneShot || lvt.masked { return false; }
    write(layout::LVT_TIMER_OFFSET, read(layout::LVT_TIMER_OFFSET) | layout::LVT_MASKED);
    write(layout::INITIAL_COUNT_OFFSET, 0);
    write(irq_layout::EOI_OFFSET, 0);
    if read(ISR) & ISR_BIT != 0 || read(layout::CURRENT_COUNT_OFFSET) != 0
        || read(layout::INITIAL_COUNT_OFFSET) != 0 || read(layout::LVT_TIMER_OFFSET) & layout::LVT_MASKED == 0
    { return false; }
    true
}
#[cfg(any(test, feature = "ap-ring3-repeated-scheduler-smoke"))]
pub(super) fn stopped_local() -> bool {
    local_ok() && identity_ok() && read(ISR) & ISR_BIT == 0
        && read(layout::CURRENT_COUNT_OFFSET) == 0 && read(layout::INITIAL_COUNT_OFFSET) == 0
        && read(layout::LVT_TIMER_OFFSET) & layout::LVT_MASKED != 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
fn release_byte(p: Plan, slot: usize) -> Option<u8> {
    ptr(p.hhdm, p.guests[slot].frames[4]).map(|v| unsafe { v.add(1).read_volatile() })
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn release_peer(p: Plan, slot: usize, frame: &mut KernelTrapFrame) -> bool {
    if ACKED.load(Ordering::Acquire) != BOTH || frame.hardware.rip != IRQ_RIP[slot].load(Ordering::Acquire)
        || frame.hardware.rflags != IRQ_FLAGS[slot].load(Ordering::Acquire) || !capture_valid(p, slot, frame)
    { return false; }
    frame.hardware.rflags &= !(1 << 16);
    let Some(data) = ptr(p.hhdm, p.guests[slot].frames[4]) else { return false; };
    // Destination exclusively owns the root and data at this point.
    unsafe { data.add(1).write_volatile(1); }
    release_byte(p, slot) == Some(1)
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn terminal_ok(p: Plan, slot: usize) -> bool {
    identity_ok() && release_byte(p, slot) == Some(1) && ACKED.load(Ordering::Acquire) == BOTH
        && read(ISR) & ISR_BIT == 0 && read(layout::CURRENT_COUNT_OFFSET) == 0
        && read(layout::LVT_TIMER_OFFSET) & layout::LVT_MASKED != 0
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn gap_ok() -> bool {
    ARMED.load(Ordering::Acquire) == BOTH && ACKED.load(Ordering::Acquire) == BOTH
}
#[cfg(any(
    test,
    all(
        feature = "ap-ring3-timer-migration-smoke",
        not(feature = "ap-ring3-repeated-scheduler-smoke"),
    ),
))]
pub(super) fn evidence(slot: usize) -> (u64, u64) {
    (IRQ_RIP[slot].load(Ordering::Acquire), IRQ_FLAGS[slot].load(Ordering::Acquire))
}
