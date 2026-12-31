//! Read-only firmware ACPI table traversal at kernel boot.
//! Limine's HHDM provides the physical-to-virtual mapping. Firmware regions
//! must be backed by mapped ACPI RAM and cannot be freed by WolfOS PMM.
//! No ACPI AML execution, device writes or interrupt configuration.

use core::ptr;
use limine::memmap::{Entry, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_ACPI_NVS, MEMMAP_MAPPED_RESERVED};
use x86_64::VirtAddr;

use crate::acpi_layout::RsdpInfo;
use crate::acpi_tables::fadt::{parse_fadt, FadtSummary, Register};
use crate::acpi_tables::{
    dmar_units, ivrs_hardware_blocks, parse_dmar, parse_ivrs, parse_madt, parse_mcfg, parse_sdt,
    sdt_length,
    ecam_mmio_conflict, HpetBlocks, McfgSummary, MadtSummary, OwnedWindows, RootTable, Sdt, Tpm2Discovery, Tpm2Interface, MADT_FIXED_LEN, MAX_ROOT_ENTRIES, SDT_HEADER_LEN,
    IvrsSpecialDevices, IvrsSpecialVariety,
};
#[cfg(feature = "qemu-iommu-smoke")]
use crate::acpi_tables::dmar_translated_endpoint;
#[cfg(feature = "qemu-amdvi-smoke")]
use crate::acpi_tables::ivrs_translated_endpoint;
#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
use crate::acpi_tables::{TableError, TranslationClaim};
use crate::iommu_backend::FirmwareIommuBackend;
use crate::iommu_backend::{DeclaredUnit, DeclaredUnits};
use crate::iommu_detect;
use crate::{ecam_window, pci};
use crate::ioapic_layout::{InterruptTopology, TopologyError};
use crate::ioapic_probe;
use crate::serial;

const MAX_IOMMU_UNIT_REPORTS: usize = 16;
const MAX_IOMMU_SCOPE_REPORTS_PER_UNIT: usize = 16;

/// `segment:bus:device.function` of an IVRS requester ID.
struct Requester(u16, u16);

impl core::fmt::Display for Requester {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Requester(segment, id) = *self;
        write!(f, "{:04x}:{:02x}:{:02x}.{}", segment, id >> 8, (id >> 3) & 0x1f, id & 7)
    }
}

pub(crate) fn allowed_firmware_region(physical: u64, length: usize, memmap: &[&Entry]) -> bool {
    let Some(end) = physical.checked_add(length as u64) else { return false; };
    memmap.iter().copied().any(|entry| {
        let allowed = entry.type_ == MEMMAP_ACPI_RECLAIMABLE
            || entry.type_ == MEMMAP_ACPI_NVS
            || entry.type_ == MEMMAP_MAPPED_RESERVED;
        let Some(region_end) = entry.base.checked_add(entry.length) else {
            return false;
        };
        allowed && entry.base <= physical && end <= region_end
    })
}

/// # Safety
/// Caller must provide valid Limine HHDM and reserve ACPI table memory
/// throughout the parse. Returns a view only over validated mapped RAM.
unsafe fn load_sdt<'a>(physical: u64, hhdm: u64, memmap: &[&Entry]) -> Result<Sdt<'a>, &'static str> {
    if physical == 0 || !allowed_firmware_region(physical, SDT_HEADER_LEN, memmap) {
        return Err("header not in mapped ACPI firmware RAM");
    }
    let Some(address) = hhdm.checked_add(physical) else {
        return Err("HHDM overflow");
    };
    let Ok(virtual_address) = VirtAddr::try_new(address) else {
        return Err("noncanonical HHDM address");
    };
    let source = virtual_address.as_ptr::<u8>();
    let mut header = [0u8; SDT_HEADER_LEN];
    for (i, byte) in header.iter_mut().enumerate() {
        // SAFETY: validated mapped firmware range covers the SDT header.
        *byte = unsafe { ptr::read_volatile(source.add(i)) };
    }
    let length = sdt_length(&header).map_err(|_| "SDT header length invalid")?;
    if !allowed_firmware_region(physical, length, memmap) {
        return Err("SDT spans outside mapped ACPI region");
    }
    // SAFETY: the full contiguous mapped region was verified, firmware
    // storage remains reserved, and we only ever read from these slices.
    let data = unsafe { core::slice::from_raw_parts(source, length) };
    parse_sdt(data).map_err(|_| "SDT checksum or structure invalid")
}

/// The firmware's reserved DMA regions told of in the log, at most.
const MAX_RESERVED_REPORTS: usize = 16;

