//! Boot-time IOMMU detection and backend selection.
//!
//! After ACPI has named one unambiguous backend family, every unit it
//! declares is confirmed through a transient supervisor-only, read-only,
//! non-executable, uncached mapping of its register window. Detection only
//! reads: it never enables translation, writes a register, programs a table,
//! or leaves a mapping behind. A unit that cannot be confirmed makes the
//! whole backend "not ready"; partial isolation is never reported.

use core::arch::asm;
use core::arch::x86_64::__cpuid;
use core::ptr::NonNull;
use limine::memmap::{
    Entry, MEMMAP_ACPI_NVS, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_BOOTLOADER_RECLAIMABLE,
    MEMMAP_EXECUTABLE_AND_MODULES, MEMMAP_FRAMEBUFFER, MEMMAP_USABLE,
};
use x86_64::structures::paging::{
    FrameAllocator, Mapper, OffsetPageTable, Page, PageTableFlags, PhysFrame, Size4KiB,
    Translate,
};
use x86_64::{PhysAddr, VirtAddr};

use crate::iommu_backend::{
    AMDVI_REG_CONTROL, AMDVI_REG_EXTENDED_FEATURES, AMDVI_REG_STATUS, AmdViUnitState, DeclaredUnit,
    DeclaredUnits, FirmwareIommuBackend, IommuDetection, IommuError, IommuMmioWindow,
    LiveUnit, LiveUnitState, VTD_GSTS_TRANSLATION_ENABLED, VTD_REG_CAP, VTD_REG_ECAP, VTD_REG_GSTS,
    VTD_REG_RTADDR, VTD_REG_VERSION, VtdCapabilities,
};
use crate::{pmm, serial};

/// Dedicated detection slot; distinct from every smoke and LAPIC slot.
pub const DETECT_VIRTUAL_ADDRESS: u64 = 0x0000_4000_0010_0000;
const PAGE_BYTES: u64 = 4096;
const DEFAULT_PHYSICAL_ADDRESS_WIDTH: u8 = 36;

/// Physical address width reported by CPUID 0x8000_0008 (36 if absent).
pub fn cpu_physical_address_width() -> u8 {
    let extended_max = __cpuid(0x8000_0000).eax;
    if extended_max < 0x8000_0008 {
        return DEFAULT_PHYSICAL_ADDRESS_WIDTH;
    }
    match (__cpuid(0x8000_0008).eax & 0xff) as u8 {
        0 => DEFAULT_PHYSICAL_ADDRESS_WIDTH,
        width => width,
    }
}

pub(crate) struct TableAllocator;
// SAFETY: PMM hands out unique 4 KiB usable frames; intermediate tables stay
// in the active page tree and are never freed here.
unsafe impl FrameAllocator<Size4KiB> for TableAllocator {
    fn allocate_frame(&mut self) -> Option<PhysFrame> {
        let physical = pmm::allocate_frame()?;
        Some(PhysFrame::containing_address(PhysAddr::new(physical)))
    }
}

pub(crate) fn aperture_is_not_ram(base: u64, length: u64, entries: &[&Entry]) -> bool {
    let Some(end) = base.checked_add(length) else {
        return false;
    };
    for entry in entries.iter().copied() {
        if !matches!(
            entry.type_,
            MEMMAP_USABLE
                | MEMMAP_BOOTLOADER_RECLAIMABLE
                | MEMMAP_EXECUTABLE_AND_MODULES
                | MEMMAP_ACPI_RECLAIMABLE
                | MEMMAP_ACPI_NVS
                | MEMMAP_FRAMEBUFFER
        ) {
            continue;
        }
        let Some(region_end) = entry.base.checked_add(entry.length) else {
            return false;
        };
        if base < region_end && entry.base < end {
            return false;
        }
    }
    true
}

pub(crate) fn pat_uc_mapping_supported() -> bool {
    let low: u32;
    let high: u32;
    // SAFETY: IA32_PAT exists on x86-64; this CPL0 read has no side effects.
    // PCD|PWT without PAT selects entry 3, which must be strong UC: UC-
    // would turn into write-combining under a WC MTRR.
    unsafe {
        asm!(
            "rdmsr",
            in("ecx") 0x277_u32,
            out("eax") low,
            out("edx") high,
            options(nomem, nostack, preserves_flags),
        );
    }
    let pat = (u64::from(high) << 32) | u64::from(low);
    (pat >> 24) & 0xff == 0x00
}

