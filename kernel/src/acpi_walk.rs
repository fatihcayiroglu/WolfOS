//! Read-only firmware ACPI table traversal at kernel boot.
//! Limine's HHDM provides the physical-to-virtual mapping. Firmware regions
//! must be backed by mapped ACPI RAM and cannot be freed by WolfOS PMM.
//! No ACPI AML execution, device writes or interrupt configuration.

use core::ptr;
use limine::memmap::{Entry, MEMMAP_ACPI_RECLAIMABLE, MEMMAP_ACPI_NVS, MEMMAP_MAPPED_RESERVED};
use x86_64::VirtAddr;

use crate::acpi_layout::RsdpInfo;
use crate::acpi_tables::{
    dmar_units, ivrs_hardware_blocks, parse_dmar, parse_ivrs, parse_madt, parse_sdt, sdt_length,
    RootTable, Sdt, SDT_HEADER_LEN,
};
#[cfg(feature = "qemu-iommu-smoke")]
use crate::iommu_backend::PciFunction;
use crate::serial;

const MAX_ROOT_ENTRIES: usize = 256;
const MAX_IOMMU_UNIT_REPORTS: usize = 16;
const MAX_IOMMU_SCOPE_REPORTS_PER_UNIT: usize = 16;

fn allowed_firmware_region(physical: u64, length: usize, memmap: &[&Entry]) -> bool {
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
    if (want_xsdt && root_sdt.signature != *b"XSDT")
        || (!want_xsdt && root_sdt.signature != *b"RSDT")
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
    let mut found_dmar = false;
    let mut found_ivrs = false;
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_iommu_probe_done = false;
    #[cfg(feature = "qemu-amdvi-smoke")]
    let mut qemu_amdvi_probe_done = false;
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
        match &table.signature {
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
            }
            b"DMAR" => {
                if found_dmar {
                    serial::write_line("WOLFOS_ACPI_DMAR_ERROR duplicate DMAR");
                    return false;
                }
                found_dmar = true;
                let summary = match parse_dmar(&table) {
                    Ok(summary) => summary,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_DMAR_ERROR {error:?}\n"));
                        return false;
                    }
                };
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
                    #[cfg(feature = "qemu-iommu-smoke")]
                    if unit_index == 0 {
                        let address = qemu_test_device;
                        let mut device_in_scope = false;
                        for scope in unit.scopes() {
                            let Ok(scope) = scope else {
                                serial::write_line("WOLFOS_QEMU_IOMMU_FAIL invalid_scope");
                                return false;
                            };
                            if scope.scope_type == 1
                                && scope.start_bus == address.bus
                                && scope.path_length == 1
                                && scope.path[0].device == address.device
                                && scope.path[0].function == address.function
                            {
                                device_in_scope = true;
                                break;
                            }
                        }
                        if !device_in_scope {
                            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL test_device_not_in_unit_scope");
                            return false;
                        }
                        let device = PciFunction {
                            segment: unit.segment,
                            bus: address.bus,
                            device: address.device,
                            function: address.function,
                        };
                        if !crate::iommu_qemu_smoke::verify(
                            hhdm,
                            memmap,
                            unit.register_base,
                            summary.host_address_width.saturating_add(1),
                            unit.segment,
                            device,
                        ) {
                            return false;
                        }
                        qemu_iommu_probe_done = true;
                    }
                    if unit_index < MAX_IOMMU_UNIT_REPORTS {
                        serial::write_fmt(format_args!(
                            "WOLFOS_ACPI_DMAR_UNIT index={} segment={} base={:#x} include_all={} scopes={} iommu_enabled=0 dma=0\n",
                            unit_index,
                            unit.segment,
                            unit.register_base,
                            u8::from(unit.include_all_pci_devices),
                            scopes
                        ));
                    }
                }
                #[cfg(feature = "qemu-iommu-smoke")]
                if !qemu_iommu_probe_done {
                    serial::write_line("WOLFOS_QEMU_IOMMU_FAIL no_usable_dmar_unit");
                    return false;
                }
            }
            b"IVRS" => {
                if found_ivrs {
                    serial::write_line("WOLFOS_ACPI_IVRS_ERROR duplicate IVRS");
                    return false;
                }
                found_ivrs = true;
                let summary = match parse_ivrs(&table) {
                    Ok(summary) => summary,
                    Err(error) => {
                        serial::write_fmt(format_args!("WOLFOS_ACPI_IVRS_ERROR {error:?}\n"));
                        return false;
                    }
                };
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
                for (unit_index, unit) in units.enumerate() {
                    let unit = match unit {
                        Ok(unit) => unit,
                        Err(error) => {
                            serial::write_fmt(format_args!("WOLFOS_ACPI_IVRS_ERROR {error:?}\n"));
                            return false;
                        }
                    };
                    if unit_index < MAX_IOMMU_UNIT_REPORTS {
                        serial::write_fmt(format_args!(
                            "WOLFOS_ACPI_IVRS_UNIT index={} kind={:#x} flags={:#x} segment={} device_id={:#x} capability_offset={:#x} base={:#x} iommu_enabled=0 dma=0\n",
                            unit_index,
                            unit.kind,
                            unit.flags,
                            unit.segment,
                            unit.device_id,
                            unit.capability_offset,
                            unit.register_base
                        ));
                    }
                    #[cfg(feature = "qemu-amdvi-smoke")]
                    if !qemu_amdvi_probe_done {
                        let device_id = (u16::from(qemu_test_device.bus) << 8)
                            | (u16::from(qemu_test_device.device) << 3)
                            | u16::from(qemu_test_device.function);
                        let contains_device = match unit.contains_device(device_id) {
                            Ok(contains_device) => contains_device,
                            Err(error) => {
                                serial::write_fmt(format_args!(
                                    "WOLFOS_QEMU_AMDVI_FAIL invalid_ivrs_scope={error:?}\n"
                                ));
                                return false;
                            }
                        };
                        if unit.segment != 0 || !contains_device {
                            continue;
                        }
                        if !crate::amdvi_qemu_smoke::verify(
                            hhdm,
                            memmap,
                            unit.register_base,
                            unit.segment,
                            unit.device_id,
                            qemu_test_device,
                        ) {
                            return false;
                        }
                        qemu_amdvi_probe_done = true;
                    }
                }
            }
            _ => {}
        }
    }
    if !found_dmar && !found_ivrs {
        serial::write_line("WOLFOS_ACPI_IOMMU_INFO no DMAR/IVRS table; DMA isolation unavailable");
    }
    #[cfg(feature = "qemu-iommu-smoke")]
    if !found_dmar {
        serial::write_line("WOLFOS_QEMU_IOMMU_FAIL no_dmar_table");
        return false;
    }
    #[cfg(feature = "qemu-amdvi-smoke")]
    if !found_ivrs || !qemu_amdvi_probe_done {
        serial::write_line("WOLFOS_QEMU_AMDVI_FAIL no_scoped_usable_ivrs_unit");
        return false;
    }
    if !found_madt {
        serial::write_line("WOLFOS_ACPI_MADT_ERROR no APIC table");
    }
    found_madt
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