fn discover_inner(
    info: RsdpInfo,
    hhdm: u64,
    memmap: &[&Entry],
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    qemu_test_device: crate::pci::PciAddress,
) -> bool {
    let (root_phys, want_xsdt) = match info.xsdt_physical {
        Some(xsdt) if xsdt != 0 => (xsdt, true),
        _ => (info.rsdt_physical as u64, false),
    };

    // SAFETY: HHDM and memory-map entries come from the verified Limine
    // handoff; only firmware-owned memory ranges can be dereferenced.
    let root_sdt = match unsafe { load_sdt(root_phys, hhdm, memmap) } {
        Ok(sdt) => sdt,
        Err(message) => {
            serial::write_fmt(format_args!("WOLFOS_ACPI_ROOT_ERROR {message}\n"));
            return false;
        }
    };
    if (want_xsdt && root_sdt.signature() != *b"XSDT")
        || (!want_xsdt && root_sdt.signature() != *b"RSDT")
    {
        serial::write_line("WOLFOS_ACPI_ROOT_ERROR root signature mismatch");
        return false;
    }
    let root = match RootTable::parse(&root_sdt) {
        Ok(root) if root.len() <= MAX_ROOT_ENTRIES => root,
        _ => {
            serial::write_line("WOLFOS_ACPI_ROOT_ERROR invalid/oversized root directory");
            return false;
        }
    };

    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_ROOT_OK kind={} entries={}\n",
        if want_xsdt { "XSDT" } else { "RSDT" }, root.len()
    ));

    let mut found_madt = false;
    let mut madt: Option<MadtSummary> = None;
    // MCFG is discovery only (ADR-0127): nothing is mapped or read
    // through it yet, and a bad or duplicate table only means no
    // enhanced configuration access, never a boot failure.
    let mut mcfg_tables = 0usize;
    let mut mcfg = None;
    let mut dmar_unit_count = None;
    let mut ivrs_unit_count = None;
    let mut dmar_declared = DeclaredUnits::dmar();
    let mut ivrs_declared = DeclaredUnits::ivrs();
    // ADR-0319: where the DMAR and IVRS are, for the per-function map.
    let mut dmar_physical = None;
    let mut ivrs_physical = None;
    // ADR-0176: the IVHD special devices (I/O APICs and HPETs) of every
    // block, or `None` inside once any block's list was refused.
    let mut ivrs_specials: Option<Option<IvrsSpecialDevices>> = None;
    let cpu_physical_width = iommu_detect::cpu_physical_address_width();
    let mut tpm2 = Tpm2Discovery::Absent;
    let mut hpet = HpetBlocks::new();
    // ADR-0191: every FACP seen; more than one is reported, never chosen.
    let mut fadt_tables = 0_usize;
    let mut fadt = None;
    // ADR-0300: where the DSDT is, for the host bridges' `_OSC` query.
    let mut dsdt_address = None;
    // ADR-0316: every SSDT, read with the DSDT as one namespace for host
    // bridges. More than this many leaves the namespace unknown.
    let mut ssdts = [0u64; MAX_SSDTS];
    let mut ssdt_count = 0usize;
    let mut interrupt_topology: Result<InterruptTopology, TopologyError> =
        Err(TopologyError::InvalidEntry);
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_vtd_unit = None;
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_vtd_ioapics = None;
    #[cfg(feature = "qemu-amdvi-smoke")]
    let mut qemu_amdvi_unit = None;
    // ADR-0399: the IVRS resolution of the storage controller, for the
    // driver proof that runs behind the same unit after the EDU proof.
    #[cfg(amdvi_driver_proof)]
    let mut amdvi_driver_endpoint = None;
    for index in 0..root.len() {
        let Some(phys) = root.physical_at(index) else {
            serial::write_line("WOLFOS_ACPI_ROOT_ERROR invalid root pointer");
            return false;
        };
        // SAFETY: we validate memory-map region, bounds, mapped virtual
        // address, checksum and exact table length before examining data.
        let table = match unsafe { load_sdt(phys, hhdm, memmap) } {
            Ok(table) => table,
            Err(message) => {
                serial::write_fmt(format_args!("WOLFOS_ACPI_TABLE_ERROR index={index} {message}\n"));
                return false;
            }
        };
        match &table.signature() {
            b"TPM2" => tpm2.observe(&table),
            b"HPET" => {
                hpet.observe(&table);
                // The HPET timer proof takes its register window from the
                // firmware's declaration, never from a fixed address.
                #[cfg(feature = "hpet-ap-timer-smoke")]
                if !crate::hpet_ap_timer_smoke::record_acpi(&table) {
                    return false;
                }
            }
            b"FACP" => {
                fadt_tables += 1;
                fadt = Some(parse_fadt(&table));
                dsdt_address = crate::acpi_power::parse_fadt(table.bytes()).ok().map(|f| f.dsdt);
            }
            b"SSDT" => {
                if let Some(slot) = ssdts.get_mut(ssdt_count) {
                    *slot = phys;
                }
                ssdt_count += 1;
            }
            b"MCFG" => {
                mcfg_tables += 1;
                mcfg = Some(parse_mcfg(&table));
            }
            b"APIC" => {
                if found_madt {
                    serial::write_line("WOLFOS_ACPI_MADT_ERROR duplicate MADT");
                    return false;
                }
                found_madt = true;
                let summary = match parse_madt(&table) {
                    Ok(summary) => summary,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_MADT_ERROR {error:?}\n"));
                        return false;
                    }
                };
                let enabled = summary.enabled_lapic + summary.enabled_x2apic;
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_MADT_OK enabled_cpus={} lapic={} x2apic={} ioapic={} online_capable={} entries={} lapic_phys={:#x}\n",
                    enabled, summary.enabled_lapic, summary.enabled_x2apic,
                    summary.io_apics, summary.online_capable,
                    summary.entries, summary.local_apic_phys
                ));
                if enabled == 0 {
                    serial::write_line("WOLFOS_ACPI_MADT_ERROR no enabled processors");
                    return false;
                }
                interrupt_topology = InterruptTopology::from_madt_entries(
                    table.bytes().get(MADT_FIXED_LEN..).unwrap_or(&[]),
                );
                madt = Some(summary);
            }
            b"DMAR" => {
                if dmar_unit_count.is_some() {
                    serial::write_line("WOLFOS_ACPI_DMAR_ERROR duplicate DMAR");
                    return false;
                }
                let summary = match parse_dmar(&table) {
                    Ok(summary) => summary,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_DMAR_ERROR {error:?}\n"));
                        return false;
                    }
                };
                dmar_unit_count = Some(summary.remapping_units);
                dmar_physical = Some(phys);
                #[cfg(feature = "qemu-iommu-smoke")]
                if summary.remapping_units != 1 {
                    serial::write_line("WOLFOS_QEMU_IOMMU_FAIL expected_single_dmar_unit");
                    return false;
                }
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_DMAR_OK units={} reserved={} scopes={} width={} interrupt_remapping={} iommu_enabled=0 dma=0\n",
                    summary.remapping_units, summary.reserved_regions,
                    summary.device_scopes, summary.host_address_width,
                    u8::from(summary.interrupt_remapping_supported)
                ));
                // Where the firmware keeps memory for devices' own DMA, and
                // for which devices: what a report from a real machine needs
                // to say whether a device can be given to a unit (ADR-0603).
                if let Ok(regions) = crate::acpi_tables::dmar_reserved(&table) {
                    for (index, region) in regions.enumerate().take(MAX_RESERVED_REPORTS) {
                        let mut devices = region.scopes().flatten();
                        let first = devices.next();
                        serial::write_fmt(format_args!(
                            "WOLFOS_ACPI_DMAR_RESERVED index={index} segment={} base={:#x} end={:#x} scopes={} first={:02x}:{:02x}.{} path_length={}\n",
                            region.segment,
                            region.base,
                            region.end,
                            usize::from(first.is_some()) + devices.count(),
                            first.map_or(0, |scope| scope.start_bus),
                            first.map_or(0, |scope| scope.path[0].device),
                            first.map_or(0, |scope| scope.path[0].function),
                            first.map_or(0, |scope| scope.path_length),
                        ));
                    }
                }
                let units = match dmar_units(&table) {
                    Ok(units) => units,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_DMAR_ERROR {error:?}\n"));
                        return false;
                    }
                };
                for (unit_index, unit) in units.enumerate() {
                    let unit = match unit {
                        Ok(unit) => unit,
                        Err(error) => {
                            serial::write_fmt(format_args!("WOLFOS_ACPI_DMAR_ERROR {error:?}\n"));
                            return false;
                        }
                    };
                    dmar_declared.push(DeclaredUnit {
                        segment: unit.segment(),
                        register_base: unit.register_base(),
                        physical_address_width: summary.host_address_width.saturating_add(1),
                    });
                    let mut scopes = 0;
                    for (scope_index, scope) in unit.scopes().enumerate() {
                        let scope = match scope {
                            Ok(scope) => scope,
                            Err(error) => {
                                serial::write_fmt(format_args!(
                                    "WOLFOS_ACPI_DMAR_ERROR {error:?}\n"
                                ));
                                return false;
                            }
                        };
                        scopes += 1;
                        if unit_index < MAX_IOMMU_UNIT_REPORTS
                            && scope_index < MAX_IOMMU_SCOPE_REPORTS_PER_UNIT
                        {
                            let first_hop = scope.path[0];
                            serial::write_fmt(format_args!(
                                "WOLFOS_ACPI_DMAR_SCOPE unit={} index={} type={} enumeration_id={} start_bus={} path_length={} first_device={} first_function={}\n",
                                unit_index,
                                scope_index,
                                scope.scope_type,
                                scope.enumeration_id,
                                scope.start_bus,
                                scope.path_length,
                                first_hop.device,
                                first_hop.function
                            ));
                        }
                    }
                    // The VT-d translation proof (NVMe or AHCI) needs one
                    // unit whose scope covers the controller, named or
                    // through INCLUDE_PCI_ALL.
                    #[cfg(all(vtd_driver_proof, not(protected_desktop)))]
                    if unit_index == 0 {
                        use crate::vtd_driver_proof::{CLASS, NAME, TAG};
                        if summary.remapping_units != 1 {
                            serial::write_fmt(format_args!("WOLFOS_{TAG}_IOMMU_ERROR reason=expected_single_dmar_unit\n"));
                            return false;
                        }
                        let Some(controller) = crate::pci::qemu_single_class_on_bus0(CLASS) else {
                            serial::write_fmt(format_args!("WOLFOS_{TAG}_IOMMU_ERROR reason=no_single_{NAME}_function\n"));
                            return false;
                        };
                        let mut named = false;
                        for scope in unit.scopes() {
                            let Ok(scope) = scope else {
                                serial::write_fmt(format_args!("WOLFOS_{TAG}_IOMMU_ERROR reason=invalid_scope\n"));
                                return false;
                            };
                            if scope.scope_type == 1
                                && scope.start_bus == controller.bus
                                && scope.path_length == 1
                                && scope.path[0].device == controller.device
                                && scope.path[0].function == controller.function
                            {
                                named = true;
                                break;
                            }
                        }
                        if !named && !unit.include_all_pci_devices() {
                            serial::write_fmt(format_args!("WOLFOS_{TAG}_IOMMU_ERROR reason={NAME}_not_in_unit_scope\n"));
                            return false;
                        }
                        crate::vtd_driver_proof::record_unit(
                            unit.register_base(),
                            summary.host_address_width.saturating_add(1),
                            unit.segment(),
                            controller,
                            named,
                        );
                    }
                    // The interrupt-remapping proof needs one unit whose
                    // scope covers the EDU function, named or through
                    // INCLUDE_PCI_ALL.
                    #[cfg(feature = "vtd-ir-smoke")]
                    if unit_index == 0 {
                        if summary.remapping_units != 1 {
                            serial::write_line("WOLFOS_VTD_IR_ERROR reason=expected_single_dmar_unit");
                            return false;
                        }
                        let Some(edu) = crate::pci::qemu_edu_on_bus0() else {
                            serial::write_line("WOLFOS_VTD_IR_ERROR reason=no_single_edu_function");
                            return false;
                        };
                        let mut named = false;
                        for scope in unit.scopes() {
                            let Ok(scope) = scope else {
                                serial::write_line("WOLFOS_VTD_IR_ERROR reason=invalid_scope");
                                return false;
                            };
                            if scope.scope_type == 1
                                && scope.start_bus == edu.bus
                                && scope.path_length == 1
                                && scope.path[0].device == edu.device
                                && scope.path[0].function == edu.function
                            {
                                named = true;
                                break;
                            }
                        }
                        if !named && !unit.include_all_pci_devices() {
                            serial::write_line("WOLFOS_VTD_IR_ERROR reason=edu_not_in_unit_scope");
                            return false;
                        }
                        crate::vtd_ir_smoke::record_unit(
                            unit.register_base(),
                            summary.host_address_width.saturating_add(1),
                            unit.segment(),
                            edu,
                            named,
                        );
                    }
                    if unit_index < MAX_IOMMU_UNIT_REPORTS {
                        serial::write_fmt(format_args!(
                            "WOLFOS_ACPI_DMAR_UNIT index={} segment={} base={:#x} include_all={} scopes={} iommu_enabled=0 dma=0\n",
                            unit_index,
                            unit.segment(),
                            unit.register_base(),
                            u8::from(unit.include_all_pci_devices()),
                            scopes
                        ));
                    }
                }
                // ADR-0435: the same resolution for every device the
                // desktop has a driver for; one it fails for is left out.
                // Of several units, the one that takes every device the others
                // leave (ADR-0607); the others are left as firmware set them.
                #[cfg(protected_desktop)]
                vtd_for_the_desktop(&table, summary.host_address_width.saturating_add(1), summary.reserved_regions);
                // ADR-0200: the translation proof's DMA domain is bound to
                // the unit the DMAR resolution assigns to the controller,
                // named or through INCLUDE_PCI_ALL (the scope check above).
                #[cfg(all(vtd_driver_proof, not(protected_desktop)))]
                {
                    use crate::vtd_driver_proof::{CLASS, NAME, TAG};
                    let Some(controller) = crate::pci::qemu_single_class_on_bus0(CLASS) else {
                        serial::write_fmt(format_args!("WOLFOS_{TAG}_IOMMU_ERROR reason=no_single_{NAME}_function\n"));
                        return false;
                    };
                    match crate::acpi_tables::dmar_units(&table).and_then(|units| {
                        crate::acpi_tables::dmar_translated_endpoint(units, 0, controller.bus, controller.device, controller.function)
                    }) {
                        Ok(endpoint) => crate::vtd_driver_proof::record_endpoint(endpoint),
                        Err(error) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_{TAG}_IOMMU_ERROR reason=endpoint_resolution error={error:?}\n"
                            ));
                            return false;
                        }
                    }
                }
                // ADR-0143: the smoke binds its DMA domain only to the
                // unit the DMAR resolution assigns to the test endpoint
                // (fail-closed on ambiguity), and only to an explicit
                // single-hop endpoint claim, never an include-all one.
                #[cfg(feature = "qemu-iommu-smoke")]
                {
                    let address = qemu_test_device;
                    let resolved = dmar_units(&table).and_then(|units| {
                        dmar_translated_endpoint(
                            units,
                            0,
                            address.bus,
                            address.device,
                            address.function,
                        )
                    });
                    let endpoint = match resolved {
                        Ok(endpoint) if endpoint.claim() == TranslationClaim::DmarEndpoint => {
                            endpoint
                        }
                        Ok(_) | Err(TableError::UnclaimedDevice) => {
                            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL test_device_not_in_unit_scope");
                            return false;
                        }
                        Err(error) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_QEMU_IOMMU_FAIL endpoint_resolution={error:?}\n"
                            ));
                            return false;
                        }
                    };
                    serial::write_fmt(format_args!(
                        "WOLFOS_QEMU_IOMMU_ENDPOINT_RESOLVED device={:04x}:{:02x}:{:02x}.{} unit={:#x} claim=endpoint source=dmar\n",
                        endpoint.segment(),
                        endpoint.bus(),
                        endpoint.device(),
                        endpoint.function(),
                        endpoint.unit_base(),
                    ));
                    qemu_vtd_unit = Some((summary.host_address_width.saturating_add(1), endpoint));
                    // ADR-0190: the I/O APIC device scopes, matched to
                    // the MADT's I/O APIC ids by the smoke.
                    match dmar_units(&table).and_then(crate::acpi_tables::dmar_ioapic_scopes) {
                        Ok(scopes) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_QEMU_IOMMU_DMAR_IOAPIC_SCOPES count={}\n",
                                scopes.len(),
                            ));
                            qemu_vtd_ioapics = Some(scopes);
                        }
                        Err(error) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_QEMU_IOMMU_FAIL dmar_ioapic_scopes={error:?}\n"
                            ));
                            return false;
                        }
                    }
                }
            }
            b"IVRS" => {
                if ivrs_unit_count.is_some() {
                    serial::write_line("WOLFOS_ACPI_IVRS_ERROR duplicate IVRS");
                    return false;
                }
                let summary = match parse_ivrs(&table) {
                    Ok(summary) => summary,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_IVRS_ERROR {error:?}\n"));
                        return false;
                    }
                };
                ivrs_unit_count = Some(summary.hardware_blocks);
                ivrs_physical = Some(phys);
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_IVRS_OK structures={} units={} iommu_enabled=0 dma=0\n",
                    summary.structures, summary.hardware_blocks
                ));
                let units = match ivrs_hardware_blocks(&table) {
                    Ok(units) => units,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_IVRS_ERROR {error:?}\n"));
                        return false;
                    }
                };
                // ADR-0144: the AMD-Vi smoke uses the unit the IVRS
                // resolution assigns to the test requester (fail-closed on
                // ambiguity and alias taint), and only a specific claim.
                #[cfg(feature = "qemu-amdvi-smoke")]
                let qemu_amdvi_endpoint = {
                    let address = qemu_test_device;
                    let resolved = ivrs_hardware_blocks(&table).and_then(|blocks| {
                        ivrs_translated_endpoint(
                            blocks,
                            0,
                            address.bus,
                            address.device,
                            address.function,
                        )
                    });
                    match resolved {
                        Ok(endpoint) if endpoint.claim() == TranslationClaim::IvrsSpecific => endpoint,
                        Ok(_) | Err(TableError::UnclaimedDevice) => {
                            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL test_device_not_specifically_claimed");
                            return false;
                        }
                        Err(error) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_QEMU_AMDVI_FAIL endpoint_resolution={error:?}\n"
                            ));
                            return false;
                        }
                    }
                };
                #[cfg(amdvi_driver_proof)]
                {
                    use crate::amdvi_driver_proof::{CLASS, NAME, TAG};
                    let Some(controller) = crate::pci::qemu_single_class_on_bus0(CLASS) else {
                        serial::write_fmt(format_args!(
                            "WOLFOS_{TAG}_AMDVI_ERROR reason=no_single_{NAME}_function\n"
                        ));
                        return false;
                    };
                    let resolved = ivrs_hardware_blocks(&table).and_then(|blocks| {
                        ivrs_translated_endpoint(blocks, 0, controller.bus, controller.device, controller.function)
                    });
                    match resolved {
                        Ok(endpoint) if endpoint.claim() == TranslationClaim::IvrsSpecific => {
                            amdvi_driver_endpoint = Some(endpoint);
                        }
                        Ok(_) | Err(TableError::UnclaimedDevice) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_{TAG}_AMDVI_ERROR reason={NAME}_not_specifically_claimed\n"
                            ));
                            return false;
                        }
                        Err(error) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_{TAG}_AMDVI_ERROR reason=endpoint_resolution error={error:?}\n"
                            ));
                            return false;
                        }
                    }
                }
                let mut specials = Some(IvrsSpecialDevices::empty());
                for (unit_index, unit) in units.enumerate() {
                    let unit = match unit {
                        Ok(unit) => unit,
                        Err(error) => {
                            serial::write_fmt(format_args!("WOLFOS_ACPI_IVRS_ERROR {error:?}\n"));
                            return false;
                        }
                    };
                    // Discovery only: nothing is remapped, and a refused
                    // list only means the I/O APIC sources stay unknown.
                    match (unit.special_devices(), specials.as_mut()) {
                        (Ok(found), Some(all)) => {
                            let first = all.len();
                            if let Err(error) = all.merge(&found) {
                                serial::write_fmt(format_args!(
                                    "WOLFOS_ACPI_IVRS_SPECIAL_ERROR unit={:#x} {error:?}\n",
                                    unit.register_base()
                                ));
                                specials = None;
                            } else {
                                for (offset, device) in found.iter().enumerate() {
                                    serial::write_fmt(format_args!(
                                        "WOLFOS_ACPI_IVRS_SPECIAL index={} variety={} handle={} device={} unit={:#x} intremap=0\n",
                                        first + offset,
                                        match device.variety() {
                                            IvrsSpecialVariety::IoApic => "ioapic",
                                            IvrsSpecialVariety::Hpet => "hpet",
                                        },
                                        device.handle(),
                                        Requester(device.segment(), device.device_id()),
                                        device.unit_base(),
                                    ));
                                }
                            }
                        }
                        (Err(error), Some(_)) => {
                            serial::write_fmt(format_args!(
                                "WOLFOS_ACPI_IVRS_SPECIAL_ERROR unit={:#x} {error:?}\n",
                                unit.register_base()
                            ));
                            specials = None;
                        }
                        (_, None) => {}
                    }
                    ivrs_declared.push(DeclaredUnit {
                        segment: unit.segment(),
                        register_base: unit.register_base(),
                        physical_address_width: cpu_physical_width,
                    });
                    if unit_index < MAX_IOMMU_UNIT_REPORTS {
                        serial::write_fmt(format_args!(
                            "WOLFOS_ACPI_IVRS_UNIT index={} kind={:#x} flags={:#x} segment={} device_id={:#x} capability_offset={:#x} base={:#x} iommu_enabled=0 dma=0\n",
                            unit_index,
                            unit.kind(),
                            unit.flags(),
                            unit.segment(),
                            unit.device_id(),
                            unit.capability_offset(),
                            unit.register_base()
                        ));
                    }
                    #[cfg(feature = "qemu-amdvi-smoke")]
                    {
                        if unit.segment() != qemu_amdvi_endpoint.segment()
                            || unit.register_base() != qemu_amdvi_endpoint.unit_base()
                        {
                            continue;
                        }
                        let candidate =
                            (unit.register_base(), unit.segment(), unit.device_id(), qemu_amdvi_endpoint);
                        if qemu_amdvi_unit.is_some_and(|previous| previous != candidate) {
                            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ambiguous_ivrs_scope");
                            return false;
                        }
                        qemu_amdvi_unit = Some(candidate);
                    }
                }
                ivrs_specials = Some(specials);
                // ADR-0475: as for a DMAR. An IVRS that names no I/O APIC is
                // one of a unit that remaps no interrupts.
                #[cfg(protected_desktop)]
                if summary.hardware_blocks == 1
                    && let Some(unit) = ivrs_declared.iter().next().filter(|unit| unit.segment == 0)
                {
                    let remaps = specials.as_ref().is_some_and(|all| {
                        all.iter().any(|device| device.variety() == IvrsSpecialVariety::IoApic)
                    });
                    if remaps {
                        crate::protected_devices::record_unit(
                            crate::protected_devices::Family::AmdVi, unit.register_base, unit.physical_address_width,
                            summary.structures - summary.hardware_blocks,
                        );
                        crate::protected_devices::record_endpoints(|function| {
                            let units = ivrs_hardware_blocks(&table).ok()?;
                            crate::acpi_tables::ivrs_translated_endpoint(units, 0, function.bus, function.device, function.function)
                                .ok()
                                .filter(|endpoint| endpoint.claim() == crate::acpi_tables::TranslationClaim::IvrsSpecific)
                        });
                        crate::protected_devices::record_covered(|function| {
                            ivrs_hardware_blocks(&table).ok().is_some_and(|units| {
                                crate::acpi_tables::ivrs_translated_endpoint(units, 0, function.bus, function.device, function.function)
                                    .is_ok_and(|endpoint| endpoint.unit_base() == unit.register_base)
                            })
                        });
                    }
                }
                #[cfg(feature = "qemu-amdvi-smoke")]
                serial::write_fmt(format_args!(
                    "WOLFOS_QEMU_AMDVI_ENDPOINT_RESOLVED device={:04x}:{:02x}:{:02x}.{} unit={:#x} claim=specific source=ivrs\n",
                    qemu_amdvi_endpoint.segment(),
                    qemu_amdvi_endpoint.bus(),
                    qemu_amdvi_endpoint.device(),
                    qemu_amdvi_endpoint.function(),
                    qemu_amdvi_endpoint.unit_base(),
                ));
            }
            _ => {}
        }
    }
    if dmar_unit_count.is_none() && ivrs_unit_count.is_none() {
        serial::write_line("WOLFOS_ACPI_IOMMU_INFO no DMAR/IVRS table; DMA isolation unavailable");
    }
    // ADR-0600: what the desktop says about the unit, or its absence.
    #[cfg(protected_desktop)]
    crate::protected_devices::record_tables(dmar_unit_count, ivrs_unit_count);
    if let Some(specials) = ivrs_specials {
        report_ioapic_sources(specials.as_ref(), madt.as_ref());
    }
    // Whether the TPM window is known not to alias any ECAM region: no
    // MCFG at all, or an ownership check that came back clear. Only the
    // feature-gated TPM probe reads it.
    // ADR-0300/0301: the host bridges' `_OSC`, before the slot report,
    // which needs to know which bridges granted native hot-plug. With more
    // than one FACP the DSDT is not chosen, and nothing is asked.
    let (osc_bridges, osc_ranges_known) =
        report_host_bridge_osc(if fadt_tables == 1 { dsdt_address } else { None }, &ssdts, ssdt_count, hhdm, memmap);
    #[cfg(wolfos_desktop)]
    crate::device_watch::find_slots(&osc_bridges, osc_ranges_known);
    // Keep only the ownership-checked MCFG for the later one-pass DMA inventory.
    let mut approved_mcfg = None;
    let tpm_clear_of_ecam = match (mcfg_tables, mcfg) {
        (0, _) => {
            serial::write_line("WOLFOS_ACPI_MCFG status=absent ecam=0");
            true
        }
        (1, Some(Ok(summary))) => {
            for region in summary.regions() {
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_MCFG_REGION segment={} buses={}-{} base={:#x} mapped=0\n",
                    region.segment, region.start_bus, region.end_bus, region.base,
                ));
            }
            // Where 00:00.0's window would be: address arithmetic
            // only, nothing is mapped or read.
            let host_bridge = summary
                .region_for(0, 0)
                .and_then(|region| region.config_address(0, 0, 0, 0, 0))
                .unwrap_or(0);
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_MCFG_OK regions={} host_bridge_window={:#x} mapped=0 ecam=0\n",
                summary.regions().len(), host_bridge,
            ));
            // ADR-0131: no configuration read goes through a region that
            // aliases interrupt or IOMMU registers, or while any owner
            // of such registers is unknown.
            let clear =
                ecam_clear_of_owned_mmio(&summary, madt.as_ref(), &dmar_declared, &ivrs_declared, &hpet, tpm2);
            if clear
                && (!probe_host_bridge_ecam(hhdm, memmap, &summary)
                    || !crate::pcie_port_report::report(hhdm, memmap, &summary)
                    || !crate::driver_security::kernel_pci_config::report_endpoint_paths(
                        hhdm, memmap, &summary,
                    )
                    || !crate::driver_security::kernel_pci_config::report_slot_removals(
                        hhdm, memmap, &summary, &osc_bridges, osc_ranges_known,
                    )
                    || !crate::driver_security::kernel_pci_config::report_device_inventory(hhdm, memmap, &summary))
            {
                return false;
            }
            if clear {
                approved_mcfg = Some(summary);
            }
            clear
        }
        (1, Some(Err(error))) => {
            serial::write_fmt(format_args!("WOLFOS_ACPI_MCFG status=invalid error={error:?} ecam=0\n"));
            false
        }
        _ => {
            serial::write_line("WOLFOS_ACPI_MCFG status=duplicate ecam=0");
            false
        }
    };
    #[cfg(wolfos_desktop)]
    crate::tpm_desk::found(hhdm, memmap, tpm2, tpm_clear_of_ecam);
    #[cfg(not(any(wolfos_desktop, feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke")))]
    let _ = tpm_clear_of_ecam;
    if !found_madt {
        serial::write_line("WOLFOS_ACPI_MADT_ERROR no APIC table");
        return false;
    }
    if !report_fadt(fadt_tables, fadt) {
        return false;
    }
    match tpm2 {
        Tpm2Discovery::Absent => serial::write_line("WOLFOS_ACPI_TPM2 status=absent trust=0"),
        Tpm2Discovery::Invalid => serial::write_line("WOLFOS_ACPI_TPM2 status=invalid trust=0"),
        Tpm2Discovery::Ambiguous => serial::write_line("WOLFOS_ACPI_TPM2 status=ambiguous trust=0"),
        Tpm2Discovery::Declared(Tpm2Interface::Unsupported { start_method }) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_TPM2 status=unsupported method={} trust=0\n", start_method,
            ));
        }
        Tpm2Discovery::Declared(Tpm2Interface::Crb { control_area }) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_TPM2 status=declared interface=crb address={:#x} trust=0\n", control_area,
            ));
        }
        Tpm2Discovery::Declared(Tpm2Interface::Fifo { base }) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_TPM2 status=declared interface=fifo address={:#x} trust=0\n",
                base.unwrap_or(0),
            ));
        }
    }
    #[cfg(feature = "qemu-tpm-tis-smoke")]
    qemu_tpm_tis_identity(hhdm, memmap, tpm2, tpm_clear_of_ecam);
    #[cfg(feature = "qemu-tpm-crb-smoke")]
    qemu_tpm_crb(hhdm, memmap, tpm2, tpm_clear_of_ecam);
    let backend = FirmwareIommuBackend::from_acpi(dmar_unit_count, ivrs_unit_count);
    serial::write_fmt(format_args!(
        "WOLFOS_IOMMU_BACKEND selection={} iommu_enabled=0 dma=0\n",
        backend.name(),
    ));
    let detection = match iommu_detect::detect(hhdm, memmap, backend, &dmar_declared, &ivrs_declared) {
        Ok(detection) => detection,
        Err(()) => return false,
    };
    // DMA evidence is generated from the actual detection counters.
    // Detection alone never permits DMA: the report names the first
    // missing gate and production DMA stays disabled.
    let dma_report = crate::driver_security::DmaIsolationEvidence::from_detection_facts(
        &crate::driver_security::DmaRuntimeFacts {
            detection_ready: detection.ready(),
            units_declared: detection.declared(),
            units_verified: detection.verified(),
            units_rejected: detection.rejected(),
            firmware_enabled_units: detection.firmware_enabled(),
        },
    );
    serial::write_fmt(format_args!(
        "WOLFOS_DMA_EVIDENCE detection_ready={} permits_dma={} first_missing_gate={} dma=0\n",
        u8::from(dma_report.detection_ready),
        u8::from(dma_report.evidence.permits_dma()),
        dma_report.first_missing_gate,
    ));
    if !report_isolation_map(hhdm, memmap, &detection, dmar_physical, ivrs_physical, approved_mcfg.as_ref()) {
        return false;
    }
    // ADR-0608: a desktop device below a root port is used only with that
    // port's ACS controls on and its path audited, through ECAM.
    #[cfg(protected_desktop)]
    if !crate::protected_devices::prove_paths(hhdm, memmap, approved_mcfg.as_ref()) {
        serial::write_line("WOLFOS_DEVICE_PATHS_ERROR mapping_rollback");
        return false;
    }
    if !ioapic_probe::discover(hhdm, memmap, interrupt_topology) {
        return false;
    }
    // Probe only after the complete firmware directory has been validated.
    // Conflicting tables must not cause whichever entry came first to run.
    #[cfg(feature = "qemu-iommu-smoke")]
    {
        let (FirmwareIommuBackend::IntelVtd, Some((width, endpoint))) =
            (backend, qemu_vtd_unit)
        else {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL no_unambiguous_scoped_dmar_unit");
            return false;
        };
        if !crate::iommu_qemu_smoke::verify(
            hhdm,
            memmap,
            width,
            endpoint,
            madt.as_ref(),
            qemu_vtd_ioapics.as_ref(),
        ) {
            return false;
        }
    }
    #[cfg(feature = "qemu-amdvi-smoke")]
    {
        let (FirmwareIommuBackend::AmdVi, Some((base, segment, device_id, endpoint))) =
            (backend, qemu_amdvi_unit)
        else {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL no_unambiguous_scoped_ivrs_unit");
            return false;
        };
        if !crate::amdvi_qemu_smoke::verify(
            hhdm,
            memmap,
            base,
            segment,
            device_id,
            qemu_test_device,
            endpoint,
            ivrs_specials.flatten(),
            madt.as_ref(),
        ) {
            return false;
        }
        #[cfg(amdvi_driver_proof)]
        {
            use crate::amdvi_driver_proof::{NAME, TAG};
            let Some(controller) = amdvi_driver_endpoint.filter(|controller| {
                controller.unit_base() == base && controller.segment() == segment
            }) else {
                serial::write_fmt(format_args!(
                    "WOLFOS_{TAG}_AMDVI_ERROR reason={NAME}_not_behind_the_proven_unit\n"
                ));
                return false;
            };
            crate::amdvi_driver_proof::record(base, controller, ivrs_specials.flatten());
        }
    }
    true
}