enum Snapshot {
    Vtd {
        version: u32,
        cap: u64,
        ecap: u64,
        gsts: u32,
        rtaddr: u64,
    },
    AmdVi {
        control: u64,
        extended_features: u64,
        status: u64,
    },
}

enum UnitOutcome {
    Read(Snapshot),
    Rejected(&'static str),
}

/// Map, read and unmap one unit. Returns `None` only if the page tables
/// could not be restored, which must stop the boot.
fn read_unit(
    mapper: &mut OffsetPageTable<'_>,
    hhdm: u64,
    entries: &[&Entry],
    backend: FirmwareIommuBackend,
    unit: DeclaredUnit,
    bytes: u64,
) -> Option<UnitOutcome> {
    if unit.register_base == 0 || !unit.register_base.is_multiple_of(PAGE_BYTES) {
        return Some(UnitOutcome::Rejected("unaligned_register_base"));
    }
    if !aperture_is_not_ram(unit.register_base, bytes, entries) {
        return Some(UnitOutcome::Rejected("aperture_overlaps_ram"));
    }
    let pages = bytes / PAGE_BYTES;
    for index in 0..pages {
        let physical = unit.register_base + index * PAGE_BYTES;
        let alias = hhdm
            .checked_add(physical)
            .and_then(|address| VirtAddr::try_new(address).ok());
        let Some(alias) = alias else {
            return Some(UnitOutcome::Rejected("hhdm_alias_out_of_range"));
        };
        if mapper.translate_addr(alias).is_some() {
            return Some(UnitOutcome::Rejected("cacheable_alias"));
        }
        if mapper
            .translate_addr(VirtAddr::new(DETECT_VIRTUAL_ADDRESS + index * PAGE_BYTES))
            .is_some()
        {
            return Some(UnitOutcome::Rejected("detect_slot_occupied"));
        }
    }

    // Read-only, supervisor-only, NX and uncached (PCD|PWT -> PAT entry 3).
    let flags = PageTableFlags::PRESENT
        | PageTableFlags::NO_CACHE
        | PageTableFlags::WRITE_THROUGH
        | PageTableFlags::NO_EXECUTE;
    let mut mapped = 0;
    let mut mapped_ok = true;
    for index in 0..pages {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(
            DETECT_VIRTUAL_ADDRESS + index * PAGE_BYTES,
        ));
        let frame = PhysFrame::<Size4KiB>::containing_address(PhysAddr::new(
            unit.register_base + index * PAGE_BYTES,
        ));
        // SAFETY: the slot is vacant, the frame is firmware-declared IOMMU
        // MMIO outside every RAM/firmware/framebuffer region, and it has no
        // HHDM alias. Boot is BSP-only with interrupts disabled.
        match unsafe { mapper.map_to(page, frame, flags, &mut TableAllocator) } {
            Ok(flush) => {
                flush.flush();
                mapped += 1;
            }
            Err(_) => {
                mapped_ok = false;
                break;
            }
        }
    }
    let translated = mapped_ok
        && (0..pages).all(|index| {
            mapper
                .translate_addr(VirtAddr::new(DETECT_VIRTUAL_ADDRESS + index * PAGE_BYTES))
                .map(|address| address.as_u64())
                == Some(unit.register_base + index * PAGE_BYTES)
        });

    let snapshot = if translated {
        read_registers(backend, unit, bytes as usize)
    } else {
        Err(IommuError::InvalidMmioMapping)
    };

    let mut restored = true;
    for index in 0..mapped {
        let page = Page::<Size4KiB>::containing_address(VirtAddr::new(
            DETECT_VIRTUAL_ADDRESS + index * PAGE_BYTES,
        ));
        match mapper.unmap(page) {
            Ok((frame, flush)) => {
                flush.flush();
                restored &=
                    frame.start_address().as_u64() == unit.register_base + index * PAGE_BYTES;
            }
            Err(_) => restored = false,
        }
    }
    restored &= (0..pages).all(|index| {
        mapper
            .translate_addr(VirtAddr::new(DETECT_VIRTUAL_ADDRESS + index * PAGE_BYTES))
            .is_none()
    });
    if !restored {
        return None;
    }
    Some(match snapshot {
        Ok(snapshot) => UnitOutcome::Read(snapshot),
        Err(_) if !translated => UnitOutcome::Rejected("mapping_failed"),
        Err(_) => UnitOutcome::Rejected("register_read_failed"),
    })
}

