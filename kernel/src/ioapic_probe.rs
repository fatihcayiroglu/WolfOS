//! Boot-time I/O APIC discovery.
//!
//! Every I/O APIC the MADT declares is reached through a transient
//! supervisor-only, non-executable, uncached mapping of its register page.
//! Discovery's only store is to IOREGSEL, which selects the register IOWIN
//! exposes; it writes no redirection entry, ID or arbitration register, so no
//! interrupt is routed, unmasked or retargeted. (`Window::write` exists for the
//! separate QEMU-only routing proof in `ioapic_irq_smoke`.) The mapping is removed before
//! the next unit is touched. A unit that cannot be confirmed leaves the
//! topology "not ready"; interrupts keep their legacy PIC routing.

use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, Ordering};
use limine::memmap::Entry;
use x86_64::registers::control::Cr3;
use x86_64::structures::paging::{
    Mapper, OffsetPageTable, Page, PageTable, PageTableFlags, PhysFrame, Size4KiB, Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::ioapic_layout::{
    IOAPIC_MAX_REDIRECTION_ENTRIES, IOAPIC_REDIRECTION_MASKED, IOAPIC_REG_ID,
    IOAPIC_REG_REDIRECTION_BASE, IOAPIC_REG_VERSION, IOAPIC_REGSEL, IOAPIC_WINDOW,
    InterruptTopology, IoApicDeclaration, MAX_IO_APICS, TopologyError, TopologyVerdict,
    VerifiedIoApic,
};
use crate::iommu_detect::{TableAllocator, aperture_is_not_ram, pat_uc_mapping_supported};
use crate::serial;

/// Dedicated probe slot; distinct from the IOMMU, LAPIC and smoke slots.
pub const PROBE_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0011_0000;
const PAGE_BYTES: u64 = 4096;

enum UnitOutcome {
    Read { id: u32, version: u32, masked: u16 },
    Rejected(&'static str),
}

/// The topology from the one boot-time discovery, kept only when ready.
struct VerifiedTopology {
    published: AtomicBool,
    value: UnsafeCell<Option<(InterruptTopology, [Option<VerifiedIoApic>; MAX_IO_APICS])>>,
}

// SAFETY: written once by the BSP during single-threaded ACPI discovery
// before `published` is set with Release; read only after an Acquire load
// observes it, and never written again.
unsafe impl Sync for VerifiedTopology {}

static VERIFIED: VerifiedTopology = VerifiedTopology {
    published: AtomicBool::new(false),
    value: UnsafeCell::new(None),
};

fn publish(topology: InterruptTopology, units: [Option<VerifiedIoApic>; MAX_IO_APICS]) {
    if VERIFIED.published.load(Ordering::Acquire) {
        return;
    }
    // SAFETY: see `VerifiedTopology`; no reader exists before publication.
    unsafe { *VERIFIED.value.get() = Some((topology, units)) };
    VERIFIED.published.store(true, Ordering::Release);
}

/// The verified, ready I/O APIC topology, if boot discovery produced one.
#[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
pub fn verified_topology() -> Option<(InterruptTopology, [Option<VerifiedIoApic>; MAX_IO_APICS])> {
    if !VERIFIED.published.load(Ordering::Acquire) {
        return None;
    }
    // SAFETY: published with Release after the only write.
    unsafe { *VERIFIED.value.get() }
}

/// Register access through one mapped I/O APIC aperture.
pub(crate) struct Window {
    base: *mut u8,
}

impl Window {
    /// # Safety
    /// `base` must be the virtual address of an I/O APIC aperture mapped
    /// uncached, with IOREGSEL and IOWIN inside the mapping, owned by the
    /// caller for the lifetime of the window.
    pub(crate) unsafe fn new(base: u64) -> Self {
        Self {
            base: base as *mut u8,
        }
    }

    /// Select `register` through IOREGSEL and read it back through IOWIN.
    pub(crate) fn read(&mut self, register: u32) -> u32 {
        // SAFETY: `new` requires a mapped UC aperture; both offsets are
        // dword aligned and inside it.
        unsafe {
            write_volatile(self.base.add(IOAPIC_REGSEL).cast::<u32>(), register);
            read_volatile(self.base.add(IOAPIC_WINDOW).cast::<u32>())
        }
    }

    /// Select `register` through IOREGSEL and write it through IOWIN.
    #[cfg_attr(not(any(feature = "ioapic-irq-smoke", feature = "ps2-graphics-ioapic-smoke", feature = "ioapic-ap-irq-smoke")), allow(dead_code))]
    pub(crate) fn write(&mut self, register: u32, value: u32) {
        // SAFETY: as for `read`.
        unsafe {
            write_volatile(self.base.add(IOAPIC_REGSEL).cast::<u32>(), register);
            write_volatile(self.base.add(IOAPIC_WINDOW).cast::<u32>(), value);
        }
    }
}

fn read_registers(window: &mut Window) -> (u32, u32, u16) {
    let id = window.read(IOAPIC_REG_ID);
    let version = window.read(IOAPIC_REG_VERSION);
    if id == u32::MAX || version == u32::MAX {
        return (id, version, 0);
    }
    let entries = ((version >> 16) & 0xff) + 1;
    if entries > u32::from(IOAPIC_MAX_REDIRECTION_ENTRIES) {
        // Larger indices would wrap the 8-bit IOREGSEL; validation rejects it.
        return (id, version, 0);
    }
    let mut masked = 0u16;
    for entry in 0..entries {
        let low = window.read(IOAPIC_REG_REDIRECTION_BASE + 2 * entry);
        if low != u32::MAX && low & IOAPIC_REDIRECTION_MASKED != 0 {
            masked += 1;
        }
    }
    (id, version, masked)
}

/// The live page tables, for the BSP while it is the only page-table
/// writer (interrupts disabled, APs parked). None if CR3 or the HHDM
/// offset gives no canonical address.
pub(crate) fn live_mapper(hhdm: u64) -> Option<OffsetPageTable<'static>> {
    let (cr3_frame, _) = Cr3::read();
    let pml4_va = hhdm
        .checked_add(cr3_frame.start_address().as_u64())
        .and_then(|address| VirtAddr::try_new(address).ok())?;
    let hhdm_va = VirtAddr::try_new(hhdm).ok()?;
    // SAFETY: CR3 is the live root reachable through the HHDM; callers run
    // on the BSP with interrupts disabled, so nothing else edits it.
    let pml4 = unsafe { &mut *pml4_va.as_mut_ptr::<PageTable>() };
    Some(unsafe { OffsetPageTable::new(pml4, hhdm_va) })
}

/// Map one device register page at `slot`: supervisor-only, NX and
/// uncached (PCD|PWT -> PAT entry 3, which callers verify is strong UC),
/// writable only because register selection needs a store. Rejects pages
/// that overlap RAM-like regions, that already have an HHDM alias, or a slot
/// that is already in use. Interrupts must be disabled.
pub(crate) fn map_device_page(
    mapper: &mut OffsetPageTable<'_>,
    hhdm: u64,
    entries: &[&Entry],
    slot: u64,
    page_base: u64,
) -> Result<(), &'static str> {
    if !page_base.is_multiple_of(PAGE_BYTES) {
        return Err("unaligned_page");
    }
    if !aperture_is_not_ram(page_base, PAGE_BYTES, entries) {
        return Err("aperture_overlaps_ram");
    }
    let Some(alias) = hhdm
        .checked_add(page_base)
        .and_then(|alias| VirtAddr::try_new(alias).ok())
    else {
        return Err("hhdm_alias_out_of_range");
    };
    if mapper.translate_addr(alias).is_some() {
        return Err("cacheable_alias");
    }
    let slot = VirtAddr::new(slot);
    if mapper.translate_addr(slot).is_some() {
        return Err("probe_slot_occupied");
    }
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::WRITABLE
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let page = Page::<Size4KiB>::containing_address(slot);
    let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(page_base));
    // SAFETY: the slot is vacant, the frame is device MMIO outside every
    // RAM/firmware/framebuffer region, and it has no HHDM alias. The caller
    // runs on the BSP with interrupts disabled.
    match unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) } {
        Ok(flush) => flush.flush(),
        Err(_) => return Err("mapping_failed"),
    }
    if mapper
        .translate_addr(slot)
        .map(|physical| physical.as_u64())
        != Some(page_base)
    {
        // The mapping exists but points elsewhere; remove it before failing.
        if let Ok((_, flush)) = mapper.unmap(page) {
            flush.flush();
        }
        return Err("mapping_mismatch");
    }
    Ok(())
}