/// QEMU tpm-tis smoke (ADR-0147): read locality 0's identity registers
/// through a transient read-only window, report them and leave QEMU. No
/// locality is requested and no TPM register is written.
#[cfg(feature = "qemu-tpm-tis-smoke")]
// Returns `()` rather than `!` only so the rest of the walk is not
// flagged unreachable in this flavour; every path exits or halts.
fn qemu_tpm_tis_identity(hhdm: u64, memmap: &[&Entry], tpm: Tpm2Discovery, clear_of_ecam: bool) {
    let fail = |reason: &str| -> ! {
        serial::write_fmt(format_args!("WOLFOS_TPM_TIS_FAIL reason={reason}\n"));
        crate::halt_forever()
    };
    // ADR-0147: the TPM registers are not touched unless the ownership
    // check proved that no ECAM region aliases them.
    if !clear_of_ecam {
        fail("ownership");
    }
    let Tpm2Discovery::Declared(interface) = tpm else { fail("no_tpm2_table") };
    let Some(base) = crate::acpi_tables::tpm_fifo_base(interface) else { fail("not_fifo") };
    match crate::tpm_tis_probe::probe_locality0(hhdm, memmap, base) {
        Ok(id) => {
            serial::write_fmt(format_args!(
                "WOLFOS_TPM_TIS_IDENTITY base={:#x} access={:#04x} sts={:#010x} intf_caps={:#010x} interface_id={:#010x} did_vid={:#010x} rid={:#04x} locality_requested=0 writes=0\n",
                base, id.access, id.sts, id.intf_capability, id.interface_id, id.did_vid, id.rid,
            ));
            qemu_tpm_tis_get_random(hhdm, memmap, base)
        }
        Err(crate::tpm_tis_probe::ProbeError::Rollback) => fail("rollback"),
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_TPM_TIS_FAIL reason=probe error={error:?}\n"));
            crate::halt_forever()
        }
    }
}

