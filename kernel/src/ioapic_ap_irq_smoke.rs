//! QEMU-only proof that the verified I/O APIC route can deliver a legacy
//! ISA interrupt to a chosen application processor instead of the BSP, and
//! that retargeting the redirection entry moves delivery from one AP to the
//! next.
//!
//! This is NOT an interrupt-affinity driver. It borrows PIT IRQ0 for one
//! bounded experiment. Every AP, on its own stack and private IDT, enables
//! its own local APIC (done by `ap_ipi_smoke::secondary_wait`), sets IF=1 and
//! waits. The BSP keeps IF=0 throughout and, for each AP in turn, writes the
//! pin's destination to that AP's xAPIC ID, unmasks, waits for the AP to
//! acknowledge `REQUIRED_IRQS` interrupts, masks the pin again and checks
//! that nothing else arrives anywhere while the PIT keeps running.
//!
//! Evidence it collects:
//! - the route comes only from the boot-time topology that passed register
//!   confirmation (`ioapic_probe::verified_topology`);
//! - the PIC is fully masked and the vector is not one the PIC could
//!   produce, so every counted interrupt came through the I/O APIC;
//! - the handler identifies the receiving CPU by reading its own xAPIC ID,
//!   and any interrupt taken by a CPU other than the current target is
//!   counted as `wrong_cpu`;
//! - the BSP's local APIC is software-enabled during the run, so a delivery
//!   that reached it would sit in its IRR; it must stay idle;
//! - each AP writes one EOI to its own local APIC per interrupt, and before
//!   it parks the vector must be neither in service nor requested there;
//! - after the run the redirection entry, the BSP SVR and the PIC masks are
//!   written back and read back. The PIT is left in mode 3 with divisor
//!   65536 (`pit=mode3_65536`), as the earlier BSP flavor documents.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use limine::{memmap::Entry, mp::MpInfo};
use x86_64::VirtAddr;
use x86_64::registers::control::Cr3;
use x86_64::structures::idt::InterruptStackFrame;
use x86_64::structures::paging::{OffsetPageTable, PageTable};

use crate::ioapic_layout::{
    IOAPIC_REDIRECTION_MASKED, IOAPIC_REDIRECTION_PENDING, IOAPIC_REDIRECTION_REMOTE_IRR, IsaRoute,
    isa_route,
};
use crate::ioapic_probe::{
    PROBE_VIRTUAL_ADDRESS, Window, map_device_page, unmap_device_page, verified_topology,
};
use crate::legacy_pit as pit;
use crate::{ap_ipi_smoke, ipi_layout, lapic_irq_layout, serial, smp::MAX_BOOT_CPUS};

/// Outside both 8259 ranges (firmware 0x08..=0x0f/0x70..=0x77, kernel remap
/// 0x20..=0x2f) and distinct from the AP IPI (0xe1) and timer (0xe2)
/// vectors. Its priority class is 4.
pub const VECTOR: u8 = 0x41;
const ISA_IRQ: u8 = 0;
const PAGE_BYTES: u64 = 4096;
const FREQUENCY_HZ: u32 = 100;
const PIT_DIVISOR: u16 = pit::divisor(FREQUENCY_HZ);
const REQUIRED_IRQS: u64 = 8;
/// PIT periods to let an edge accepted just before the mask arrive, with
/// slack for a target vCPU the host briefly deschedules.
const DRAIN_PERIODS: u32 = 2;
/// PIT periods the masked pin is watched; a leaking route would deliver.
const MASKED_PERIODS: u32 = 4;
const MAX_SPINS: u64 = 500_000_000;
const WAIT_SPINS: usize = 200_000_000;
const TPR_OFFSET: usize = 0x80;
const ISR_BASE: usize = 0x100;
const IRR_BASE: usize = 0x200;
const NO_TARGET: usize = usize::MAX;

static TARGET: AtomicUsize = AtomicUsize::new(NO_TARGET);
static STOP: AtomicBool = AtomicBool::new(false);
static WRONG_CPU: AtomicU64 = AtomicU64::new(0);
static UNKNOWN_CPU: AtomicU64 = AtomicU64::new(0);
static READY: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static DONE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static FAILED: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static IDLE: [AtomicBool; MAX_BOOT_CPUS] = [const { AtomicBool::new(false) }; MAX_BOOT_CPUS];
static HITS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];
static EOIS: [AtomicU64; MAX_BOOT_CPUS] = [const { AtomicU64::new(0) }; MAX_BOOT_CPUS];