/// Remove a page mapped by `map_device_page` and confirm the slot is empty.
/// False means the page tables could not be restored.
pub(crate) fn unmap_device_page(
    mapper: &mut OffsetPageTable<'_>,
    slot: u64,
    page_base: u64,
) -> bool {
    let slot = VirtAddr::new(slot);
    let restored = match mapper.unmap(Page::<Size4KiB>::containing_address(slot)) {
        Ok((frame, flush)) => {
            flush.flush();
            frame.start_address().as_u64() == page_base
        }
        Err(_) => false,
    };
    restored && mapper.translate_addr(slot).is_none()
}

/// Map, read and unmap one unit. Returns `None` only if the page tables
/// could not be restored, which must stop the boot.
fn probe_unit(
    mapper: &mut OffsetPageTable<'_>,
    hhdm: u64,
    entries: &[&Entry],
    unit: IoApicDeclaration,
) -> Option<UnitOutcome> {
    let address = u64::from(unit.address);
    let page_base = address & !(PAGE_BYTES - 1);
    if let Err(reason) = map_device_page(mapper, hhdm, entries, PROBE_VIRTUAL_ADDRESS, page_base) {
        // Only a wrong mapping this call made and could not remove is fatal;
        // a slot someone else already uses just rejects the unit.
        let stranded = reason == "mapping_mismatch"
            && mapper
                .translate_addr(VirtAddr::new(PROBE_VIRTUAL_ADDRESS))
                .is_some();
        return (!stranded).then_some(UnitOutcome::Rejected(reason));
    }
    // SAFETY: the aperture was just mapped UC at the probe slot; IOREGSEL
    // and IOWIN lie inside the page (checked by the topology parser).
    let mut window = unsafe { Window::new(PROBE_VIRTUAL_ADDRESS + (address - page_base)) };
    let (id, version, masked) = read_registers(&mut window);
    if !unmap_device_page(mapper, PROBE_VIRTUAL_ADDRESS, page_base) {
        return None;
    }
    Some(UnitOutcome::Read {
        id,
        version,
        masked,
    })
}