/// ADR-0148: one TPM2_GetRandom through the TIS FIFO, with
/// TPM2_Startup(CLEAR) only if the TPM answers TPM_RC_INITIALIZE, then the
/// locality is released. QEMU flavour only.
#[cfg(feature = "qemu-tpm-tis-smoke")]
fn qemu_tpm_tis_get_random(hhdm: u64, memmap: &[&Entry], base: u64) -> ! {
    const REQUESTED: u16 = 8;
    // Each poll is one uncached MMIO read; this bounds every wait without
    // a clock and is far beyond what QEMU's swtpm backend needs.
    const POLL_BUDGET: u32 = 20_000_000;
    let outcome = crate::tpm_tis_probe::with_locality0_writable(hhdm, memmap, base, |bus| {
        crate::tpm_tis::get_random(bus, REQUESTED, POLL_BUDGET)
    });
    match outcome {
        Ok(Ok(report)) => {
            serial::write_fmt(format_args!(
                "WOLFOS_TPM_TIS_COMMAND cc={:#x} rc=0x0 requested={} bytes={} nonzero={} locality={} startup={} released=1\n",
                crate::tpm_tis::CC_GET_RANDOM,
                REQUESTED,
                report.bytes,
                u8::from(report.nonzero),
                report.grant.name(),
                if report.startup_sent { "sent" } else { "not_needed" },
            ));
            qemu_tpm_nv_counter(hhdm, memmap, base, POLL_BUDGET)
        }
        Ok(Err(error)) => {
            serial::write_fmt(format_args!("WOLFOS_TPM_TIS_FAIL reason=command error={error:?}\n"));
            crate::halt_forever()
        }
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_TPM_TIS_FAIL reason=map error={error:?}\n"));
            crate::halt_forever()
        }
    }
}

/// ADR-0149: define (or find) the WolfOS anti-rollback NV counter, read
/// it, increment it twice and check the rollback policy against the value
/// the TPM returned. QEMU flavour only.
#[cfg(feature = "qemu-tpm-tis-smoke")]
fn qemu_tpm_nv_counter(hhdm: u64, memmap: &[&Entry], base: u64, budget: u32) -> ! {
    use crate::tpm_nv::{self, Rollback, WOLFOS_ROLLBACK_INDEX};
    let outcome = crate::tpm_tis_probe::with_locality0_writable(hhdm, memmap, base, |bus| {
        crate::tpm_tis::with_locality(bus, budget, |link| {
            let defined = tpm_nv::ensure_counter(link, WOLFOS_ROLLBACK_INDEX)?;
            let before = tpm_nv::read_counter(link, WOLFOS_ROLLBACK_INDEX)?;
            let first = tpm_nv::increment(link, WOLFOS_ROLLBACK_INDEX)?;
            let second = tpm_nv::increment(link, WOLFOS_ROLLBACK_INDEX)?;
            Ok::<_, tpm_nv::NvError>((defined, before, first, second))
        })
    });
    let fail = |what: &dyn core::fmt::Debug| -> ! {
        serial::write_fmt(format_args!("WOLFOS_TPM_TIS_FAIL reason=nv_counter error={what:?}\n"));
        crate::halt_forever()
    };
    let (defined, before, first, second) = match outcome {
        Ok(Ok((_, Ok(values)))) => values,
        Ok(Ok((_, Err(error)))) => fail(&error),
        Ok(Err(error)) => fail(&error),
        Err(error) => fail(&error),
    };
    // The policy runs on the value the TPM just returned: an image one
    // version older is refused, the current one is admitted.
    let older_refused = second.checked_sub(1).is_some_and(|older| {
        matches!(
            tpm_nv::admit_security_version(Some(second), older),
            Err(Rollback::Older { .. })
        )
    });
    let current_admitted = tpm_nv::admit_security_version(Some(second), second).is_ok();
    let mut before_text = [0u8; 20];
    let before_text = match before {
        Some(value) => decimal(value, &mut before_text),
        None => "none",
    };
    serial::write_fmt(format_args!(
        "WOLFOS_TPM_NV_COUNTER index={:#010x} defined={} before={} first={} second={} older_refused={} current_admitted={} released=1\n",
        WOLFOS_ROLLBACK_INDEX,
        defined.name(),
        before_text,
        first,
        second,
        u8::from(older_refused),
        u8::from(current_admitted),
    ));
    serial::qemu_exit_success()
}

/// ADR-0163: QEMU tpm-crb backed by swtpm. The TPM2 table must declare
/// plain CRB (start method 7) with its control area at offset 0x40 of a
/// page that the ECAM ownership check proved clear. Locality 0's page is
/// mapped writable, uncached and NX; the CRB transport takes the
/// locality, checks the interface type and that both buffers lie inside
/// that page, sends `TPM2_GetRandom(8)` (with `TPM2_Startup(CLEAR)` only
/// on `TPM_RC_INITIALIZE`), goes idle and relinquishes. A second session
/// runs the anti-rollback NV counter of ADR-0149 over the same transport.
#[cfg(feature = "qemu-tpm-crb-smoke")]
fn qemu_tpm_crb(hhdm: u64, memmap: &[&Entry], tpm: Tpm2Discovery, clear_of_ecam: bool) {
    use crate::tpm_crb;
    use crate::tpm_nv::{self, Rollback, WOLFOS_ROLLBACK_INDEX};
    // As for the TIS smoke: one uncached MMIO read per poll, far beyond
    // what QEMU's swtpm backend needs.
    const POLL_BUDGET: u32 = 20_000_000;
    const REQUESTED: u16 = 8;
    let fail = |reason: &str, what: &dyn core::fmt::Debug| -> ! {
        serial::write_fmt(format_args!("WOLFOS_TPM_CRB_FAIL reason={reason} error={what:?}\n"));
        crate::halt_forever()
    };
    if !clear_of_ecam {
        fail("ownership", &());
    }
    let Tpm2Discovery::Declared(Tpm2Interface::Crb { control_area }) = tpm else { fail("not_crb", &tpm) };
    let Some(base) = tpm_crb::page_base(tpm_crb::START_METHOD_CRB, control_area) else {
        fail("control_area", &control_area)
    };
    let random = crate::tpm_tis_probe::with_locality0_writable(hhdm, memmap, base, |bus| {
        tpm_crb::with_locality(bus, base, POLL_BUDGET, |link| crate::tpm_tis::draw_random(link, REQUESTED))
    });
    let (layout, drawn) = match random {
        Ok(Ok((layout, Ok(drawn)))) => (layout, drawn),
        Ok(Ok((_, Err(error)))) => fail("command", &error),
        Ok(Err(error)) => fail("transport", &error),
        Err(error) => fail("map", &error),
    };
    serial::write_fmt(format_args!(
        "WOLFOS_TPM_CRB_LAYOUT base={:#x} control_area={:#x} interface=crb_active cmd={:#x} cmd_size={:#x} rsp={:#x} rsp_size={:#x} shared={}\n",
        base,
        control_area,
        layout.cmd_offset,
        layout.cmd_size,
        layout.rsp_offset,
        layout.rsp_size,
        u8::from(layout.shared()),
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_TPM_CRB_COMMAND cc={:#x} rc=0x0 requested={} bytes={} nonzero={} startup={} idle=1 released=1\n",
        crate::tpm_tis::CC_GET_RANDOM,
        REQUESTED,
        drawn.bytes,
        u8::from(drawn.nonzero),
        if drawn.startup_sent { "sent" } else { "not_needed" },
    ));
    let counter = crate::tpm_tis_probe::with_locality0_writable(hhdm, memmap, base, |bus| {
        tpm_crb::with_locality(bus, base, POLL_BUDGET, |link| {
            let defined = tpm_nv::ensure_counter(link, WOLFOS_ROLLBACK_INDEX)?;
            let before = tpm_nv::read_counter(link, WOLFOS_ROLLBACK_INDEX)?;
            let first = tpm_nv::increment(link, WOLFOS_ROLLBACK_INDEX)?;
            let second = tpm_nv::increment(link, WOLFOS_ROLLBACK_INDEX)?;
            Ok::<_, tpm_nv::NvError>((defined, before, first, second))
        })
    });
    let (defined, before, first, second) = match counter {
        Ok(Ok((_, Ok(values)))) => values,
        Ok(Ok((_, Err(error)))) => fail("nv_counter", &error),
        Ok(Err(error)) => fail("nv_transport", &error),
        Err(error) => fail("map", &error),
    };
    let older_refused = second.checked_sub(1).is_some_and(|older| {
        matches!(
            tpm_nv::admit_security_version(Some(second), older),
            Err(Rollback::Older { .. })
        )
    });
    let current_admitted = tpm_nv::admit_security_version(Some(second), second).is_ok();
    let mut before_text = [0u8; 20];
    let before_text = match before {
        Some(value) => decimal(value, &mut before_text),
        None => "none",
    };
    serial::write_fmt(format_args!(
        "WOLFOS_TPM_NV_COUNTER index={:#010x} defined={} before={} first={} second={} older_refused={} current_admitted={} transport=crb released=1\n",
        WOLFOS_ROLLBACK_INDEX,
        defined.name(),
        before_text,
        first,
        second,
        u8::from(older_refused),
        u8::from(current_admitted),
    ));
    serial::qemu_exit_success()
}

#[cfg(any(feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke"))]
fn decimal(mut value: u64, buffer: &mut [u8; 20]) -> &str {
    let mut at = buffer.len();
    loop {
        at -= 1;
        buffer[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    core::str::from_utf8(&buffer[at..]).unwrap_or("?")
}

/// Read 00:00.0 through a transient read-only ECAM window and through
/// legacy mechanism #1, and report whether they agree (ADR-0128). Only
/// a failed unmap is fatal; every other outcome is reported and boot
/// goes on with ECAM unused.
/// Whether every ECAM region is clear of the local APIC, I/O APIC and
/// declared IOMMU register windows. Prints one ownership line either
/// way; any doubt is reported as not clear, and nothing is mapped.
/// ADR-0176: tie every MADT I/O APIC to the IVRS requester ID its
/// interrupt messages carry (Linux v6.12 `check_ioapic_information`).
/// Report only: interrupt remapping stays off, and until this reads
/// complete no remapping table may be built for an I/O APIC source.
fn report_ioapic_sources(specials: Option<&IvrsSpecialDevices>, madt: Option<&MadtSummary>) {
    let Some(specials) = specials else {
        serial::write_line("WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=unknown reason=invalid_special_entries intremap=0");
        return;
    };
    let Some(madt) = madt else {
        serial::write_line("WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=unknown reason=no_madt intremap=0");
        return;
    };
    match specials.ioapic_sources(madt) {
        Ok(tied) => serial::write_fmt(format_args!(
            "WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=complete ioapics={} tied={} hpets={} intremap=0\n",
            madt.io_apics,
            tied,
            specials.iter().filter(|device| device.variety() == IvrsSpecialVariety::Hpet).count(),
        )),
        Err(error) => serial::write_fmt(format_args!(
            "WOLFOS_ACPI_IVRS_IOAPIC_SOURCES status=incomplete reason={error:?} ioapics={} intremap=0\n",
            madt.io_apics,
        )),
    }
}

fn ecam_clear_of_owned_mmio(
    summary: &McfgSummary,
    madt: Option<&MadtSummary>,
    dmar: &DeclaredUnits,
    ivrs: &DeclaredUnits,
    hpet: &HpetBlocks,
    tpm: Tpm2Discovery,
) -> bool {
    let Some(madt) = madt else {
        serial::write_line("WOLFOS_ACPI_MCFG_OWNERSHIP status=unknown reason=no_madt ecam=0");
        return false;
    };
    let mut owned = OwnedWindows::from_madt(madt);
    for units in [dmar, ivrs] {
        if units.declared() != units.iter().count() {
            owned.mark_incomplete();
        }
        for unit in units.iter() {
            owned.add_iommu(unit.register_base);
        }
    }
    // Every firmware HPET block, and the block the kernel's clock maps
    // at its fixed address whether or not firmware declared it
    // (ADR-0136). A malformed or surplus HPET table leaves the set
    // unknown.
    let hpet_blocks = match hpet.bases() {
        Some(bases) => {
            for &base in bases {
                owned.add_hpet(base);
            }
            if !bases.contains(&crate::hpet_clock::HPET_MMIO_BASE) {
                owned.add_hpet(crate::hpet_clock::HPET_MMIO_BASE);
            }
            bases.len()
        }
        None => {
            owned.mark_incomplete();
            0
        }
    };
    // The TPM's MMIO as far as its TPM2 table names it (ADR-0147).
    let tpm_owned = owned.add_tpm(tpm);
    let Some(windows) = owned.windows() else {
        serial::write_line("WOLFOS_ACPI_MCFG_OWNERSHIP status=unknown reason=unrecorded_owner ecam=0");
        return false;
    };
    match ecam_mmio_conflict(summary, windows) {
        Some((region, window)) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_MCFG_OWNERSHIP status=conflict segment={} base={:#x} window={:#x}+{:#x} ecam=0\n",
                region.segment, region.base, window.base, window.length,
            ));
            false
        }
        None => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_MCFG_OWNERSHIP status=clear windows={} iommu_units={} hpet_blocks={} tpm={}\n",
                windows.len(), dmar.iter().count() + ivrs.iter().count(), hpet_blocks, tpm_owned.name(),
            ));
            true
        }
    }
}