/// Neither in service nor requested at the calling CPU's own local APIC.
fn local_vector_idle(vector: u8) -> bool {
    let bank = 0x10 * usize::from(vector / 32);
    let bit = 1u32 << (vector % 32);
    // SAFETY: the shared UC xAPIC alias was mapped by `ap_ipi_smoke` before
    // any AP started; each CPU reads only its own local APIC through it.
    unsafe {
        ap_ipi_smoke::read(ISR_BASE + bank) & bit == 0
            && ap_ipi_smoke::read(IRR_BASE + bank) & bit == 0
    }
}

fn local_tpr_blocks(vector: u8) -> bool {
    // SAFETY: as for `local_vector_idle`.
    let tpr = unsafe { ap_ipi_smoke::read(TPR_OFFSET) };
    tpr & 0xf0 >= u32::from(vector & 0xf0)
}

/// Taken only on an AP, through its private IDT. Counts the interrupt for
/// the CPU that actually received it and acknowledges at that CPU's LAPIC.
pub extern "x86-interrupt" fn irq(_frame: InterruptStackFrame) {
    let slot = ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id());
    match slot {
        Some(index) => {
            if TARGET.load(Ordering::Acquire) != index {
                WRONG_CPU.fetch_add(1, Ordering::Relaxed);
            }
            HITS[index].fetch_add(1, Ordering::Relaxed);
        }
        None => {
            UNKNOWN_CPU.fetch_add(1, Ordering::Relaxed);
        }
    }
    let (offset, value) = lapic_irq_layout::eoi_write();
    // SAFETY: a fixed I/O APIC delivery made this vector in service on the
    // receiving CPU; exactly one local EOI precedes the IRETQ.
    unsafe { ap_ipi_smoke::write(offset, value) };
    if let Some(index) = slot {
        EOIS[index].fetch_add(1, Ordering::Release);
    }
}

/// AP only, from `ap_ipi_smoke::secondary_wait` with IF=0, its timer masked
/// and its SVR software-enabled. Returns with IF=0; the caller restores the
/// SVR and timer and publishes OFFLINE.
pub fn secondary_run(index: usize) -> bool {
    if index >= MAX_BOOT_CPUS {
        return false;
    }
    if x86_64::instructions::interrupts::are_enabled()
        || ap_ipi_smoke::ap_slot(ap_ipi_smoke::local_id()) != Some(index)
        || local_tpr_blocks(VECTOR)
    {
        // Publish the refusal so the BSP fails fast with a reason.
        FAILED[index].store(true, Ordering::Release);
        DONE[index].store(true, Ordering::Release);
        return false;
    }
    x86_64::instructions::interrupts::enable();
    READY[index].store(true, Ordering::Release);
    // Spin rather than HLT: a STOP published between a check and HLT would
    // otherwise be lost, as no wake-up interrupt follows it.
    while !STOP.load(Ordering::Acquire) {
        core::hint::spin_loop();
    }
    x86_64::instructions::interrupts::disable();
    IDLE[index].store(local_vector_idle(VECTOR), Ordering::Release);
    DONE[index].store(true, Ordering::Release);
    true
}

fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_AP_IRQ_ERROR reason={}\n",
        reason
    ));
    false
}

/// The live page tables. The BSP is the only page-table writer; the APs
/// are spinning in `secondary_run` and never touch the I/O APIC slot.
fn mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    let (cr3_frame, _) = Cr3::read();
    let pml4_va = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    let hhdm_va = VirtAddr::try_new(hhdm).ok()?;
    // SAFETY: CR3 is the live root reachable through the HHDM, and only the
    // BSP edits page tables while this proof runs.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    Some(unsafe { OffsetPageTable::new(pml4, hhdm_va) })
}