fn report_reject(index: usize, unit: IoApicDeclaration, reason: &str) {
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_UNIT_REJECT index={} id={} base={:#x} gsi_base={} reason={} routing=0\n",
        index, unit.id, unit.address, unit.gsi_base, reason,
    ));
}

fn report(verdict: &TopologyVerdict) {
    serial::write_fmt(format_args!(
        "WOLFOS_IOAPIC_TOPOLOGY declared={} verified={} rejected={} gsis={} masked={} firmware_unmasked={} overrides={} legacy_routed={} legacy_aliased={} ready={} reason={} routing=0\n",
        verdict.declared,
        verdict.verified,
        verdict.rejected,
        verdict.gsis,
        verdict.masked,
        verdict.unmasked(),
        verdict.overrides,
        verdict.legacy_routed,
        verdict.legacy_aliased,
        u8::from(verdict.ready()),
        verdict.reason,
    ));
}

/// Confirm the MADT interrupt topology and print it. A platform without a
/// usable I/O APIC still boots with `ready=0`. Returns false, stopping the
/// boot, only when probing cannot run safely: interrupts are enabled, CR3 or
/// the HHDM is unusable, or a transient mapping could not be removed.
pub fn discover(
    hhdm: u64,
    entries: &[&Entry],
    topology: Result<InterruptTopology, TopologyError>,
) -> bool {
    let topology = match topology {
        Ok(topology) => topology,
        Err(error) => {
            report(&TopologyVerdict::invalid(error));
            return true;
        }
    };
    for entry in topology.overrides() {
        serial::write_fmt(format_args!(
            "WOLFOS_IOAPIC_OVERRIDE source={} gsi={} polarity={} trigger={}\n",
            entry.source,
            entry.gsi,
            entry.polarity.name(),
            entry.trigger.name(),
        ));
    }
    let mut units = [None; MAX_IO_APICS];
    if topology.io_apic_count() != 0 {
        if x86_64::instructions::interrupts::are_enabled() {
            serial::write_line("WOLFOS_IOAPIC_ERROR interrupts_enabled");
            return false;
        }
        if !pat_uc_mapping_supported() {
            for (index, unit) in topology.io_apics().enumerate() {
                report_reject(index, unit, "pat_entry_not_uncached");
            }
            report(&TopologyVerdict::evaluate(&topology, &units));
            return true;
        }
        let Some(mut mapper) = live_mapper(hhdm) else {
            serial::write_line("WOLFOS_IOAPIC_ERROR invalid_cr3_or_hhdm");
            return false;
        };

        for (index, unit) in topology.io_apics().enumerate() {
            let Some(outcome) = probe_unit(&mut mapper, hhdm, entries, unit) else {
                serial::write_line("WOLFOS_IOAPIC_ERROR mapping_rollback");
                return false;
            };
            let (id, version, masked) = match outcome {
                UnitOutcome::Read {
                    id,
                    version,
                    masked,
                } => (id, version, masked),
                UnitOutcome::Rejected(reason) => {
                    report_reject(index, unit, reason);
                    continue;
                }
            };
            match VerifiedIoApic::from_registers(unit, id, version, masked) {
                Ok(verified) => {
                    serial::write_fmt(format_args!(
                        "WOLFOS_IOAPIC_UNIT_OK index={} id={} register_id={} base={:#x} gsi_base={} version={:#x} entries={} masked={} uc=1 unmapped=1 routing=0\n",
                        index,
                        unit.id,
                        verified.register_id,
                        unit.address,
                        unit.gsi_base,
                        verified.version,
                        verified.entries,
                        verified.masked,
                    ));
                    units[index] = Some(verified);
                }
                Err(error) => {
                    serial::write_fmt(format_args!(
                        "WOLFOS_IOAPIC_UNIT_REGS index={} id={:#x} version={:#x}\n",
                        index, id, version,
                    ));
                    report_reject(index, unit, error.reason());
                }
            }
        }
    }
    let verdict = TopologyVerdict::evaluate(&topology, &units);
    report(&verdict);
    if verdict.ready() {
        publish(topology, units);
    }
    true
}