/// `io:0x608/4`, `memory:0x…/4`, `absent` or `refused:<reason>`.
struct RegisterText(Register);

impl core::fmt::Display for RegisterText {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            Register::Absent => f.write_str("absent"),
            Register::Io { port, bytes } => write!(f, "io:{port:#x}/{bytes}"),
            Register::Memory { address, bytes } => write!(f, "memory:{address:#x}/{bytes}"),
            Register::Refused(reason) => write!(f, "refused:{}", reason.label()),
        }
    }
}

/// ADR-0191: report the PM timer the FADT declares, then read (only
/// read) it. A missing, invalid or duplicated FADT is reported and does
/// not stop the boot. A declared timer that does not count does.
fn report_fadt(tables: usize, fadt: Option<Result<FadtSummary, crate::acpi_tables::TableError>>) -> bool {
    let summary = match (tables, fadt) {
        (0, _) => {
            serial::write_line("WOLFOS_ACPI_FADT status=absent pm_timer=0");
            return true;
        }
        (1, Some(Ok(summary))) => summary,
        (1, Some(Err(error))) => {
            serial::write_fmt(format_args!("WOLFOS_ACPI_FADT status=invalid error={error:?} pm_timer=0\n"));
            return true;
        }
        _ => {
            serial::write_line("WOLFOS_ACPI_FADT status=duplicate pm_timer=0");
            return true;
        }
    };
    let timer = summary.pm_timer.map_or(RegisterText(Register::Absent), |timer| RegisterText(timer.register));
    let timer_bits = summary.pm_timer.map_or(0, |timer| timer.width_bits);
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_FADT_OK revision={} length={} flags={:#x} hw_reduced={} pm_timer={} timer_bits={}\n",
        summary.revision, summary.length, summary.flags, u8::from(summary.hw_reduced), timer, timer_bits,
    ));
    crate::acpi_pm_timer::report(summary.pm_timer)
}

fn probe_host_bridge_ecam(hhdm: u64, memmap: &[&Entry], summary: &McfgSummary) -> bool {
    use crate::driver_security::pcie_acs::ExtConfigRead;
    let read = ecam_window::with_function(hhdm, memmap, summary, 0, 0, 0, 0, |window| {
        (window.read_u32(0x00), window.read_u32(0x08), window.read_u32(0x100))
    });
    match read {
        Ok((id, class_rev, ext_header)) => {
            let host = pci::PciAddress { bus: 0, device: 0, function: 0 };
            let legacy_id = pci::legacy_read_u32(host, 0x00);
            let legacy_class_rev = pci::legacy_read_u32(host, 0x08);
            let agree = id != u32::MAX && id == legacy_id && class_rev == legacy_class_rev;
            serial::write_fmt(format_args!(
                "WOLFOS_ECAM_PROBE bdf=0000:00:00.0 id={id:#010x} class_rev={class_rev:#010x} legacy_id={legacy_id:#010x} legacy_class_rev={legacy_class_rev:#010x} match={} ext_header={ext_header:#010x} readonly=1 unmapped=1\n",
                u8::from(agree),
            ));
            true
        }
        Err(ecam_window::EcamError::Rollback) => {
            serial::write_line("WOLFOS_ECAM_PROBE_ERROR mapping_rollback");
            false
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ECAM_PROBE status=refused reason={error:?} unmapped=1\n"
            ));
            true
        }
    }
}

#[cfg(not(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke")))]
pub fn discover(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) -> bool {
    discover_inner(info, hhdm, memmap)
}

#[cfg(feature = "qemu-iommu-smoke")]
pub fn discover_qemu_iommu(
    info: RsdpInfo,
    hhdm: u64,
    memmap: &[&Entry],
    qemu_test_device: crate::pci::PciAddress,
) -> bool {
    discover_inner(info, hhdm, memmap, qemu_test_device)
}

#[cfg(feature = "qemu-amdvi-smoke")]
pub fn discover_qemu_amdvi(
    info: RsdpInfo,
    hhdm: u64,
    memmap: &[&Entry],
    qemu_test_device: crate::pci::PciAddress,
) -> bool {
    discover_inner(info, hhdm, memmap, qemu_test_device)
}

/// Find and decode the one FADT the root table lists.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
fn find_fadt(
    info: RsdpInfo,
    hhdm: u64,
    memmap: &[&Entry],
) -> Result<crate::acpi_power::Fadt, &'static str> {
    use crate::acpi_power::parse_fadt;

    let (root_phys, want_xsdt) = match info.xsdt_physical {
        Some(xsdt) if xsdt != 0 => (xsdt, true),
        _ => (info.rsdt_physical as u64, false),
    };
    // SAFETY: as in `discover_inner`, every table is bounds- and
    // checksum-checked inside mapped ACPI firmware RAM before it is read.
    let Ok(root_sdt) = (unsafe { load_sdt(root_phys, hhdm, memmap) }) else {
        return Err("root_unreadable");
    };
    if root_sdt.signature() != if want_xsdt { *b"XSDT" } else { *b"RSDT" } {
        return Err("root_signature");
    }
    let Ok(root) = RootTable::parse(&root_sdt) else {
        return Err("root_invalid");
    };
    let mut fadt = None;
    for index in 0..root.len().min(MAX_ROOT_ENTRIES) {
        let Some(phys) = root.physical_at(index) else {
            return Err("root_pointer");
        };
        // SAFETY: see above.
        let Ok(table) = (unsafe { load_sdt(phys, hhdm, memmap) }) else {
            return Err("table_unreadable");
        };
        if table.signature() == *b"FACP" {
            if fadt.is_some() {
                return Err("duplicate_fadt");
            }
            fadt = Some(match parse_fadt(table.bytes()) {
                Ok(fadt) => fadt,
                Err(error) => {
                    serial::write_fmt(format_args!("WOLFOS_ACPI_FADT_FAIL error={error:?}\n"));
                    return Err("fadt");
                }
            });
        }
    }
    fadt.ok_or("no_fadt")
}

/// What the kernel needs, read once from the FADT and DSDT, to power the
/// machine off (S5) or reset it later without walking ACPI tables again.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
#[derive(Clone, Copy, Debug)]
pub struct PowerPlan {
    pub fadt: crate::acpi_power::Fadt,
    /// `\_S5` sleep types, if the DSDT has a usable one.
    pub s5: Option<crate::acpi_power::SleepTypes>,
}

/// Whether the DSDT or an SSDT declares a battery and a lid (PNP0C0A,
/// PNP0C0D). A declared one is `Some(true)` even if the firmware may say
/// later that it is absent; `None` where a table could not be read whole.
#[cfg(wolfos_desktop)]
pub fn battery_and_lid(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) -> (Option<bool>, Option<bool>) {
    use crate::aml::{Object, Walk, for_each_object, names_id};

    let (mut battery, mut lid, mut whole) = (false, false, true);
    let mut look = |bytes: &[u8]| {
        let read = for_each_object(&bytes[SDT_HEADER_LEN..], &mut |path, object| {
            if let Object::Name(data) = object
                && path.last().is_some_and(|name| name == *b"_HID" || name == *b"_CID")
            {
                battery |= names_id(data, b"PNP0C0A");
                lid |= names_id(data, b"PNP0C0D");
            }
            Walk::Continue
        });
        // What stands inside a conditional was not seen.
        whole &= read == Ok(false);
    };
    let mut others = || -> Option<u64> {
        let root = match info.xsdt_physical {
            Some(xsdt) if xsdt != 0 => xsdt,
            _ => info.rsdt_physical.into(),
        };
        // SAFETY: as in `discover_inner`, every table is bounds- and
        // checksum-checked inside mapped ACPI firmware RAM before it is read.
        let root = unsafe { load_sdt(root, hhdm, memmap) }.ok()?;
        let root = RootTable::parse(&root).ok()?;
        let mut dsdt = None;
        for index in 0..root.len().min(MAX_ROOT_ENTRIES) {
            // SAFETY: see above.
            let table = unsafe { load_sdt(root.physical_at(index)?, hhdm, memmap) }.ok()?;
            match &table.signature() {
                b"SSDT" => look(table.bytes()),
                b"FACP" => dsdt = Some(crate::acpi_power::parse_fadt(table.bytes()).ok()?.dsdt),
                _ => {}
            }
        }
        dsdt
    };
    let dsdt = others();
    // SAFETY: see above.
    match dsdt.and_then(|dsdt| unsafe { load_sdt(dsdt, hhdm, memmap) }.ok()) {
        Some(dsdt) if dsdt.signature() == *b"DSDT" => look(dsdt.bytes()),
        _ => whole = false,
    }
    let said = |found: bool| if found || whole { Some(found) } else { None };
    (said(battery), said(lid))
}

/// Read the FADT and `\_S5`, printing WOLFOS_ACPI_FADT_OK and
/// WOLFOS_ACPI_S5_OK (or why `\_S5` is missing). Fails only without a FADT.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn power_plan(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) -> Result<PowerPlan, &'static str> {
    use crate::acpi_power::{find_s5, ResetTarget};

    let fadt = find_fadt(info, hhdm, memmap)?;
    let reset = match fadt.reset_target() {
        Ok((ResetTarget::Port(port), value)) => (1u8, u64::from(port), value),
        Ok((ResetTarget::Memory(address), value)) => (0, address, value),
        Ok((ResetTarget::PciConfig { device, function, offset }, value)) => {
            (2, (u64::from(device) << 32) | (u64::from(function) << 16) | u64::from(offset), value)
        }
        Err(_) => (0xff, 0, 0),
    };
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_FADT_OK revision={} pm1a_cnt={:#x} pm1b_cnt={:#x} smi_cmd={:#x} acpi_enable={:#x} dsdt={:#x} reset_space={} reset_address={:#x} reset_value={:#x}\n",
        fadt.revision,
        fadt.pm1a_cnt,
        fadt.pm1b_cnt.unwrap_or(0),
        fadt.smi_cmd,
        fadt.acpi_enable,
        fadt.dsdt,
        reset.0,
        reset.1,
        reset.2,
    ));
    // SAFETY: as in `discover_inner`, the DSDT is bounds- and
    // checksum-checked inside mapped ACPI firmware RAM before it is read.
    let s5 = match unsafe { load_sdt(fadt.dsdt, hhdm, memmap) } {
        Err(_) => {
            serial::write_line("WOLFOS_ACPI_S5_MISSING reason=dsdt_unreadable");
            None
        }
        Ok(dsdt) => match find_s5(dsdt.bytes()) {
            Ok(types) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_S5_OK dsdt_bytes={} slp_typ_a={} slp_typ_b={}\n",
                    dsdt.bytes().len(),
                    types.a,
                    types.b
                ));
                Some(types)
            }
            Err(error) => {
                serial::write_fmt(format_args!("WOLFOS_ACPI_S5_MISSING reason={error:?}\n"));
                None
            }
        },
    };
    Ok(PowerPlan { fadt, s5 })
}

