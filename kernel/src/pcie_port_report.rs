//! Boot report of every PCI-to-PCI bridge's PCI Express role and ACS
//! state, read through the read-only ECAM window (ADR-0130).
//!
//! Read-only: the bus scan uses legacy mechanism #1 for the ID, header
//! and bus-number dwords, and each bridge's 4 KiB space is read through
//! `ecam_window::with_function`. Nothing enables ACS or writes any
//! register; a port whose controls are off is reported as such, which
//! is exactly what the group audit (ADR-0129) would refuse.

use limine::memmap::Entry;

use crate::acpi_tables::McfgSummary;
use crate::driver_security::pcie_acs::{ACS_REQUIRED, acs_state, pcie_role};
use crate::ecam_window::{self, EcamError};
use crate::pci::{self, PciAddress};
use crate::serial;

const CONFIG_ID: u8 = 0x00;
const CONFIG_HEADER: u8 = 0x0c;
const CONFIG_BRIDGE_BUSES: u8 = 0x18;
const HEADER_TYPE_PCI_BRIDGE: u32 = 1;
const MAX_REPORTED_PORTS: usize = 16;

fn present(id: u32) -> bool {
    id & 0xffff != 0xffff
}

/// Report every bridge on segment 0. Returns false only when an ECAM
/// mapping could not be rolled back, which must stop the boot.
pub fn report(hhdm: u64, memmap: &[&Entry], mcfg: &McfgSummary) -> bool {
    let mut bridges = 0usize;
    let mut reported = 0usize;
    for bus in 0..=u8::MAX {
        for device in 0..32u8 {
            let function0 = PciAddress { bus, device, function: 0 };
            if !present(pci::legacy_read_u32(function0, CONFIG_ID)) {
                continue;
            }
            let multi = pci::legacy_read_u32(function0, CONFIG_HEADER) >> 16 & 0x80 != 0;
            for function in 0..if multi { 8 } else { 1 } {
                let address = PciAddress { bus, device, function };
                if function != 0 && !present(pci::legacy_read_u32(address, CONFIG_ID)) {
                    continue;
                }
                let header = pci::legacy_read_u32(address, CONFIG_HEADER) >> 16 & 0x7f;
                if header != HEADER_TYPE_PCI_BRIDGE {
                    continue;
                }
                bridges += 1;
                if reported == MAX_REPORTED_PORTS {
                    continue;
                }
                reported += 1;
                if !report_port(hhdm, memmap, mcfg, address) {
                    return false;
                }
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCIE_PORTS bridges={bridges} reported={reported} acs_written=0\n"
    ));
    true
}

fn report_port(hhdm: u64, memmap: &[&Entry], mcfg: &McfgSummary, address: PciAddress) -> bool {
    let PciAddress { bus, device, function } = address;
    let buses = pci::legacy_read_u32(address, CONFIG_BRIDGE_BUSES);
    let (secondary, subordinate) = ((buses >> 8) & 0xff, (buses >> 16) & 0xff);
    let read = ecam_window::with_function(hhdm, memmap, mcfg, 0, bus, device, function, |port| {
        (pcie_role(port), acs_state(port))
    });
    match read {
        Ok((Ok(role), Ok(acs))) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PORT bdf={bus:02x}:{device:02x}.{function} buses={secondary}-{subordinate} role={role:?} acs_cap={:#06x} acs_ctrl={:#06x} missing={:#06x} readonly=1\n",
            acs.capability, acs.control, acs.missing(ACS_REQUIRED),
        )),
        Ok((Ok(role), Err(refusal))) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PORT bdf={bus:02x}:{device:02x}.{function} buses={secondary}-{subordinate} role={role:?} acs={refusal:?} readonly=1\n"
        )),
        Ok((Err(refusal), _)) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PORT bdf={bus:02x}:{device:02x}.{function} buses={secondary}-{subordinate} role={refusal:?} readonly=1\n"
        )),
        Err(EcamError::Rollback) => {
            serial::write_line("WOLFOS_PCIE_PORT_ERROR mapping_rollback");
            return false;
        }
        Err(error) => serial::write_fmt(format_args!(
            "WOLFOS_PCIE_PORT bdf={bus:02x}:{device:02x}.{function} buses={secondary}-{subordinate} ecam_refused={error:?} readonly=1\n"
        )),
    }
    true
}