fn read_registers(
    backend: FirmwareIommuBackend,
    unit: DeclaredUnit,
    bytes: usize,
) -> Result<Snapshot, IommuError> {
    let base =
        NonNull::new(DETECT_VIRTUAL_ADDRESS as *mut u8).ok_or(IommuError::InvalidMmioMapping)?;
    // SAFETY: `bytes` of the register window are mapped read-only, UC and
    // NX at the detection slot, exclusively for this BSP-only probe. Only
    // reads are issued; the wrapper bounds every offset.
    let mut window = unsafe { IommuMmioWindow::from_mapped(base, unit.register_base, bytes) }?;
    Ok(match backend {
        FirmwareIommuBackend::IntelVtd => Snapshot::Vtd {
            version: window.read32(VTD_REG_VERSION)?,
            cap: window.read64(VTD_REG_CAP)?,
            ecap: window.read64(VTD_REG_ECAP)?,
            gsts: window.read32(VTD_REG_GSTS)?,
            rtaddr: window.read64(VTD_REG_RTADDR)?,
        },
        _ => Snapshot::AmdVi {
            control: window.read64(AMDVI_REG_CONTROL)?,
            extended_features: window.read64(AMDVI_REG_EXTENDED_FEATURES)?,
            status: window.read64(AMDVI_REG_STATUS)?,
        },
    })
}

fn report_reject(index: usize, backend: FirmwareIommuBackend, unit: DeclaredUnit, reason: &str) {
    serial::write_fmt(format_args!(
        "WOLFOS_IOMMU_UNIT_REJECT index={} backend={} segment={} base={:#x} reason={} iommu_enabled=0 dma=0\n",
        index,
        backend.name(),
        unit.segment,
        unit.register_base,
        reason,
    ));
}