/// What suspending to RAM needs of the tables (ADR-0416): `\_S3`, the FACS and
/// the PM1 event block.
#[cfg(any(feature = "acpi-s3-smoke", protected_desktop))]
pub fn sleep_plan(info: RsdpInfo, plan: &PowerPlan, hhdm: u64, memmap: &[&Entry]) -> Result<crate::suspend::Plan, &'static str> {
    use crate::acpi_power::{FACS_LENGTH, PowerError, find_s3, parse_facs, parse_sleep_fadt};

    // The FADT again, for the fields only this stage reads.
    let (root_phys, _) = match info.xsdt_physical {
        Some(xsdt) if xsdt != 0 => (xsdt, true),
        _ => (info.rsdt_physical as u64, false),
    };
    // SAFETY: as in `find_fadt`, every table is bounds- and checksum-checked
    // inside mapped ACPI firmware RAM before it is read.
    let root_sdt = unsafe { load_sdt(root_phys, hhdm, memmap) }.map_err(|_| "root_unreadable")?;
    let root = RootTable::parse(&root_sdt).map_err(|_| "root_invalid")?;
    let mut sleep = None;
    for index in 0..root.len().min(MAX_ROOT_ENTRIES) {
        let phys = root.physical_at(index).ok_or("root_pointer")?;
        // SAFETY: see above.
        let table = unsafe { load_sdt(phys, hhdm, memmap) }.map_err(|_| "table_unreadable")?;
        if table.signature() == *b"FACP" {
            // A sleep that fails takes everything open with it: only where
            // it was tried, on QEMU, by its tables' maker.
            if table.bytes().get(10..16) != Some(b"BOCHS ") {
                return Err("untried_hardware");
            }
            sleep = Some(parse_sleep_fadt(table.bytes()).map_err(|_| "fadt")?);
        }
    }
    let sleep = sleep.ok_or("no_fadt")?;
    // SAFETY: as above.
    let dsdt = unsafe { load_sdt(plan.fadt.dsdt, hhdm, memmap) }.map_err(|_| "dsdt_unreadable")?;
    let types = find_s3(dsdt.bytes()).map_err(|error| if error == PowerError::NoS3 { "no_s3" } else { "s3_unusable" })?;
    // The FACS has no checksum: only its place in ACPI memory, its
    // signature and its length are checked.
    if !allowed_firmware_region(sleep.facs, FACS_LENGTH, memmap) {
        return Err("facs_outside_acpi_memory");
    }
    // SAFETY: the FACS lies in mapped ACPI firmware RAM (checked above).
    let facs_bytes = unsafe { core::slice::from_raw_parts((hhdm + sleep.facs) as *const u8, FACS_LENGTH) };
    let facs = parse_facs(facs_bytes).map_err(|_| "facs")?;
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_S3_OK slp_typ_a={} slp_typ_b={} facs={:#x} facs_length={} facs_version={} waking_vector={:#x} pm1a_evt={:#x}\n",
        types.a, types.b, sleep.facs, facs.length, facs.version, facs.waking_vector, sleep.pm1a_evt,
    ));
    Ok(crate::suspend::Plan { facs: sleep.facs, pm1a_evt: sleep.pm1a_evt, types })
}

/// The S3 smoke (ADR-0416): suspend to RAM, and come back. Returns after a
/// checked resume so that the S5 smoke after it powers the machine off; halts
/// otherwise.
#[cfg(feature = "acpi-s3-smoke")]
pub fn s3_smoke(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) {
    let found = power_plan(info, hhdm, memmap).and_then(|plan| Ok((plan, sleep_plan(info, &plan, hhdm, memmap)?)));
    let done = match found {
        Ok((plan, sleep)) => crate::acpi_s3_smoke::run(hhdm, sleep, &plan.fadt),
        Err(reason) => {
            serial::write_fmt(format_args!("WOLFOS_S3_FAIL reason={reason}\n"));
            false
        }
    };
    if !done {
        crate::halt_forever();
    }
}

/// The DMAR unit the protected desktop is to use, the devices it translates
/// and whether firmware keeps memory for DMA of any of them (ADR-0607).
#[cfg(protected_desktop)]
fn vtd_for_the_desktop(table: &Sdt<'_>, width: u8, regions_declared: usize) {
    use crate::acpi_tables::{TableError, dmar_subhierarchy_endpoint, dmar_translated_endpoint};
    use crate::pci::PciAddress;
    use crate::protected_devices::{Family, record_covered, record_endpoints, record_unit, refuse_unit};
    use wolfos_model::unit_evidence::{Reserved, chosen_unit, reserved_blocks};

    let mut kinds = [(0u16, false); MAX_IOMMU_UNIT_REPORTS];
    let mut bases = [0u64; MAX_IOMMU_UNIT_REPORTS];
    let mut count = 0;
    let Ok(units) = dmar_units(table) else { return };
    for unit in units.flatten() {
        if count == kinds.len() {
            refuse_unit("too_many_vtd_units");
            return;
        }
        (kinds[count], bases[count]) = ((unit.segment(), unit.include_all_pci_devices()), unit.register_base());
        count += 1;
    }
    let chosen = match chosen_unit(&kinds[..count]) {
        Ok(n) => bases[n],
        Err(why) => {
            refuse_unit(why);
            return;
        }
    };
    let resolve = |bus: u8, device: u8, function: u8| {
        dmar_units(table).and_then(|units| dmar_translated_endpoint(units, 0, bus, device, function))
    };
    // Below a bridge, a sub-hierarchy scope naming that bridge takes the
    // function from the include-all unit (ADR-0608).
    let below = |bus: u8, device: u8, function: u8| {
        let bridge = PciAddress { bus, device, function };
        let class = crate::pci::legacy_read_u32(bridge, 0x08);
        let buses = crate::pci::legacy_read_u32(bridge, 0x18);
        (class != u32::MAX && class >> 16 == 0x06_04).then_some(((buses >> 8) as u8, (buses >> 16) as u8))
    };
    let resolve_any = |function: PciAddress| {
        let found = resolve(function.bus, function.device, function.function);
        if function.bus == 0 {
            return found;
        }
        let sub = || {
            dmar_units(table).and_then(|units| {
                dmar_subhierarchy_endpoint(units, 0, (function.bus, function.device, function.function), below)
            })
        };
        match found {
            Err(TableError::UnclaimedDevice) => sub(),
            Ok(endpoint) if endpoint.claim() == crate::acpi_tables::TranslationClaim::DmarIncludeAll => match sub() {
                Err(TableError::UnclaimedDevice) => Ok(endpoint),
                other => other,
            },
            other => other,
        }
    };
    let mut blocking = 0;
    let mut regions_seen = 0;
    match crate::acpi_tables::dmar_reserved(table) {
        Err(_) => blocking += 1,
        Ok(regions) => for region in regions {
            regions_seen += 1;
            // A region that names no device is for any of them.
            if region.scopes().next().is_none() {
                blocking += 1;
                continue;
            }
            let named = region.scopes().map(|scope| match scope {
                Ok(_) if region.segment != 0 => Reserved::Other,
                Ok(scope) if scope.path_length == 1 => match resolve(scope.start_bus, scope.path[0].device, scope.path[0].function) {
                    Ok(endpoint) if endpoint.unit_base() == chosen => Reserved::Chosen,
                    Ok(_) => Reserved::Other,
                    Err(TableError::UnclaimedDevice) => Reserved::Nowhere,
                    Err(_) => Reserved::Unknown,
                },
                _ => Reserved::Unknown,
            });
            blocking += usize::from(reserved_blocks(named));
        },
    }
    if regions_seen != regions_declared {
        blocking += 1;
    }
    record_unit(Family::Vtd, chosen, width, blocking);
    let ours = |function: PciAddress| resolve_any(function).ok().filter(|endpoint| endpoint.unit_base() == chosen);
    record_endpoints(ours);
    record_covered(|function| ours(function).is_some());
}

/// The S5 smoke: power off, or say why not and halt. Returns `()` rather
/// than `!` so the boot code after its call site stays reachable.
#[cfg(feature = "acpi-poweroff-smoke")]
pub fn power_off_smoke(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) {
    let reason = match power_plan(info, hhdm, memmap) {
        Ok(plan) => enter_s5(&plan),
        Err(reason) => reason,
    };
    serial::write_fmt(format_args!("WOLFOS_ACPI_POWEROFF_FAIL reason={reason}\n"));
    crate::halt_forever();
}

/// Have the firmware hand ACPI over, if it still has it. What PM1a control
/// said before, and whether it had to be asked.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "acpi-s3-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn take_over(fadt: &crate::acpi_power::Fadt) -> Result<(u16, bool), &'static str> {
    use crate::acpi_power::{needs_acpi_enable, SCI_EN};
    use x86_64::instructions::port::Port;

    let mut pm1a = Port::<u16>::new(fadt.pm1a_cnt);
    // SAFETY: the FADT names this port as the PM1a control block; it is
    // only read here.
    let before = unsafe { pm1a.read() };
    if !needs_acpi_enable(fadt, before) {
        return Ok((before, false));
    }
    // SAFETY: the FADT names SMI_CMD and the value that asks firmware
    // to hand ACPI over; this is the documented sequence.
    unsafe { Port::<u8>::new(fadt.smi_cmd as u16).write(fadt.acpi_enable) };
    let mut tries = 0u32;
    // SAFETY: read-only polling of PM1a control.
    while unsafe { pm1a.read() } & SCI_EN == 0 {
        tries += 1;
        if tries > 3_000_000 {
            return Err("sci_en_timeout");
        }
        core::hint::spin_loop();
    }
    Ok((before, true))
}

/// The DSDT and then the SSDTs, each with its revision and without its
/// header, until `each` wants no more. False if not all could be read.
#[cfg(wolfos_desktop)]
pub fn definitions(info: RsdpInfo, hhdm: u64, memmap: &[&Entry], each: &mut dyn FnMut(u8, &'static [u8]) -> bool) -> bool {
    let root = match info.xsdt_physical {
        Some(xsdt) if xsdt != 0 => xsdt,
        _ => info.rsdt_physical.into(),
    };
    // SAFETY: as in `discover_inner`, every table is bounds- and
    // checksum-checked inside mapped ACPI firmware RAM before it is read.
    // That memory is never given to anything else, so it stays for good.
    let load = |physical| unsafe { load_sdt(physical, hhdm, memmap) }.ok();
    let Some(root) = load(root) else { return false };
    let Ok(root) = RootTable::parse(&root) else { return false };
    let count = root.len().min(MAX_ROOT_ENTRIES);
    let Ok(fadt) = find_fadt(info, hhdm, memmap) else { return false };
    let Some(first) = load(fadt.dsdt).filter(|table: &Sdt<'static>| table.signature() == *b"DSDT") else { return false };
    if !each(first.bytes()[8], &first.bytes()[SDT_HEADER_LEN..]) {
        return false;
    }
    let mut whole = count == root.len();
    for index in 0..count {
        match root.physical_at(index).and_then(load) {
            Some(table) if table.signature() == *b"SSDT" => {
                if !each(table.bytes()[8], &table.bytes()[SDT_HEADER_LEN..]) {
                    return false;
                }
            }
            Some(_) => {}
            None => whole = false,
        }
    }
    whole
}

/// Enter ACPI S5 (soft off) the way the FADT and DSDT describe: hand ACPI
/// to the OS if firmware still owns it, then write SLP_TYP and SLP_EN to
/// PM1a (and PM1b). Returns only if something stops it, with the reason; a
/// working machine powers off.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn enter_s5(plan: &PowerPlan) -> &'static str {
    use crate::acpi_power::{sleep_command, SCI_EN, SLP_EN};
    use x86_64::instructions::port::Port;

    let fadt = &plan.fadt;
    let Some(types) = plan.s5 else {
        return "s5";
    };
    let mut pm1a = Port::<u16>::new(fadt.pm1a_cnt);
    let mut pm1b = fadt.pm1b_cnt.map(Port::<u16>::new);
    let (before, enabled_by_os) = match take_over(fadt) {
        Ok((before, asked)) => (before, u8::from(asked)),
        Err(why) => return why,
    };
    // SAFETY: read-only.
    let current = unsafe { pm1a.read() };
    let command = sleep_command(current, types.a);
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_POWEROFF pm1a_before={:#06x} sci_en={} os_enabled={} pm1a_write={:#06x}\n",
        before,
        current & SCI_EN,
        enabled_by_os,
        command
    ));
    // SAFETY: entering S5 through PM1 control is what the FADT and `\_S5`
    // describe, and only a deliberate power-off reaches it. Sleep type
    // first, then the same value with SLP_EN, PM1b alongside PM1a.
    unsafe {
        if let Some(port) = pm1b.as_mut() {
            let b = port.read();
            port.write(sleep_command(b, types.b) & !SLP_EN);
        }
        pm1a.write(command & !SLP_EN);
        if let Some(port) = pm1b.as_mut() {
            let b = port.read();
            port.write(sleep_command(b, types.b));
        }
        pm1a.write(command);
    }
    for _ in 0..200_000_000u64 {
        core::hint::spin_loop();
    }
    "still_running"
}

