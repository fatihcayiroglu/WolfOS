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
    ecam_mmio_conflict, HpetBlocks, McfgSummary, MadtSummary, OwnedWindows, RootTable, Sdt, Tpm2Discovery, Tpm2Interface, MAX_ROOT_ENTRIES, SDT_HEADER_LEN,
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
    // ADR-0176: the IVHD special devices (I/O APICs and HPETs) of every
    // block, or `None` inside once any block's list was refused.
    let mut ivrs_specials: Option<Option<IvrsSpecialDevices>> = None;
    let cpu_physical_width = iommu_detect::cpu_physical_address_width();
    let mut tpm2 = Tpm2Discovery::Absent;
    let mut hpet = HpetBlocks::new();
    // ADR-0191: every FACP seen; more than one is reported, never chosen.
    let mut fadt_tables = 0_usize;
    let mut fadt = None;
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_vtd_unit = None;
    #[cfg(feature = "qemu-iommu-smoke")]
    let mut qemu_vtd_ioapics = None;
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
        match &table.signature() {
            b"TPM2" => tpm2.observe(&table),
            b"HPET" => hpet.observe(&table),
            b"FACP" => {
                fadt_tables += 1;
                fadt = Some(parse_fadt(&table));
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
    if let Some(specials) = ivrs_specials {
        report_ioapic_sources(specials.as_ref(), madt.as_ref());
    }
    // Whether the TPM window is known not to alias any ECAM region: no
    // MCFG at all, or an ownership check that came back clear. Only the
    // feature-gated TPM probe reads it.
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
                    ))
            {
                return false;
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
    #[cfg(not(any(feature = "qemu-tpm-tis-smoke", feature = "qemu-tpm-crb-smoke")))]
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