/// Confirm every declared unit of the selected backend and print the
/// selection. A platform without a usable IOMMU still boots, with `ready=0`.
/// Returns the structured detection counters so callers can generate DMA
/// evidence from actual runtime state. Returns `Err(())`, stopping the
/// boot, only when detection cannot run safely: interrupts are enabled,
/// CR3 or the HHDM is unusable, or a transient mapping could not be
/// removed. Detection counters never establish DMA isolation by
/// themselves; see `DmaIsolationEvidence::from_detection_facts`.
pub fn detect(
    hhdm: u64,
    entries: &[&Entry],
    backend: FirmwareIommuBackend,
    dmar: &DeclaredUnits,
    ivrs: &DeclaredUnits,
) -> Result<IommuDetection, ()> {
    let (units, declared) = match backend {
        FirmwareIommuBackend::IntelVtd => (dmar, dmar.declared()),
        FirmwareIommuBackend::AmdVi => (ivrs, ivrs.declared()),
        _ => (dmar, dmar.declared().saturating_add(ivrs.declared())),
    };
    let mut detection = IommuDetection::new(backend, declared);
    if detection.should_probe() {
        if units.conflicting_repeats() != 0 {
            serial::write_fmt(format_args!(
                "WOLFOS_IOMMU_UNIT_REJECT backend={} repeats={} reason=repeated_register_window iommu_enabled=0 dma=0\n",
                backend.name(),
                units.conflicting_repeats(),
            ));
            detection.record_rejected();
        } else {
            match crate::iommu_probe_plan::preflight(backend, units, cpu_physical_address_width()) {
                Ok(bytes) => {
                    if !probe_units(hhdm, entries, &mut detection, units, bytes) {
                        return Err(());
                    }
                }
                Err(refusal) => {
                    serial::write_fmt(format_args!(
                        "WOLFOS_IOMMU_UNIT_REJECT backend={} reason={} preflight=1 iommu_enabled=0 dma=0\n",
                        backend.name(), refusal.reason(),
                    ));
                    detection.record_rejected();
                }
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_IOMMU_DETECT backend={} declared={} verified={} rejected={} firmware_enabled={} ready={} reason={} iommu_enabled=0 dma=0\n",
        detection.backend().name(),
        detection.declared(),
        detection.verified(),
        detection.rejected(),
        detection.firmware_enabled(),
        u8::from(detection.ready()),
        detection.reason(),
    ));
    Ok(detection)
}

fn probe_units(
    hhdm: u64,
    entries: &[&Entry],
    detection: &mut IommuDetection,
    units: &DeclaredUnits,
    bytes: u64,
) -> bool {
    let backend = detection.backend();
    if x86_64::instructions::interrupts::are_enabled() {
        serial::write_line("WOLFOS_IOMMU_DETECT_ERROR interrupts_enabled");
        return false;
    }
    if !pat_uc_mapping_supported() {
        for (index, unit) in units.iter().enumerate() {
            report_reject(index, backend, unit, "pat_entry_not_uncached");
            detection.record_rejected();
        }
        return true;
    }
    // SAFETY: interrupts are disabled (checked above) and only the BSP
    // changes the page tables; `read_unit` maps through this mapper and
    // builds no other.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        serial::write_line("WOLFOS_IOMMU_DETECT_ERROR invalid_cr3_or_hhdm");
        return false;
    };

    for (index, unit) in units.iter().enumerate() {
        let Some(outcome) = read_unit(&mut mapper, hhdm, entries, backend, unit, bytes) else {
            serial::write_line("WOLFOS_IOMMU_DETECT_ERROR mapping_rollback");
            return false;
        };
        let snapshot = match outcome {
            UnitOutcome::Read(snapshot) => snapshot,
            UnitOutcome::Rejected(reason) => {
                report_reject(index, backend, unit, reason);
                detection.record_rejected();
                continue;
            }
        };
        match snapshot {
            Snapshot::Vtd {
                version,
                cap,
                ecap,
                gsts,
                rtaddr,
            } => {
                match VtdCapabilities::from_snapshot(
                    unit.register_base,
                    unit.physical_address_width,
                    version,
                    cap,
                    ecap,
                ) {
                    Ok(capabilities) => {
                        let firmware_enabled = gsts & VTD_GSTS_TRANSLATION_ENABLED != 0;
                        detection.record_verified(firmware_enabled);
                        detection.record_live(LiveUnit {
                            segment: unit.segment,
                            register_base: unit.register_base,
                            state: LiveUnitState::Vtd {
                                gsts,
                                rtaddr,
                                address_width: unit.physical_address_width,
                            },
                        });
                        serial::write_fmt(format_args!(
                            "WOLFOS_IOMMU_UNIT_OK index={} backend=intel_vtd segment={} base={:#x} version={}.{} guest_width={} domains={} interrupt_remapping={} firmware_enabled={} readonly=1 uc=1 unmapped=1\n",
                            index,
                            unit.segment,
                            capabilities.register_base,
                            capabilities.major_version,
                            capabilities.minor_version,
                            capabilities.maximum_guest_address_width,
                            capabilities.domain_count,
                            u8::from(capabilities.interrupt_remapping),
                            u8::from(firmware_enabled),
                        ));
                    }
                    Err(error) => {
                        serial::write_fmt(format_args!(
                            "WOLFOS_IOMMU_UNIT_REGS index={} version={:#x} cap={:#x} ecap={:#x}\n",
                            index, version, cap, ecap,
                        ));
                        report_reject(index, backend, unit, error_name(error));
                        detection.record_rejected();
                    }
                }
            }
            Snapshot::AmdVi {
                control,
                extended_features,
                status,
            } => {
                match AmdViUnitState::from_snapshot(
                    unit.register_base,
                    unit.physical_address_width,
                    unit.segment,
                    extended_features,
                    control,
                    status,
                ) {
                    Ok(state) => {
                        detection.record_verified(state.firmware_enabled);
                        detection.record_live(LiveUnit {
                            segment: state.segment,
                            register_base: state.register_base,
                            state: LiveUnitState::AmdVi { translation_enabled: state.firmware_enabled },
                        });
                        serial::write_fmt(format_args!(
                            "WOLFOS_IOMMU_UNIT_OK index={} backend=amd_vi segment={} base={:#x} efr={:#x} host_levels={} firmware_enabled={} readonly=1 uc=1 unmapped=1\n",
                            index,
                            state.segment,
                            state.register_base,
                            state.extended_features,
                            state.host_translation_levels,
                            u8::from(state.firmware_enabled),
                        ));
                    }
                    Err(error) => {
                        serial::write_fmt(format_args!(
                            "WOLFOS_IOMMU_UNIT_REGS index={} control={:#x} efr={:#x} status={:#x}\n",
                            index, control, extended_features, status,
                        ));
                        report_reject(index, backend, unit, error_name(error));
                        detection.record_rejected();
                    }
                }
            }
        }
    }
    true
}

const fn error_name(error: IommuError) -> &'static str {
    match error {
        IommuError::InvalidRegisterBase => "invalid_register_base",
        IommuError::InvalidPhysicalAddressWidth => "invalid_address_width",
        IommuError::InvalidRegisterVersion => "invalid_register_version",
        IommuError::UnsupportedGuestWidth => "unsupported_translation_width",
        IommuError::UnresponsiveRegisters => "unresponsive_registers",
        _ => "invalid_registers",
    }
}