/// Reset the machine through the FADT reset register (ACPI 2.0+, flag
/// RESET_REG_SUP): an I/O port or a PCI configuration byte on bus 0. A
/// memory-space register is refused rather than mapped here. `announce`
/// gets (space, address, value) right before the write and may refuse it.
/// Returns only if the write did not reset the machine, with the reason.
#[cfg(any(feature = "acpi-reset-smoke", feature = "serial-shell", wolfos_desktop))]
pub fn reset_through(
    fadt: &crate::acpi_power::Fadt,
    announce: impl FnOnce(u8, u64, u8) -> Result<(), &'static str>,
) -> &'static str {
    use crate::acpi_power::{pci_config_byte, ResetTarget};
    use x86_64::instructions::port::Port;

    let (target, value) = match fadt.reset_target() {
        Ok(found) => found,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_ACPI_RESET_UNAVAILABLE register={error:?}\n"));
            return "reset_register";
        }
    };
    let (space, address) = match target {
        ResetTarget::Port(port) => (1u8, u64::from(port)),
        ResetTarget::PciConfig { device, function, offset } => {
            (2, (u64::from(device) << 32) | (u64::from(function) << 16) | u64::from(offset))
        }
        ResetTarget::Memory(_) => return "memory_reset_register",
    };
    let pci = match target {
        ResetTarget::PciConfig { device, function, offset } => {
            let Some(found) = pci_config_byte(device, function, offset) else {
                return "pci_address";
            };
            Some(found)
        }
        _ => None,
    };
    if let Err(reason) = announce(space, address, value) {
        return reason;
    }
    match (target, pci) {
        // SAFETY: the FADT names this port and value as the way to reset
        // the machine; only a deliberate reset reaches it.
        (ResetTarget::Port(port), _) => unsafe { Port::<u8>::new(port).write(value) },
        // SAFETY: legacy configuration mechanism #1; the FADT names this
        // bus 0 register and value as the reset.
        (_, Some((cf8, data))) => unsafe {
            Port::<u32>::new(0xcf8).write(cf8);
            Port::<u8>::new(data).write(value);
        },
        _ => return "pci_address",
    }
    for _ in 0..200_000_000u64 {
        core::hint::spin_loop();
    }
    "still_running"
}

/// Read a byte of CMOS RAM through the RTC index/data ports, NMI masked.
#[cfg(feature = "acpi-reset-smoke")]
fn cmos_read(register: u8) -> u8 {
    use x86_64::instructions::port::Port;
    // SAFETY: the RTC/CMOS index and data ports are architectural on PC
    // platforms; reading a RAM byte has no side effect.
    unsafe {
        Port::<u8>::new(0x70).write(crate::acpi_power::cmos_index(register));
        Port::<u8>::new(0x71).read()
    }
}

/// Write a byte of CMOS RAM, NMI masked.
#[cfg(feature = "acpi-reset-smoke")]
fn cmos_write(register: u8, value: u8) {
    use x86_64::instructions::port::Port;
    // SAFETY: as above; only the two mark bytes, which no firmware field
    // uses, are ever written.
    unsafe {
        Port::<u8>::new(0x70).write(crate::acpi_power::cmos_index(register));
        Port::<u8>::new(0x71).write(value);
    }
}

#[cfg(feature = "acpi-reset-smoke")]
fn read_reset_mark() -> [u8; 2] {
    let [(a, _), (b, _)] = crate::acpi_power::RESET_MARK;
    [cmos_read(a), cmos_read(b)]
}

#[cfg(feature = "acpi-reset-smoke")]
fn set_reset_mark(on: bool) {
    for (index, value) in crate::acpi_power::RESET_MARK {
        cmos_write(index, if on { value } else { 0 });
    }
}

/// The reset smoke. On the first boot, set a CMOS mark and reset through
/// the FADT reset register; on the boot that follows, clear the mark and
/// return so the S5 smoke powers the machine off. Halts with the reason if
/// the reset can't be made or doesn't happen.
#[cfg(feature = "acpi-reset-smoke")]
pub fn reset_smoke(info: RsdpInfo, hhdm: u64, memmap: &[&Entry]) {
    let mark = read_reset_mark();
    if crate::acpi_power::reset_marked(mark) {
        set_reset_mark(false);
        let cleared = read_reset_mark() == [0, 0];
        serial::write_fmt(format_args!(
            "WOLFOS_ACPI_RESET_RETURNED mark_cleared={}\n",
            u8::from(cleared)
        ));
        if !cleared {
            serial::write_line("WOLFOS_ACPI_RESET_FAIL reason=mark_stuck");
            crate::halt_forever();
        }
        return;
    }
    let reason = match find_fadt(info, hhdm, memmap) {
        Err(reason) => reason,
        Ok(fadt) => reset_through(&fadt, |space, address, value| {
            set_reset_mark(true);
            if !crate::acpi_power::reset_marked(read_reset_mark()) {
                return Err("mark_not_kept");
            }
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_RESET revision={} space={} address={:#x} value={:#x} mark=1\n",
                fadt.revision, space, address, value
            ));
            Ok(())
        }),
    };
    // Nothing reset: drop the mark so a later boot doesn't read it as one.
    set_reset_mark(false);
    serial::write_fmt(format_args!("WOLFOS_ACPI_RESET_FAIL reason={reason}\n"));
    crate::halt_forever();
}

/// One line per host bridge with what its `_CRS` declares it forwards
/// (ADR-0312): each memory and I/O aperture, or that none can be trusted.
fn report_apertures(bridge: &crate::pci_osc::HostBridge<'_>) {
    use crate::aml::ApertureKind;
    let Some(apertures) = bridge.apertures else {
        serial::write_fmt(format_args!("WOLFOS_ACPI_HOST_APERTURES bridge={:?} status=unknown\n", bridge.path));
        return;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_HOST_APERTURES bridge={:?} count={}",
        bridge.path,
        apertures.iter().flatten().count(),
    ));
    for aperture in apertures.iter().flatten() {
        let kind = match aperture.kind {
            ApertureKind::Memory => "mem",
            ApertureKind::Io => "io",
        };
        serial::write_fmt(format_args!(" {kind}={:#x}-{:#x}", aperture.min, aperture.max));
    }
    serial::write_line("");
}

/// ADR-0313: the Names of the bridge's own scope its `_OSC` is given a
/// private copy of: their segments only, never their values, which are
/// firmware data.
fn report_osc_names(bridge: &crate::pci_osc::HostBridge<'_>) {
    let names = bridge.osc_names.iter().flatten();
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_OSC_NAMES bridge={:?} count={}",
        bridge.path,
        names.clone().count(),
    ));
    for (name, _) in names {
        let printable = name.iter().all(|&b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_');
        match core::str::from_utf8(name) {
            Ok(text) if printable => serial::write_fmt(format_args!(" name={text}")),
            _ => serial::write_fmt(format_args!(" name=?")),
        }
    }
    serial::write_line("");
}

/// ADR-0300: every PCI host bridge the DSDT declares, and what its
/// `_OSC` answers in query mode, which changes nothing in the firmware.
/// ADR-0301: where the query offers native hot-plug, the request is
/// committed (`_OSC` without the query flag), handing hot-plug of that
/// bridge's slots to this kernel; a commit the firmware accepts in full is
/// returned as the bridge's proof. The evaluator reads no namespace object
/// but the method's own arguments and the buffers it creates.
/// Most SSDTs read for host bridges (ADR-0316). Laptops commonly carry
/// 10 to 30 and servers more; past this many, nothing is granted.
const MAX_SSDTS: usize = 64;

fn report_host_bridge_osc(
    dsdt: Option<u64>,
    ssdts: &[u64; MAX_SSDTS],
    ssdt_count: usize,
    hhdm: u64,
    memmap: &[&Entry],
) -> ([crate::pci_osc::BridgeOutcome; crate::pci_osc::MAX_HOST_BRIDGES], bool) {
    use crate::pci_osc::{host_bridges_in, osc_handshake_with_names, Block, BridgeOutcome, MAX_HOST_BRIDGES, OSC_REQUESTED, OSC_SUPPORT};
    // With no table read, no bridge's range is known, so nothing is granted.
    let mut committed = ([BridgeOutcome::default(); MAX_HOST_BRIDGES], false);
    let Some(physical) = dsdt else {
        serial::write_line("WOLFOS_ACPI_OSC_TABLE status=no_dsdt committed=0");
        return committed;
    };
    // SAFETY: as in `discover_inner`, the DSDT is bounds- and
    // checksum-checked inside mapped ACPI firmware RAM before it is read.
    let table = match unsafe { load_sdt(physical, hhdm, memmap) } {
        Ok(table) if table.signature() == *b"DSDT" => table,
        _ => {
            serial::write_line("WOLFOS_ACPI_OSC_TABLE status=dsdt_unreadable committed=0");
            return committed;
        }
    };
    let bytes = table.bytes();
    // ADR-0316: the DSDT and every SSDT are one namespace. A bridge may be
    // declared, or completed, in an SSDT; an SSDT that cannot be read or
    // walked might declare one, so then no bridge's range is known.
    if ssdt_count > MAX_SSDTS {
        serial::write_fmt(format_args!("WOLFOS_ACPI_OSC_TABLE status=too_many_ssdts ssdts={ssdt_count} committed=0\n"));
        return committed;
    }
    let mut loaded = [const { None }; MAX_SSDTS];
    for (slot, physical) in loaded.iter_mut().zip(&ssdts[..ssdt_count]) {
        // SAFETY: as for the DSDT above.
        match unsafe { load_sdt(*physical, hhdm, memmap) } {
            Ok(ssdt) if ssdt.signature() == *b"SSDT" => *slot = Some(ssdt),
            _ => {
                serial::write_line("WOLFOS_ACPI_OSC_TABLE status=ssdt_unreadable committed=0");
                return committed;
            }
        }
    }
    let mut blocks = [Block { aml: &[], wide: false }; 1 + MAX_SSDTS];
    blocks[0] = Block { aml: &bytes[SDT_HEADER_LEN..], wide: bytes[8] >= 2 };
    for (block, ssdt) in blocks[1..].iter_mut().zip(loaded.iter().flatten()) {
        let ssdt_bytes = ssdt.bytes();
        *block = Block { aml: &ssdt_bytes[SDT_HEADER_LEN..], wide: ssdt_bytes[8] >= 2 };
    }
    let (bridges, count) = match host_bridges_in(&blocks[..1 + ssdt_count]) {
        Ok(found) => found,
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_ACPI_OSC_TABLE status=unreadable reason={error:?} ssdts={ssdt_count} committed=0\n"
            ));
            return committed;
        }
    };
    serial::write_fmt(format_args!(
        "WOLFOS_ACPI_OSC_TABLE status=read revision={} bridges={count}\n",
        bytes[8],
    ));
    serial::write_fmt(format_args!("WOLFOS_ACPI_OSC_SSDTS walked={ssdt_count}\n"));
    committed.1 = bridges.iter().flatten().all(|bridge| bridge.range.is_some());
    for (slot, bridge) in committed.0.iter_mut().zip(bridges.iter().flatten()) {
        slot.range = bridge.range;
        slot.apertures = bridge.apertures;
        report_apertures(bridge);
        let (segment, (first, last), osc) = match bridge.usable {
            Ok(usable) => usable,
            Err(refusal) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_OSC bridge={:?} refused={refusal:?} native_hotplug=0 committed=0\n",
                    bridge.path,
                ));
                continue;
            }
        };
        report_osc_names(bridge);
        let (query, commit) = osc_handshake_with_names(osc, bridge.osc_wide, &mut |_| None, &bridge.osc_names, segment, (first, last));
        let query = match query {
            Ok(answer) => answer,
            Err(error) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_OSC bridge={:?} seg={segment} buses={first}-{last} query=1 error={error:?} native_hotplug=0 committed=0\n",
                    bridge.path,
                ));
                continue;
            }
        };
        serial::write_fmt(format_args!(
            "WOLFOS_ACPI_OSC bridge={:?} seg={segment} buses={first}-{last} query=1 support={OSC_SUPPORT:#x} requested={OSC_REQUESTED:#x} status={:#x} granted={:#x} native_hotplug={}",
            bridge.path,
            query.status,
            query.granted,
            u8::from(query.native_hotplug()),
        ));
        match commit {
            None => serial::write_line(" committed=0"),
            Some((Ok(answer), proof)) => {
                serial::write_fmt(format_args!(
                    " commit_status={:#x} commit_granted={:#x} committed={}\n",
                    answer.status,
                    answer.granted,
                    u8::from(proof.is_some()),
                ));
                slot.committed = proof;
            }
            Some((Err(error), _)) => {
                serial::write_fmt(format_args!(" commit_error={error:?} committed=0\n"));
            }
        }
    }
    committed
}