fn ap_indices<'a>(cpus: &'a [&'a MpInfo], bsp_id: u32) -> impl Iterator<Item = (usize, u32)> + 'a {
    cpus.iter()
        .enumerate()
        .filter(move |(_, cpu)| cpu.lapic_id != bsp_id)
        .map(|(index, cpu)| (index, cpu.lapic_id))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ApStart {
    Ready,
    /// An AP refused to start (identity, IF or TPR check) and published it.
    Failed,
    TimedOut,
}

fn wait_aps(cpus: &[&MpInfo], bsp_id: u32) -> ApStart {
    for _ in 0..WAIT_SPINS {
        if ap_indices(cpus, bsp_id).any(|(index, _)| FAILED[index].load(Ordering::Acquire)) {
            return ApStart::Failed;
        }
        if ap_indices(cpus, bsp_id).all(|(index, _)| READY[index].load(Ordering::Acquire)) {
            return ApStart::Ready;
        }
        core::hint::spin_loop();
    }
    ApStart::TimedOut
}

fn total_hits(cpus: &[&MpInfo], bsp_id: u32) -> u64 {
    ap_indices(cpus, bsp_id)
        .map(|(index, _)| HITS[index].load(Ordering::Acquire))
        .sum()
}

/// Release the APs and wait until each has parked again with IF=0.
fn stop_aps(cpus: &[&MpInfo], bsp_id: u32) -> bool {
    STOP.store(true, Ordering::Release);
    for _ in 0..WAIT_SPINS {
        if ap_indices(cpus, bsp_id).all(|(index, _)| {
            DONE[index].load(Ordering::Acquire) && ap_ipi_smoke::is_offline(index)
        }) {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// BSP only, IF=0, right after `smp::boot_aps` returned and before any
/// other AP test. Requires at least one AP; the QEMU step runs 2 and 4 vCPUs.
pub fn verify_bsp(bsp_id: u32, hhdm: u64, entries: &[&Entry], cpus: &[&MpInfo]) -> bool {
    if cpus.len() > MAX_BOOT_CPUS {
        // Unreachable after `smp::boot_aps`; the per-CPU arrays cannot index
        // this set, so do not even release the APs through them.
        return fail("cpu_set_unsupported");
    }
    if x86_64::instructions::interrupts::are_enabled() {
        let _ = stop_aps(cpus, bsp_id);
        return fail("bsp_if_enabled");
    }
    if cpus.len() < 2
        || cpus.iter().filter(|cpu| cpu.lapic_id == bsp_id).count() != 1
        || cpus.iter().any(|cpu| cpu.lapic_id > 0xfe)
    {
        let _ = stop_aps(cpus, bsp_id);
        return fail("cpu_set_unsupported");
    }
    let ready = wait_aps(cpus, bsp_id);
    if ready != ApStart::Ready {
        let _ = stop_aps(cpus, bsp_id);
        return fail(if ready == ApStart::Failed {
            "ap_refused_start"
        } else {
            "ap_not_ready"
        });
    }
    let outcome = map_and_run(bsp_id, hhdm, entries, cpus);
    let stopped = stop_aps(cpus, bsp_id);
    let Some((hits, eois)) = outcome else {
        return false;
    };
    if !stopped {
        return fail("ap_not_parked");
    }
    let mut ap_idle = true;
    let mut ap_failed = false;
    let mut ap_eois = 0u64;
    for (index, _) in ap_indices(cpus, bsp_id) {
        ap_idle &= IDLE[index].load(Ordering::Acquire);
        ap_failed |= FAILED[index].load(Ordering::Acquire);
        ap_eois += EOIS[index].load(Ordering::Acquire);
    }
    let final_hits = total_hits(cpus, bsp_id);
    let wrong = WRONG_CPU.load(Ordering::Acquire);
    let unknown = UNKNOWN_CPU.load(Ordering::Acquire);
    let unexpected_ipi = ap_ipi_smoke::ipi_count();
    let spurious = ap_ipi_smoke::spurious_count();
    if !(ap_idle
        && !ap_failed
        && final_hits == hits
        && ap_eois == eois
        && eois == hits
        && wrong == 0
        && unknown == 0
        && unexpected_ipi == 0
        && spurious == 0)
    {
        serial::write_fmt(format_args!(
            "WOLFOS_IOAPIC_AP_IRQ_ERROR reason=ap_evidence hits={} final_hits={} eoi={} ap_eoi={} wrong_cpu={} unknown_cpu={} unexpected_ipi={} spurious={} ap_lapic_idle={} ap_failed={}\n",
            hits,
            final_hits,
            eois,
            ap_eois,
            wrong,
            unknown,
            unexpected_ipi,
            spurious,
            u8::from(ap_idle),
            u8::from(ap_failed),
        ));
        return false;
    }
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_AP_IRQ_OK cpus={} targets={} per_target={} irqs={} eoi={} wrong_cpu=0 spurious=0 unexpected_ipi=0 bsp_if=0 bsp_lapic_idle=1 ap_lapic_idle=1 restored=1 pit=mode3_65536\n",
        cpus.len(),
        cpus.len() - 1,
        REQUIRED_IRQS,
        hits,
        eois,
    ));
    true
}

/// Map the I/O APIC page, run every target phase, unmap. Returns the total
/// interrupts and EOIs counted across all phases, or None after a failure
/// line has been printed.
fn map_and_run(bsp_id: u32, hhdm: u64, entries: &[&Entry], cpus: &[&MpInfo]) -> Option<(u64, u64)> {
    let Some((topology, units)) = verified_topology() else {
        fail("topology_not_verified");
        return None;
    };
    let route = match isa_route(&topology, &units, ISA_IRQ) {
        Ok(route) => route,
        Err(error) => {
            fail(error.reason());
            return None;
        }
    };
    let Some(unit) = units[route.unit] else {
        fail("unit_missing");
        return None;
    };
    if ap_ipi_smoke::local_id() != bsp_id {
        fail("bsp_identity_mismatch");
        return None;
    }
    let ioapic_address = u64::from(unit.declaration.address);
    let ioapic_page = ioapic_address & !(PAGE_BYTES - 1);
    let Some(mut mapper) = mapper(hhdm) else {
        fail("invalid_cr3_or_hhdm");
        return None;
    };
    if let Err(reason) = map_device_page(
        &mut mapper,
        hhdm,
        entries,
        PROBE_VIRTUAL_ADDRESS,
        ioapic_page,
    ) {
        fail(reason);
        return None;
    }
    // SAFETY: the unit's aperture was just mapped UC at the probe slot; the
    // parser proved IOREGSEL/IOWIN lie inside the page.
    let mut window = unsafe { Window::new(PROBE_VIRTUAL_ADDRESS + (ioapic_address - ioapic_page)) };
    let outcome = run(&mut window, route, bsp_id, cpus);
    if !unmap_device_page(&mut mapper, PROBE_VIRTUAL_ADDRESS, ioapic_page) {
        fail("ioapic_unmap_failed");
        return None;
    }
    outcome
}

/// What one target phase observed.
struct Phase {
    delivered: bool,
    hits: u64,
    eois: u64,
    after_mask: u64,
    masked_wait: bool,
    entry_idle: bool,
}

fn run(window: &mut Window, route: IsaRoute, bsp_id: u32, cpus: &[&MpInfo]) -> Option<(u64, u64)> {
    let (low_register, high_register) = route.registers();
    let original_low = window.read(low_register);
    let original_high = window.read(high_register);
    if original_low & IOAPIC_REDIRECTION_MASKED == 0 {
        // Firmware left the pin live; never take over a route in use.
        fail("pin_not_masked_on_entry");
        return None;
    }

    let pic_masks = pit::pic_masks();
    pit::set_pic_masks(0xffff);
    if pit::pic_masks() != 0xffff {
        pit::set_pic_masks(pic_masks);
        fail("pic_mask_readback_mismatch");
        return None;
    }
    // Software-enable the BSP's local APIC so that a delivery that reached
    // it would be latched in its IRR; IF stays 0, so it is never serviced.
    let svr_offset = lapic_irq_layout::SPURIOUS_VECTOR_OFFSET;
    // SAFETY: the BSP reads and writes only its own LAPIC through the
    // shared UC alias installed before the APs started.
    let original_svr = unsafe { ap_ipi_smoke::read(svr_offset) };
    let Ok(enabled_svr) =
        lapic_irq_layout::enabled_svr(original_svr, ipi_layout::SPURIOUS_VECTOR, VECTOR)
    else {
        pit::set_pic_masks(pic_masks);
        fail("invalid_svr");
        return None;
    };
    // SAFETY: as above; the BSP writes only its own SVR, with IF=0.
    unsafe { ap_ipi_smoke::write(svr_offset, enabled_svr) };
    // SAFETY: as above.
    let svr_ok = unsafe { ap_ipi_smoke::read(svr_offset) } == enabled_svr;
    let bsp_idle_before = local_vector_idle(VECTOR);

    pit::set(pit::MODE2_RATE, PIT_DIVISOR);
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_AP_IRQ_BEGIN isa_irq={} gsi={} pin={} vector={:#x} bsp={} cpus={} hz={} required={}\n",
        route.irq,
        route.gsi,
        route.pin,
        VECTOR,
        bsp_id,
        cpus.len(),
        FREQUENCY_HZ,
        REQUIRED_IRQS,
    ));

    let mut totals = Some((0u64, 0u64));
    if !svr_ok || !bsp_idle_before {
        fail(if svr_ok {
            "bsp_vector_busy"
        } else {
            "svr_readback_mismatch"
        });
        totals = None;
    }
    if totals.is_some() {
        for (index, dest) in ap_indices(cpus, bsp_id) {
            let Ok((masked_low, high)) = route.redirection(VECTOR, dest, true) else {
                fail("invalid_entry");
                totals = None;
                break;
            };
            match phase(window, route, cpus, bsp_id, index, masked_low, high) {
                Some(phase) => {
                    serial::write_fmt(format_args!(
                        "WOLFOS_IOAPIC_AP_IRQ_TARGET index={} dest={} hits={} eoi={} delivered={} after_mask={} masked_wait={} entry_idle={}\n",
                        index,
                        dest,
                        phase.hits,
                        phase.eois,
                        u8::from(phase.delivered),
                        phase.after_mask,
                        u8::from(phase.masked_wait),
                        u8::from(phase.entry_idle),
                    ));
                    let good = phase.delivered
                        && phase.hits >= REQUIRED_IRQS
                        && phase.eois == phase.hits
                        && phase.after_mask == 0
                        && phase.masked_wait
                        && phase.entry_idle;
                    if !good {
                        fail("target_evidence");
                        totals = None;
                        break;
                    }
                    if let Some((hits, eois)) = totals.as_mut() {
                        *hits += phase.hits;
                        *eois += phase.eois;
                    }
                }
                None => {
                    fail("entry_readback_mismatch");
                    totals = None;
                    break;
                }
            }
        }
    }
    TARGET.store(NO_TARGET, Ordering::Release);
    let bsp_idle = local_vector_idle(VECTOR);

    // Restore in reverse order of change.
    pit::set(pit::MODE3_SQUARE, 0);
    window.write(low_register, original_low);
    window.write(high_register, original_high);
    // SAFETY: as above; restores the BSP's own SVR read at the start.
    unsafe { ap_ipi_smoke::write(svr_offset, original_svr) };
    pit::set_pic_masks(pic_masks);
    let restored = window.read(low_register) == original_low
        && window.read(high_register) == original_high
        // SAFETY: as above.
        && unsafe { ap_ipi_smoke::read(svr_offset) } == original_svr
        && pit::pic_masks() == pic_masks;

    let totals = totals?;
    if !bsp_idle || !restored {
        serial::write_fmt(format_args!(
            "WOLFOS_IOAPIC_AP_IRQ_ERROR reason=bsp_evidence bsp_lapic_idle={} restored={}\n",
            u8::from(bsp_idle),
            u8::from(restored),
        ));
        return None;
    }
    Some(totals)
}

/// One target: point the masked pin at `dest`, unmask, wait for the AP's
/// acknowledged interrupts, mask, drain, then watch the masked pin.
/// None if the entry did not read back as written.
fn phase(
    window: &mut Window,
    route: IsaRoute,
    cpus: &[&MpInfo],
    bsp_id: u32,
    index: usize,
    masked_low: u32,
    high: u32,
) -> Option<Phase> {
    let (low_register, high_register) = route.registers();
    // Destination first, then the masked low half; both read back before
    // anything can be delivered.
    window.write(high_register, high);
    window.write(low_register, masked_low);
    if window.read(high_register) != high || window.read(low_register) != masked_low {
        return None;
    }
    TARGET.store(index, Ordering::Release);
    let start_hits = HITS[index].load(Ordering::Acquire);
    let start_eois = EOIS[index].load(Ordering::Acquire);

    window.write(low_register, masked_low & !IOAPIC_REDIRECTION_MASKED);
    let mut delivered = false;
    for _ in 0..MAX_SPINS {
        if HITS[index].load(Ordering::Acquire) - start_hits >= REQUIRED_IRQS {
            delivered = true;
            break;
        }
        core::hint::spin_loop();
    }
    window.write(low_register, masked_low);
    // The read-back orders the mask write. An edge the target's LAPIC
    // accepted just before it is still owed; let it arrive first.
    let masked_readback = window.read(low_register) == masked_low;
    let drained = pit::wait_periods(DRAIN_PERIODS);
    let baseline = total_hits(cpus, bsp_id);
    let masked_wait = pit::wait_periods(MASKED_PERIODS) && drained && masked_readback;
    let after_mask = total_hits(cpus, bsp_id) - baseline;
    let settled = window.read(low_register);
    let entry_idle = settled & (IOAPIC_REDIRECTION_PENDING | IOAPIC_REDIRECTION_REMOTE_IRR) == 0;
    Some(Phase {
        delivered,
        hits: HITS[index].load(Ordering::Acquire) - start_hits,
        eois: EOIS[index].load(Ordering::Acquire) - start_eois,
        after_mask,
        masked_wait,
        entry_idle,
    })
}
