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
    RootTable, Sdt, MAX_ROOT_ENTRIES, SDT_HEADER_LEN,
};
#[cfg(feature = "qemu-iommu-smoke")]
use crate::iommu_backend::PciFunction;
use crate::iommu_backend::FirmwareIommuBackend;
use crate::serial;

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
    let mut dmar_unit_count = None;
    let mut ivrs_unit_count = None;
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_vtd_unit = None;
    #[cfg(feature = "qemu-amdvi-smoke")]
    let mut qemu_amdvi_unit = None;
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
                        qemu_vtd_unit = Some((
                            unit.register_base,
                            summary.host_address_width.saturating_add(1),
                            device,
                        ));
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
                    {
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
                        let candidate = (unit.register_base, unit.segment, unit.device_id);
                        if qemu_amdvi_unit.is_some_and(|previous| previous != candidate) {
                            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL ambiguous_ivrs_scope");
                            return false;
                        }
                        qemu_amdvi_unit = Some(candidate);
                    }
                }
            }
            _ => {}
        }
    }
    if dmar_unit_count.is_none() && ivrs_unit_count.is_none() {
        serial::write_line("WOLFOS_ACPI_IOMMU_INFO no DMAR/IVRS table; DMA isolation unavailable");
    }
    if !found_madt {
        serial::write_line("WOLFOS_ACPI_MADT_ERROR no APIC table");
        return false;
    }
    let backend = FirmwareIommuBackend::from_acpi(dmar_unit_count, ivrs_unit_count);
    serial::write_fmt(format_args!(
        "WOLFOS_IOMMU_BACKEND selection={} iommu_enabled=0 dma=0\n",
        backend.name(),
    ));
    // Probe only after the complete firmware directory has been validated.
    // Conflicting tables must not cause whichever entry came first to run.
    #[cfg(feature = "qemu-iommu-smoke")]
    {
        let (FirmwareIommuBackend::IntelVtd, Some((base, width, device))) =
            (backend, qemu_vtd_unit)
        else {
            serial::write_line("WOLFOS_QEMU_IOMMU_FAIL no_unambiguous_scoped_dmar_unit");
            return false;
        };
        if !crate::iommu_qemu_smoke::verify(hhdm, memmap, base, width, device.segment, device) {
            return false;
        }
    }
    #[cfg(feature = "qemu-amdvi-smoke")]
    {
        let (FirmwareIommuBackend::AmdVi, Some((base, segment, device_id))) =
            (backend, qemu_amdvi_unit)
        else {
            serial::write_line("WOLFOS_QEMU_AMDVI_FAIL no_unambiguous_scoped_ivrs_unit");
            return false;
        };
        if !crate::amdvi_qemu_smoke::verify(hhdm, memmap, base, segment, device_id, qemu_test_device) {
            return false;
        }
    }
    true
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
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell"))]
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
    if root_sdt.signature != if want_xsdt { *b"XSDT" } else { *b"RSDT" } {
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
        if table.signature == *b"FACP" {
            if fadt.is_some() {
                return Err("duplicate_fadt");
            }
            fadt = Some(match parse_fadt(table.bytes) {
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
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell"))]
#[derive(Clone, Copy, Debug)]
pub struct PowerPlan {
    pub fadt: crate::acpi_power::Fadt,
    /// `\_S5` sleep types, if the DSDT has a usable one.
    pub s5: Option<crate::acpi_power::SleepTypes>,
}

/// Read the FADT and `\_S5`, printing WOLFOS_ACPI_FADT_OK and
/// WOLFOS_ACPI_S5_OK (or why `\_S5` is missing). Fails only without a FADT.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell"))]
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
        Ok(dsdt) => match find_s5(dsdt.bytes) {
            Ok(types) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_ACPI_S5_OK dsdt_bytes={} slp_typ_a={} slp_typ_b={}\n",
                    dsdt.bytes.len(),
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

/// Enter ACPI S5 (soft off) the way the FADT and DSDT describe: hand ACPI
/// to the OS if firmware still owns it, then write SLP_TYP and SLP_EN to
/// PM1a (and PM1b). Returns only if something stops it, with the reason; a
/// working machine powers off.
#[cfg(any(feature = "acpi-poweroff-smoke", feature = "serial-shell"))]
pub fn enter_s5(plan: &PowerPlan) -> &'static str {
    use crate::acpi_power::{needs_acpi_enable, sleep_command, SCI_EN, SLP_EN};
    use x86_64::instructions::port::Port;

    let fadt = &plan.fadt;
    let Some(types) = plan.s5 else {
        return "s5";
    };
    let mut pm1a = Port::<u16>::new(fadt.pm1a_cnt);
    let mut pm1b = fadt.pm1b_cnt.map(Port::<u16>::new);
    // SAFETY: the FADT names these ports as the PM1 control blocks; they
    // are only read here.
    let before = unsafe { pm1a.read() };
    let mut enabled_by_os = 0;
    if needs_acpi_enable(fadt, before) {
        // SAFETY: the FADT names SMI_CMD and the value that asks firmware
        // to hand ACPI over; this is the documented sequence.
        unsafe { Port::<u8>::new(fadt.smi_cmd as u16).write(fadt.acpi_enable) };
        enabled_by_os = 1;
        let mut tries = 0u32;
        // SAFETY: read-only polling of PM1a control.
        while unsafe { pm1a.read() } & SCI_EN == 0 {
            tries += 1;
            if tries > 3_000_000 {
                return "sci_en_timeout";
            }
            core::hint::spin_loop();
        }
    }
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
#[cfg(any(feature = "acpi-reset-smoke", feature = "serial-shell"))]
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