/// Most per-function isolation lines printed; the summary counts them all.
const MAX_ISOLATION_LINES: u32 = 24;

/// Preserve the existing segment-zero serial contract, and use a full
/// segment/BDF and separate marker for the new inventory.
fn write_isolation_entry(
    location: crate::driver_security::PciLocation,
    entry: &crate::driver_security::isolation_map::FunctionIsolation,
) {
    use crate::driver_security::PciLocation;
    use crate::driver_security::isolation_map::group_of;
    struct Bdf(PciLocation);
    impl core::fmt::Display for Bdf {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            let loc = self.0;
            if loc.segment != 0 {
                write!(f, "{:04x}:", loc.segment)?;
            }
            write!(f, "{:02x}:{:02x}.{}", loc.bus, loc.device, loc.function)
        }
    }
    let (complete, members) = group_of(entry.claim);
    let mut digits = [b'0'; 6];
    for (digit, flag) in digits.iter_mut().zip(entry.evidence.flags()) {
        if flag {
            *digit = b'1';
        }
    }
    let marker = if location.segment == 0 { "WOLFOS_DMA_ISOLATION" } else { "WOLFOS_DMA_SEGMENT_ISOLATION" };
    serial::write_fmt(format_args!(
        "{marker} bdf={} claim={} unit={:#x} group_complete={} members={} unit_verified={} translating={} ir={} evidence={} first_missing={} permits=0\n",
        Bdf(location),
        entry.claim.name(),
        entry.claim.register_base().unwrap_or(0),
        u8::from(complete),
        members,
        u8::from(entry.unit_verified),
        u8::from(entry.translating),
        u8::from(entry.interrupts_remapped),
        core::str::from_utf8(&digits).unwrap_or("??????"),
        entry.evidence.first_missing().unwrap_or("none"),
    ));
}

/// Report boot-time firmware claims and live unit state for conventional
/// functions. Segment zero retains its legacy scan; the approved ECAM
/// inventory streams nonzero functions after the IOMMU detection pass.
/// No device register is written and no table owned by firmware is read.
fn report_isolation_map(
    hhdm: u64,
    memmap: &[&Entry],
    detection: &crate::iommu_backend::IommuDetection,
    dmar_physical: Option<u64>,
    ivrs_physical: Option<u64>,
    approved_mcfg: Option<&McfgSummary>,
) -> bool {
    use crate::driver_security::PciLocation;
    use crate::driver_security::isolation_map::{SegmentTally, Tally, classify, live_for_claim, resolve_claim};
    let backend = detection.backend();
    let physical = match backend {
        FirmwareIommuBackend::IntelVtd => dmar_physical,
        FirmwareIommuBackend::AmdVi => ivrs_physical,
        _ => None,
    };
    // SAFETY: the same validation as the discovery walk: memory-map
    // region, bounds, mapped address, checksum and exact length.
    let table = physical.and_then(|physical| unsafe { load_sdt(physical, hhdm, memmap) }.ok());
    if physical.is_some() && table.is_none() {
        serial::write_line("WOLFOS_DMA_ISOLATION_MAP_ERROR table_reload dma=0");
    }
    let evaluate = |location: PciLocation| {
        let claim = resolve_claim(backend, table.as_ref(), location);
        classify(location, claim, live_for_claim(detection, location, claim))
    };
    // ADR-0327: the same walk measures each function's own readiness
    // through a read-only reader; nothing it reads feeds a permit.
    let config = crate::driver_security::kernel_pci_config::KernelPciConfig::with_optional_ecam(hhdm, memmap, approved_mcfg);
    let mut readiness = Readiness::default();
    let mut tally = Tally::default();
    crate::pci::for_each_function(|address| {
        let location = PciLocation { segment: 0, bus: address.bus, device: address.device, function: address.function };
        let entry = evaluate(location);
        tally.record(&entry);
        if tally.functions <= MAX_ISOLATION_LINES {
            write_isolation_entry(location, &entry);
        }
        readiness.measure(&config, backend, table.as_ref(), location, entry.claim);
    });
    serial::write_fmt(format_args!(
        "WOLFOS_DMA_ISOLATION_MAP backend={} functions={} named={} catch_all={} unclaimed={} refused={} group_complete={} unit_unverified={} translating={} ir={} attached={} permits={} dma=0\n",
        backend.name(),
        tally.functions,
        tally.named,
        tally.catch_all,
        tally.unclaimed,
        tally.refused,
        tally.group_complete,
        tally.unit_unverified,
        tally.translating,
        tally.interrupts_remapped,
        tally.domain_attached,
        tally.permits,
    ));
    // No table is the kernel's at boot: a permissive result is an
    // invariant violation, not just diagnostic output.
    if tally.permits != 0 {
        serial::write_line("WOLFOS_DMA_ISOLATION_ERROR permits_dma_at_boot");
        return false;
    }

    let Some(mcfg) = approved_mcfg else {
        serial::write_fmt(format_args!(
            "WOLFOS_DMA_SEGMENT_ISOLATION_MAP backend={} status=unavailable inventory_status=unavailable scope=conventional observed=0 classified=0 omitted=0 permits=0 dma=0\n",
            backend.name(),
        ));
        return readiness.report(&config, tally.functions);
    };
    // Bound firmware group-resolution work independently from the ECAM
    // probe limit. Streaming avoids a large persistent BDF array.
    const MAX_SEGMENT_CLASSIFIED: usize = 512;
    let mut map = SegmentTally::default();
    let Ok(inventory) = crate::driver_security::kernel_pci_config::report_nonzero_segments(
        hhdm, memmap, mcfg, |location| {
            if let Some(entry) = map.record(MAX_SEGMENT_CLASSIFIED, || evaluate(location)) {
                if map.classified.functions <= MAX_ISOLATION_LINES {
                    write_isolation_entry(location, &entry);
                }
                readiness.measure(&config, backend, table.as_ref(), location, entry.claim);
            }
        },
    ) else {
        return false;
    };
    if map.observed != inventory.stats.functions
        || map.classified.functions as usize + map.omitted != map.observed
    {
        serial::write_line("WOLFOS_DMA_SEGMENT_ISOLATION_ERROR inconsistent_inventory");
        return false;
    }
    let status = map.status(inventory.status);
    let total_functions = tally.functions.saturating_add(map.classified.functions);
    let tally = map.classified;
    serial::write_fmt(format_args!(
        "WOLFOS_DMA_SEGMENT_ISOLATION_MAP backend={} status={status} inventory_status={} scope=conventional regions={} completed={} observed={} classified={} omitted={} named={} catch_all={} unclaimed={} refused={} group_complete={} unit_unverified={} translating={} ir={} attached={} permits={} dma=0\n",
        backend.name(), inventory.status, inventory.regions, inventory.stats.regions_completed,
        map.observed, tally.functions, map.omitted,
        tally.named, tally.catch_all, tally.unclaimed, tally.refused, tally.group_complete,
        tally.unit_unverified, tally.translating, tally.interrupts_remapped, tally.domain_attached, tally.permits,
    ));
    if tally.permits != 0 {
        serial::write_line("WOLFOS_DMA_SEGMENT_ISOLATION_ERROR permits_dma_at_boot");
        return false;
    }
    readiness.report(&config, total_functions)
}

/// Most complete-group lines one boot prints; the summary counts all.
const MAX_GROUP_READINESS_LINES: u32 = 16;

/// The boot DMA readiness pass (ADR-0327), fed by the isolation map's
/// own walk so every function it classifies is measured exactly once.
#[derive(Default)]
struct Readiness {
    tally: crate::driver_security::ReadinessTally,
    /// A firmware group the claim called complete failed to resolve on
    /// the second lookup: the tables disagree with themselves.
    unresolved: bool,
}

impl Readiness {
    fn measure(
        &mut self,
        config: &crate::driver_security::kernel_pci_config::KernelPciConfig<'_>,
        backend: FirmwareIommuBackend,
        table: Option<&Sdt<'_>>,
        location: crate::driver_security::PciLocation,
        claim: crate::driver_security::isolation_map::Claim,
    ) {
        use crate::acpi_tables::{dmar_isolation_group, dmar_units, ivrs_hardware_blocks, ivrs_isolation_group};
        use crate::driver_security::{FirmwareGroupRef, audit_led_group, isolation_map::group_of};
        self.tally.record_function(config, location);
        let (complete, _) = group_of(claim);
        let Some(table) = table.filter(|_| complete) else {
            return;
        };
        let crate::driver_security::PciLocation { segment, bus, device, function } = location;
        let group = match backend {
            FirmwareIommuBackend::IntelVtd => match dmar_units(table)
                .and_then(|units| dmar_isolation_group(units, segment, bus, device, function))
            {
                Ok(Some(group)) => audit_led_group(config, FirmwareGroupRef::Dmar(&group), location),
                _ => {
                    self.unresolved = true;
                    return;
                }
            },
            FirmwareIommuBackend::AmdVi => {
                let requester = (u16::from(bus) << 8) | (u16::from(device) << 3) | u16::from(function);
                match ivrs_hardware_blocks(table)
                    .and_then(|blocks| ivrs_isolation_group(blocks, segment, requester))
                {
                    Ok(Some(group)) => audit_led_group(config, FirmwareGroupRef::Ivrs(&group), location),
                    _ => {
                        self.unresolved = true;
                        return;
                    }
                }
            }
            _ => None,
        };
        let Some(group) = group else {
            return;
        };
        self.tally.record_group(&group);
        if self.tally.groups_complete <= MAX_GROUP_READINESS_LINES {
            serial::write_fmt(format_args!(
                "WOLFOS_DMA_GROUP_READINESS segment={} unit={:#x} lead={:02x}:{:02x}.{} members={} hardware={} reason={} dma=0\n",
                group.segment,
                group.register_base,
                group.lead.bus,
                group.lead.device,
                group.lead.function,
                group.members,
                if group.refusal.is_none() { "isolating" } else { "refused" },
                group.refusal.unwrap_or("none"),
            ));
        }
    }

    /// Print the summary. `false` stops the boot: an ECAM mapping that
    /// did not come down, tables that disagree with themselves, or a
    /// count that does not match the isolation map's own.
    fn report(&self, config: &crate::driver_security::kernel_pci_config::KernelPciConfig<'_>, functions: u32) -> bool {
        let tally = &self.tally;
        if config.rolled_back() {
            serial::write_line("WOLFOS_DMA_READINESS_ERROR rollback dma=0");
            return false;
        }
        if self.unresolved {
            serial::write_line("WOLFOS_DMA_READINESS_ERROR group_unresolved dma=0");
            return false;
        }
        if !tally.consistent() || tally.functions != functions {
            serial::write_line("WOLFOS_DMA_READINESS_ERROR inconsistent dma=0");
            return false;
        }
        serial::write_fmt(format_args!(
            "WOLFOS_DMA_READINESS functions={} quiesced={} bus_master={} interrupts_unmasked={} pending={} unreadable={} phantom={} aliases_unreadable={} groups_complete={} groups_isolating={} groups_refused={} dma=0\n",
            tally.functions,
            tally.quiesced,
            tally.bus_master,
            tally.interrupts_unmasked,
            tally.pending,
            tally.unreadable,
            tally.phantom,
            tally.aliases_unreadable,
            tally.groups_complete,
            tally.groups_isolating,
            tally.groups_refused,
        ));
        true
    }
}
