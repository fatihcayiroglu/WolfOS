//! Read-only discovery of legacy PCI configuration space on x86-64.
//! PCI configuration mechanism #1 (0xCF8/0xCFC) gives 256-byte headers.
//!
//! Not a PCIe ECAM driver or driver installer. Only early-boot (BSP) access
//! with interrupts disabled is supported; CF8/CFC are shared I/O ports.
//! Device configuration stays read-only except feature-gated QEMU-only tests:
//! the BAR-size smoke restores BARs/command, and the IOMMU smoke quiesces
//! QEMU's boot VGA/AHCI bus-master bits before a controlled EDU DMA test.
//! Never use these paths on physical devices.

use core::arch::asm;
use crate::{
    display_driver_policy::DisplayIdentity,
    driver_security::{DiscoveredDevice, DisplayIdentitySlots, PciIdentity},
    serial,
};
#[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
use crate::virtio_gpu_pci_caps;
#[cfg(feature = "qemu-virtio-gpu-bars-smoke")]
use crate::virtio_gpu_pci_bars;


const CONFIG_ADDRESS: u16 = 0xCF8;
const CONFIG_DATA: u16 = 0xCFC;
const MAX_LOGGED: usize = 20;
/// Bounded selection-grade identities retained from PCI discovery. Every
/// display-class function is counted; functions beyond this bound are
/// counted but not retained, and selection reporting must fail closed on
/// the incomplete enumeration rather than guess.
pub const MAX_DISPLAY_IDENTITIES: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciAddress {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct PciSummary {
    pub devices: usize,
    pub displays: usize,
    pub networks: usize,
    pub storage: usize,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub bus_master_enabled: usize,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub qemu_edu_count: usize,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub qemu_edu: Option<PciAddress>,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub qemu_stdvga_bdf: Option<PciAddress>,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub qemu_ahci_count: usize,
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    pub qemu_ahci_bdf: Option<PciAddress>,
    /// Read-only count of exact QEMU PCI Standard VGA 1234:1111 functions.
    pub qemu_stdvga: usize,
    /// Exact identities (vendor/device/subsystem/revision/class) of the
    /// first [`MAX_DISPLAY_IDENTITIES`] display-class functions, for
    /// trusted-driver selection. Overflow functions are counted by the
    /// slot store but not retained. Read-only discovery data only.
    pub display_identities: DisplayIdentitySlots<MAX_DISPLAY_IDENTITIES>,
    #[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
    pub virtio_gpu_caps_verified: usize,
    #[cfg(feature = "qemu-virtio-gpu-bar-size-smoke")]
    pub virtio_gpu_bar_size_verified: usize,
    /// The measured common BAR, handed to the stages that map it.
    #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
    pub common_window: Option<QemuBarWindow>,
    #[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
    pub notify_window: Option<QemuNotifyWindow>,
    #[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
    pub device_window: Option<QemuDeviceWindow>,
    /// Count of exact QEMU QXL 1b36:0100 functions (ROM BAR stage).
    #[cfg(feature = "qemu-qxl-rom-smoke")]
    pub qemu_qxl_count: usize,
    #[cfg(feature = "qemu-qxl-rom-smoke")]
    pub qxl_rom_window: Option<QemuQxlRomWindow>,
}

/// Read an aligned u32 from a function's first 256 PCI config bytes.
/// SAFETY: Only for the boot processor with interrupts disabled. It writes
/// the *address selection port*, not any PCI device configuration register.
fn read_u32(bus: u8, slot: u8, function: u8, offset: u8) -> u32 {
    let address = 0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | (u32::from(offset) & 0xfc);
    let response: u32;
    unsafe {
        asm!("out dx, eax",
            in("dx") CONFIG_ADDRESS, in("eax") address,
            options(nomem, nostack, preserves_flags));
        asm!("in eax, dx",
            in("dx") CONFIG_DATA, out("eax") response,
            options(nomem, nostack, preserves_flags));
    }
    response
}

/// Legacy mechanism #1 read of an aligned dword in the first 256 bytes,
/// used to cross-check an ECAM read of the same function (ADR-0128).
/// Same constraints as [`read_u32`]: BSP only, interrupts disabled.
pub(crate) fn legacy_read_u32(address: PciAddress, offset: u8) -> u32 {
    read_u32(address.bus, address.device, address.function, offset)
}

/// QEMU-only interrupt proofs: the single function on bus 0 whose first
/// configuration dword is `identity` (device << 16 | vendor). None if absent
/// or if more than one is present.
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "vtd-ir-smoke"))]
pub(crate) fn qemu_single_function_on_bus0(identity: u32) -> Option<PciAddress> {
    let mut found = None;
    for device in 0..32u8 {
        for function in 0..8u8 {
            if read_u32(0, device, function, 0x00) == identity {
                if found.is_some() {
                    return None;
                }
                found = Some(PciAddress { bus: 0, device, function });
            }
        }
    }
    found
}

/// QEMU-only driver proofs: the single function on bus 0 whose class,
/// subclass and programming interface are `class` (as the top 24 bits of
/// configuration dword 0x08). None if absent or if more than one matches.
#[cfg(any(feature = "nvme-driver-smoke", feature = "nvme-msix-ap-smoke", feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke", all(vtd_driver_proof, not(protected_desktop)), amdvi_driver_proof, feature = "xhci-smoke", feature = "virtio-net-smoke", feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke", feature = "nvme-fault-smoke"))]
pub(crate) fn qemu_single_class_on_bus0(class: u32) -> Option<PciAddress> {
    let mut found = None;
    for device in 0..32u8 {
        for function in 0..8u8 {
            if read_u32(0, device, function, 0x00) == u32::MAX {
                continue;
            }
            if read_u32(0, device, function, 0x08) >> 8 == class {
                if found.is_some() {
                    return None;
                }
                found = Some(PciAddress { bus: 0, device, function });
            }
        }
    }
    found
}

/// Clear bus mastering on every bus-0 function except `keep`. Returns how
/// many had it on. Bridges would put functions out of reach of this scan,
/// so one is refused rather than skipped.
#[cfg(all(any(vtd_driver_proof, amdvi_driver_proof), not(protected_desktop)))]
pub(crate) fn qemu_quiesce_other_bus_masters(keep: PciAddress) -> Result<usize, &'static str> {
    quiesce_bus_masters(Some(keep))
}

/// Every present bus-0 function, function 0 of each device first.
#[cfg(protected_desktop)]
pub(crate) fn for_each_on_bus0(mut each: impl FnMut(PciAddress, u32, u32)) {
    for device in 0..32u8 {
        let first = PciAddress { bus: 0, device, function: 0 };
        if config_read_u32(first, 0x00) == u32::MAX {
            continue;
        }
        let multi = config_read_u32(first, 0x0c) >> 16 & 0x80 != 0;
        for function in 0..if multi { 8u8 } else { 1 } {
            let address = PciAddress { bus: 0, device, function };
            let identity = config_read_u32(address, 0x00);
            if identity != u32::MAX {
                each(address, identity, config_read_u32(address, 0x08) >> 8);
            }
        }
    }
}

/// Clear one function's Bus Master Enable and read it back; whether it was
/// on (ADR-0608).
#[cfg(protected_desktop)]
pub(crate) fn stop_bus_master(address: PciAddress) -> Result<bool, &'static str> {
    const BUS_MASTER: u16 = 1 << 2;
    let command = config_read_u32(address, 0x04) as u16;
    let on = command & BUS_MASTER != 0;
    if on {
        crate::qemu_pci_write::config_write_u16(address, 0x04, command & !BUS_MASTER);
    }
    if config_read_u32(address, 0x04) as u16 & BUS_MASTER != 0 {
        return Err("bus_master_stuck_on");
    }
    Ok(on)
}

/// Let a bridge forward the memory requests of the devices behind it
/// upstream, or stop it (its Bus Master Enable, as in `quiesce_bus0`), and
/// read it back (ADR-0608). No other bit of its Command register changes.
#[cfg(protected_desktop)]
pub(crate) fn bridge_forwarding(bridge: PciAddress, on: bool) -> Result<(), &'static str> {
    const BUS_MASTER: u16 = 1 << 2;
    if config_read_u32(bridge, 0x08) >> 16 != 0x06_04 {
        return Err("not_a_bridge");
    }
    let command = config_read_u32(bridge, 0x04) as u16;
    let wanted = if on { command | BUS_MASTER } else { command & !BUS_MASTER };
    crate::qemu_pci_write::config_write_u16(bridge, 0x04, wanted);
    if config_read_u32(bridge, 0x04) as u16 & BUS_MASTER != wanted & BUS_MASTER {
        return Err("bridge_forwarding_stuck");
    }
    Ok(())
}

/// Stop bus mastering on every bus-0 function that `stop` names (ADR-0607).
/// A PCI-to-PCI bridge's Bus Master Enable decides whether it forwards the
/// memory requests of the devices behind it upstream (PCI Express Base,
/// the Type 1 Command register): with it clear they end as Unsupported
/// Requests, so every device behind such a bridge is cut off too. Returns
/// how many had it on, and how many bridges it names now read it clear.
#[cfg(protected_desktop)]
pub(crate) fn quiesce_bus0(stop: impl Fn(PciAddress, u32) -> bool) -> Result<(usize, usize), &'static str> {
    const BUS_MASTER: u16 = 1 << 2;
    let (mut cleared, mut bridges, mut stuck) = (0, 0, false);
    for_each_on_bus0(|address, _, class| {
        if stuck || !stop(address, class) {
            return;
        }
        let command = config_read_u32(address, 0x04) as u16;
        if command & BUS_MASTER != 0 {
            crate::qemu_pci_write::config_write_u16(address, 0x04, command & !BUS_MASTER);
            cleared += 1;
        }
        if config_read_u32(address, 0x04) as u16 & BUS_MASTER != 0 {
            stuck = true;
            return;
        }
        bridges += usize::from(class >> 8 == 0x06_04);
    });
    if stuck { Err("bus_master_stuck_on") } else { Ok((cleared, bridges)) }
}

#[cfg(all(any(vtd_driver_proof, amdvi_driver_proof), not(protected_desktop)))]
fn quiesce_bus_masters(keep: Option<PciAddress>) -> Result<usize, &'static str> {
    const BUS_MASTER: u16 = 1 << 2;
    const BRIDGE_CLASS: u32 = 0x06_04;
    let mut cleared = 0;
    for device in 0..32u8 {
        let multi = config_read_u32(
            PciAddress {
                bus: 0,
                device,
                function: 0,
            },
            0x0c,
        ) >> 16
            & 0x80
            != 0;
        for function in 0..if multi { 8u8 } else { 1 } {
            let address = PciAddress {
                bus: 0,
                device,
                function,
            };
            if config_read_u32(address, 0x00) == u32::MAX {
                continue;
            }
            if config_read_u32(address, 0x08) >> 16 == BRIDGE_CLASS {
                return Err("pci_bridge_present");
            }
            if Some(address) == keep {
                continue;
            }
            let command = config_read_u32(address, 0x04) as u16;
            if command & BUS_MASTER != 0 {
                crate::qemu_pci_write::config_write_u16(address, 0x04, command & !BUS_MASTER);
                if config_read_u32(address, 0x04) as u16 & BUS_MASTER != 0 {
                    return Err("bus_master_stuck_on");
                }
                cleared += 1;
            }
        }
    }
    Ok(cleared)
}

/// QEMU-only MSI proof: the single EDU (1234:11e8) function on bus 0.
/// None if absent or if more than one is present.
#[cfg(any(feature = "edu-msi-smoke", feature = "vtd-ir-smoke"))]
pub(crate) fn qemu_edu_on_bus0() -> Option<PciAddress> {
    qemu_single_function_on_bus0(0x11e8_1234)
}

/// QEMU-only interrupt proofs: the function's whole legacy configuration
/// header.
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-driver-smoke", feature = "nvme-msix-ap-smoke", feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke", vtd_driver_proof, amdvi_driver_proof, feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-smoke", feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke", feature = "nvme-fault-smoke"))]
pub(crate) fn config_snapshot(address: PciAddress) -> [u8; 256] {
    let mut config = [0u8; 256];
    for offset in (0..256).step_by(4) {
        let value = read_u32(address.bus, address.device, address.function, offset as u8);
        config[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    config
}

/// QEMU-only interrupt proofs: read one aligned dword of configuration space.
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-driver-smoke", feature = "nvme-msix-ap-smoke", feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke", vtd_driver_proof, amdvi_driver_proof, feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-smoke", feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke", feature = "nvme-fault-smoke"))]
pub(crate) fn config_read_u32(address: PciAddress, offset: u8) -> u32 {
    read_u32(address.bus, address.device, address.function, offset)
}

/// QEMU-only interrupt proofs: the aligned 16-bit field at `offset`.
#[cfg(any(feature = "edu-msi-smoke", feature = "msix-affinity-smoke", feature = "nvme-msix-ap-smoke", feature = "vtd-ir-smoke", feature = "xhci-smoke", feature = "virtio-net-msix-smoke"))]
pub(crate) fn config_read_u16(address: PciAddress, offset: u8) -> u16 {
    (config_read_u32(address, offset & !3) >> (8 * u32::from(offset & 2))) as u16
}

#[cfg(any(wolfos_desktop, feature = "qemu-virtio-gpu-bar-size-smoke", feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke", feature = "qemu-qxl-rom-smoke", feature = "pcie-hotplug-smoke"))]
fn config_select(bus: u8,slot: u8,function: u8,offset: u8) -> u32 {
    0x8000_0000u32
        | ((bus as u32) << 16)
        | ((slot as u32) << 11)
        | ((function as u32) << 8)
        | (u32::from(offset) & 0xfc)
}

#[cfg(any(wolfos_desktop, feature = "qemu-virtio-gpu-bar-size-smoke", feature = "qemu-qxl-rom-smoke", feature = "pcie-hotplug-smoke"))]
fn write_config_u32(bus:u8,slot:u8,function:u8,offset:u8,value:u32) {
    // Dedicated QEMU-only BAR-size test. Never exported to regular PCI
    // discovery or enabled for physical hardware.
    let address=config_select(bus,slot,function,offset);
    unsafe {
        asm!("out dx, eax",in("dx") CONFIG_ADDRESS,in("eax") address,
            options(nomem,nostack,preserves_flags));
        asm!("out dx, eax",in("dx") CONFIG_DATA,in("eax") value,
            options(nomem,nostack,preserves_flags));
    }
}

/// Native slot service (ADR-0302): a 16-bit write to a port's Slot
/// Control or Slot Status in the first 256 bytes. Only word-aligned
/// offsets are written; the other half of the dword is never touched,
/// so Slot Status' write-one-to-clear bits are written only when they
/// are the target. Same constraints as [`read_u32`]: BSP only,
/// interrupts disabled.
/// Resource assignment for a hot-added function (ADR-0311), and what a
/// function had before it was reset (ADR-0470): a 32-bit
/// write of one BAR dword in the first 256 bytes. Same constraints as
/// [`read_u32`]: BSP only, interrupts disabled. Only dword-aligned BAR
/// offsets of a header type 0 function are written.
#[cfg(any(wolfos_desktop, feature = "pcie-hotplug-smoke"))]
pub(crate) fn legacy_write_bar(address: PciAddress, offset: u8, value: u32) {
    if !(0x10..=0x24).contains(&offset) || offset & 3 != 0 {
        return;
    }
    write_config_u32(address.bus, address.device, address.function, offset, value);
}

#[cfg(any(wolfos_desktop, feature = "pcie-hotplug-smoke"))]
pub(crate) fn legacy_write_u16(address: PciAddress, offset: u8, value: u16) {
    if offset & 1 != 0 {
        return;
    }
    let select = config_select(address.bus, address.device, address.function, offset);
    let data = CONFIG_DATA + u16::from(offset & 2);
    // SAFETY: legacy configuration mechanism #1 on the BSP at CPL0 with
    // interrupts disabled; the caller names a hot-plug port it owns.
    unsafe {
        asm!("out dx, eax", in("dx") CONFIG_ADDRESS, in("eax") select,
            options(nomem, nostack, preserves_flags));
        asm!("out dx, ax", in("dx") data, in("ax") value,
            options(nomem, nostack, preserves_flags));
    }
}

#[cfg(any(feature = "qemu-virtio-gpu-bar-size-smoke", feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke", feature = "qemu-qxl-rom-smoke"))]
fn write_command_u16(bus:u8,slot:u8,function:u8,value:u16) {
    // A 16-bit write to COMMAND only; the upper PCI STATUS half-word
    // includes W1C bits and MUST NEVER be written back from a u32 read.
    let address=config_select(bus,slot,function,0x04);
    unsafe {
        asm!("out dx, eax",in("dx") CONFIG_ADDRESS,in("eax") address,
            options(nomem,nostack,preserves_flags));
        asm!("out dx, ax",in("dx") CONFIG_DATA,in("ax") value,
            options(nomem,nostack,preserves_flags));
    }
}

#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QemuEduConfig {
    pub bar0: u64,
    pub command: u16,
}

#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
pub(crate) fn qemu_edu_config(address: PciAddress) -> Result<QemuEduConfig, &'static str> {
    let identity = read_u32(address.bus, address.device, address.function, 0x00);
    if identity as u16 != 0x1234 || (identity >> 16) as u16 != 0x11e8 {
        return Err("EDU identity changed");
    }
    let command = read_u32(address.bus, address.device, address.function, 0x04) as u16;
    if command & (1 << 2) != 0 {
        return Err("EDU bus mastering was already enabled");
    }
    let bar = read_u32(address.bus, address.device, address.function, 0x10);
    let bar0 = u64::from(bar & 0xffff_fff0);
    if bar & 1 != 0 || bar & 0x6 != 0 || bar0 == 0 || bar0 & 0x000f_ffff != 0 {
        return Err("EDU BAR0 is not an assigned 1-MiB memory BAR");
    }
    Ok(QemuEduConfig { bar0, command })
}

#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
pub(crate) fn qemu_edu_write_command(address: PciAddress, command: u16) -> bool {
    let identity = read_u32(address.bus, address.device, address.function, 0x00);
    if identity as u16 != 0x1234 || (identity >> 16) as u16 != 0x11e8 {
        return false;
    }
    write_command_u16(address.bus, address.device, address.function, command);
    let observed = read_u32(address.bus, address.device, address.function, 0x04) as u16;
    if observed != command {
        serial::write_fmt(format_args!(
            "WOLFOS_QEMU_IOMMU_EDU_COMMAND_FAIL expected={:#x} observed={:#x}\n",
            command, observed,
        ));
        return false;
    }
    true
}

#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
fn qemu_iommu_disable_bus_master(
    address: PciAddress,
    vendor: u16,
    device: u16,
) -> bool {
    let identity = read_u32(address.bus, address.device, address.function, 0x00);
    if identity as u16 != vendor || (identity >> 16) as u16 != device {
        return false;
    }
    let command = read_u32(address.bus, address.device, address.function, 0x04) as u16;
    let disabled = command & !(1 << 2);
    if command != disabled {
        write_command_u16(address.bus, address.device, address.function, disabled);
    }
    let observed = read_u32(address.bus, address.device, address.function, 0x04) as u16;
    let verified = observed == disabled;
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_PCI_QUIESCED vendor={:04x} device={:04x} bdf={:02x}:{:02x}.{} initial_bme={} final_bme={} verified={}\n",
        vendor, device, address.bus, address.device, address.function,
        u8::from(command & (1 << 2) != 0),
        u8::from(observed & (1 << 2) != 0),
        u8::from(verified),
    ));
    verified
}

#[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
pub(crate) fn qemu_iommu_quiesce_boot_devices(summary: PciSummary) -> bool {
    let Some(stdvga) = summary.qemu_stdvga_bdf.filter(|_| summary.qemu_stdvga == 1) else {
        serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL stdvga_count");
        return false;
    };
    let Some(ahci) = summary.qemu_ahci_bdf.filter(|_| summary.qemu_ahci_count == 1) else {
        serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL ahci_count");
        return false;
    };
    if !qemu_iommu_disable_bus_master(stdvga, 0x1234, 0x1111)
        || !qemu_iommu_disable_bus_master(ahci, 0x8086, 0x2922)
    {
        serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL command");
        return false;
    }
    // ADR-0399: the NVMe proof's controller, which firmware leaves
    // mastering the bus, is stopped too before any unit is touched.
    #[cfg(feature = "nvme-amdvi-smoke")]
    {
        let Some(nvme) = qemu_single_class_on_bus0(crate::nvme_driver_smoke::NVME_CLASS) else {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL nvme_count");
            return false;
        };
        if !qemu_iommu_disable_bus_master(nvme, 0x1b36, 0x0010) {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL command");
            return false;
        }
    }
    // ADR-0428: the Ethernet proof's controller, likewise.
    #[cfg(feature = "e1000e-amdvi-smoke")]
    {
        let Some(nic) = qemu_single_class_on_bus0(crate::e1000e_smoke::CLASS) else {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL nic_count");
            return false;
        };
        if !qemu_iommu_disable_bus_master(nic, 0x8086, 0x10d3) {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL command");
            return false;
        }
    }
    // ADR-0427, ADR-0430: the USB audio and Bluetooth proofs' controller.
    #[cfg(any(feature = "usb-audio-amdvi-smoke", feature = "bluetooth-amdvi-smoke"))]
    {
        let Some(xhci) = qemu_single_class_on_bus0(crate::xhci_smoke::translated::CLASS) else {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL xhci_count");
            return false;
        };
        if !qemu_iommu_disable_bus_master(xhci, 0x1b36, 0x000d) {
            serial::write_line("WOLFOS_QEMU_IOMMU_PCI_QUIESCE_FAIL command");
            return false;
        }
    }

    let mut enabled = 0usize;
    for bus in 0u16..=255 {
        for slot in 0u8..32 {
            let b = bus as u8;
            let Some((vendor, device)) = probe(b, slot, 0) else { continue; };
            let mut inspect = |function: u8, vendor: u16, device: u16| {
                let command = read_u32(b, slot, function, 0x04) as u16;
                if command & (1 << 2) != 0 {
                    enabled += 1;
                    serial::write_fmt(format_args!(
                        "WOLFOS_QEMU_IOMMU_BME_PRESENT vendor={:04x} device={:04x} bdf={:02x}:{:02x}.{}\n",
                        vendor, device, b, slot, function,
                    ));
                }
            };
            inspect(0, vendor, device);
            if (read_u32(b, slot, 0, 0x0c) >> 16) as u8 & 0x80 != 0 {
                for function in 1u8..8 {
                    if let Some((vendor, device)) = probe(b, slot, function) {
                        inspect(function, vendor, device);
                    }
                }
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_PCI_SAFE bus_master_enabled={}\n",
        enabled,
    ));
    enabled == 0
}

// Built only where a later stage maps the measured BAR; the sizing stage
// alone proves the measurement and hands nothing on.
#[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QemuBarWindow {
    pub physical_base: u64,
    pub aperture_bytes: u64,
    pub common_offset: u32,
    pub common_length: u32,
    pub is_memory: bool,
}

#[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QemuNotifyWindow {
    pub physical_base: u64,
    pub aperture_bytes: u64,
    pub notify_offset: u32,
    pub notify_length: u32,
    pub notify_multiplier: u32,
    pub same_measured_bar: bool,
}
#[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QemuDeviceWindow {
    pub physical_base: u64,
    pub aperture_bytes: u64,
    pub is_memory: bool,
    pub device_offset: u32,
    pub device_length: u32,
}

/// QXL ROM BAR (index 2, per QEMU `hw/display/qxl.c` BAR registration
/// order and the Linux QXL driver's `pci_resource_start(pdev, 2)`):
/// a memory BAR whose aperture QEMU sizes to the ROM image (8192-byte
/// cap, page-aligned). Sized here with the same decode-off/all-ones/
/// restore transaction as the VirtIO proof; no MMIO read in this stage.
#[cfg(feature = "qemu-qxl-rom-smoke")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct QemuQxlRomWindow {
    pub physical_base: u64,
    pub aperture_bytes: u64,
}

#[cfg(feature = "qemu-qxl-rom-smoke")]
fn prove_qemu_qxl_rom_bar(bus: u8, slot: u8, function: u8) -> Option<QemuQxlRomWindow> {
    use crate::virtio_gpu_bar_size_contract::{BarKind, aperture_size};

    // Type-0 header only: BAR layout differs for bridges, and the
    // subsystem/ROM interpretation must never run on a bridge header.
    // (Header byte at config 0x0E, multifunction bit masked off; the
    // shared decoder lands with the typed-authorization stack.)
    let header_type = ((read_u32(bus, slot, function, 0x0c) >> 16) as u8) & 0x7f;
    if header_type != 0 {
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL header_type");
        return None;
    }
    let low_reg = 0x18u8; // BAR2
    let original_low = read_u32(bus, slot, function, low_reg);
    // QEMU registers the ROM as PCI_BASE_ADDRESS_SPACE_MEMORY (32-bit,
    // no MEM_TYPE_64), capped at QXL_ROM_SZ=8192. A 64-bit or I/O BAR
    // at index 2 is a different device/BAR and refuses before probing.
    let kind = match BarKind::from_low(original_low) {
        Some(BarKind::Memory32) => BarKind::Memory32,
        _ => {
            serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL bar_kind");
            return None;
        }
    };
    let wide = false;
    let hi_reg = low_reg + 4;
    let original_high = if wide { read_u32(bus, slot, function, hi_reg) } else { 0 };
    let original_command = read_u32(bus, slot, function, 0x04) as u16;
    let disabled_command = original_command & !0x0007u16;

    // Exactly one transaction with guaranteed program-flow rollback;
    // decoder and bus mastering stay off while all-ones masks show.
    write_command_u16(bus, slot, function, disabled_command);
    if (read_u32(bus, slot, function, 0x04) as u16) != disabled_command {
        write_command_u16(bus, slot, function, original_command);
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL decode_not_disabled");
        return None;
    }
    write_config_u32(bus, slot, function, low_reg, u32::MAX);
    if wide { write_config_u32(bus, slot, function, hi_reg, u32::MAX); }
    let mask_low = read_u32(bus, slot, function, low_reg);
    let mask_high = if wide { read_u32(bus, slot, function, hi_reg) } else { 0 };
    if wide { write_config_u32(bus, slot, function, hi_reg, original_high); }
    write_config_u32(bus, slot, function, low_reg, original_low);
    let bars_restored = read_u32(bus, slot, function, low_reg) == original_low
        && (!wide || read_u32(bus, slot, function, hi_reg) == original_high)
        && (read_u32(bus, slot, function, 0x04) as u16) == disabled_command;
    if !bars_restored {
        write_command_u16(bus, slot, function, disabled_command);
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL restore_mismatch_decode_off");
        return None;
    }
    write_command_u16(bus, slot, function, original_command);
    let restored = (read_u32(bus, slot, function, 0x04) as u16) == original_command
        && read_u32(bus, slot, function, low_reg) == original_low
        && (!wide || read_u32(bus, slot, function, hi_reg) == original_high);
    if !restored {
        write_command_u16(bus, slot, function, disabled_command);
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL restore_mismatch");
        return None;
    }
    let Ok(bytes) = aperture_size(kind, mask_low, mask_high) else {
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL invalid_mask");
        return None;
    };
    let base = u64::from(original_low & !15);
    // The measured aperture must be the ROM itself: page-aligned,
    // at most the QXL_ROM_SZ cap, and naturally aligned for its size.
    if bytes < 4096
        || bytes > 8192
        || crate::virtio_gpu_bar_size_contract::validate_window(base, bytes, 0, bytes as u32).is_err()
    {
        serial::write_line("WOLFOS_QXL_ROM_BAR_FAIL bad_window");
        return None;
    }
    let bar_writes = if wide { 4 } else { 2 };
    serial::write_fmt(format_args!(
        "WOLFOS_QXL_ROM_BAR_OK kind={} bytes={} command_writes=2 bar_writes={} restored=1 decode_stopped=1 mmio=0 dma=0\n",
        kind.label(), bytes, bar_writes,
    ));
    Some(QemuQxlRomWindow {
        physical_base: base,
        aperture_bytes: bytes,
    })
}

#[cfg(feature = "qemu-virtio-gpu-bar-size-smoke")]
fn prove_qemu_common_bar_aperture(
    bus:u8,slot:u8,function:u8,bar:u8,
    bar_kind:virtio_gpu_pci_bars::BarKind,
    region_offset:u32,region_length:u32,
) -> Option<(u64, u64)> {
    use crate::virtio_gpu_bar_size_contract::{BarKind, aperture_size, validate_window};

    let kind=match bar_kind {
        virtio_gpu_pci_bars::BarKind::Io=>BarKind::Io,
        virtio_gpu_pci_bars::BarKind::Memory32=>BarKind::Memory32,
        virtio_gpu_pci_bars::BarKind::Memory64=>BarKind::Memory64,
    };
    let wide=kind==BarKind::Memory64;
    if bar>=6 || (wide && bar==5) {
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL bar_index");
        return None;
    }
    let low_reg=0x10u8+4*bar;
    let hi_reg=low_reg+4;
    let original_low=read_u32(bus,slot,function,low_reg);
    let original_high=if wide { read_u32(bus,slot,function,hi_reg) } else { 0 };
    let original_command=read_u32(bus,slot,function,0x04) as u16;
    let disabled_command=original_command & !0x0007u16;

    // Exactly one transaction with guaranteed program-flow rollback.
    // Keep decoder and bus-master disabled while all-ones BAR masks are
    // visible. No early return is permitted between BAR probe writes
    // and restoration; no heap, DMA or driver active.
    write_command_u16(bus,slot,function,disabled_command);
    let disabled_ok=(read_u32(bus,slot,function,0x04) as u16)==disabled_command;
    if !disabled_ok {
        write_command_u16(bus,slot,function,original_command);
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL decode_not_disabled");
        return None;
    }

    write_config_u32(bus,slot,function,low_reg,u32::MAX);
    if wide { write_config_u32(bus,slot,function,hi_reg,u32::MAX); }
    let mask_low=read_u32(bus,slot,function,low_reg);
    let mask_high=if wide {read_u32(bus,slot,function,hi_reg)} else {0};
    if wide { write_config_u32(bus,slot,function,hi_reg,original_high); }
    write_config_u32(bus,slot,function,low_reg,original_low);
    // Never re-enable decode or bus mastering over an unrestored BAR.
    let bars_restored=read_u32(bus,slot,function,low_reg)==original_low
        && (!wide || read_u32(bus,slot,function,hi_reg)==original_high)
        && (read_u32(bus,slot,function,0x04) as u16)==disabled_command;
    if !bars_restored {
        write_command_u16(bus,slot,function,disabled_command);
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL restore_mismatch_decode_off");
        return None;
    }
    write_command_u16(bus,slot,function,original_command);

    let restored=(read_u32(bus,slot,function,0x04) as u16)==original_command
        && read_u32(bus,slot,function,low_reg)==original_low
        && (!wide || read_u32(bus,slot,function,hi_reg)==original_high);
    if !restored {
        write_command_u16(bus,slot,function,disabled_command);
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL restore_mismatch");
        return None;
    }

    let base=match kind {
        BarKind::Io=>u64::from(original_low & !3),
        BarKind::Memory32=>u64::from(original_low & !15),
        BarKind::Memory64=>(u64::from(original_high)<<32)|u64::from(original_low & !15),
    };
    let Ok(bytes)=aperture_size(kind,mask_low,mask_high) else {
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL invalid_mask");
        return None;
    };
    if validate_window(base,bytes,region_offset,region_length).is_err() {
        serial::write_line("WOLFOS_VIRTIO_GPU_BAR_SIZE_FAIL region_outside");
        return None;
    }
    let bar_writes=if wide {4}else{2};
    serial::write_fmt(format_args!(
        "WOLFOS_VIRTIO_GPU_BAR_SIZE_OK kind={} bytes={} common_offset={} common_length={} command_writes=2 bar_writes={} restored=1 decode_stopped=1 mmio=0 dma=0\n",
        kind.label(),bytes,region_offset,region_length,bar_writes,
    ));
    Some((base, bytes))
}

/// Visit every present function in the same order as `discover`: 256 buses,
/// 32 slots, and functions 1..7 only for multifunction devices. Read-only.
pub fn for_each_function(mut visit: impl FnMut(PciAddress)) {
    for bus in 0u16..=255 {
        for slot in 0u8..32 {
            let b = bus as u8;
            if probe(b, slot, 0).is_none() { continue; }
            visit(PciAddress { bus: b, device: slot, function: 0 });
            let header = (read_u32(b, slot, 0, 0x0c) >> 16) as u8;
            if header & 0x80 == 0 { continue; }
            for function in 1u8..8 {
                if probe(b, slot, function).is_some() {
                    visit(PciAddress { bus: b, device: slot, function });
                }
            }
        }
    }
}

/// The full identity the driver registry pins, read from configuration
/// space. Only a type 0 header carries subsystem IDs; bridges report zero.
pub fn function_identity(address: PciAddress) -> PciIdentity {
    let PciAddress { bus, device, function } = address;
    let ids = read_u32(bus, device, function, 0x00);
    let class = read_u32(bus, device, function, 0x08);
    let header = (read_u32(bus, device, function, 0x0c) >> 16) as u8;
    let subsystem = if header & 0x7f == 0 { read_u32(bus, device, function, 0x2c) } else { 0 };
    PciIdentity {
        vendor_id: ids as u16,
        device_id: (ids >> 16) as u16,
        subsystem_vendor_id: subsystem as u16,
        subsystem_device_id: (subsystem >> 16) as u16,
        revision: class as u8,
        class: (class >> 24) as u8,
        subclass: (class >> 16) as u8,
        programming_interface: (class >> 8) as u8,
    }
}

/// One 32-bit base address register, read-only.
#[cfg(wolfos_desktop)]
pub fn bar(address: PciAddress, offset: u8) -> u32 {
    read_u32(address.bus, address.device, address.function, offset)
}

/// The function's COMMAND register, read-only.
pub fn command_register(address: PciAddress) -> u16 {
    read_u32(address.bus, address.device, address.function, 0x04) as u16
}

fn probe(bus: u8, slot: u8, function: u8) -> Option<(u16, u16)> {
    let ids = read_u32(bus, slot, function, 0);
    let vendor = ids as u16;
    if vendor == 0xffff { return None; }
    Some((vendor, (ids >> 16) as u16))
}

#[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
// Only the stages that map a measured BAR record windows in the summary.
fn inspect_qemu_virtio_gpu(
    bus: u8,
    slot: u8,
    function: u8,
    #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")] summary: &mut PciSummary,
) -> bool {
    // Exactly 64 read-only PCI configuration dwords. CF8 selector writes
    // are NOT writes to any PCI device configuration register.
    let mut cfg = [0u8; 256];
    for dword in 0..64usize {
        let offset = (dword * 4) as u8;
        cfg[dword*4..dword*4+4]
            .copy_from_slice(&read_u32(bus, slot, function, offset).to_le_bytes());
    }
    match virtio_gpu_pci_caps::inspect(&cfg) {
        Ok(caps) if caps.vendor_caps >= 4 => {
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_PCI_CAPS_OK vendor=1af4 device=1050 common={} notify={} isr={} device={} multiplier={} cap_reads=64 cfg_writes=0 dma=0 accel=0\n",
                caps.common_bar,caps.notify_bar,caps.isr_bar,caps.device_bar,
                caps.notify_multiplier
            ));
            #[cfg(feature = "qemu-virtio-gpu-bars-smoke")]
            {
                match virtio_gpu_pci_bars::inspect(&cfg, [
                    caps.common_bar, caps.notify_bar,
                    caps.isr_bar, caps.device_bar,
                ]) {
                    Ok(bars) => {
                        serial::write_fmt(format_args!(
                            "WOLFOS_VIRTIO_GPU_BARS_OK common={} notify={} isr={} device={} cfg_writes=0 bar_probe_writes=0 mmio=0 dma=0\n",
                            bars.common.label(), bars.notify.label(),
                            bars.isr.label(), bars.device.label(),
                        ));
                        #[cfg(all(
                            feature = "qemu-virtio-gpu-bar-size-smoke",
                            not(feature = "qemu-virtio-gpu-common-mmio-smoke"),
                        ))]
                        if prove_qemu_common_bar_aperture(
                            bus,slot,function,caps.common_bar,bars.common,
                            caps.common_offset,caps.common_length,
                        ).is_none() {
                            return false;
                        }
                        #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
                        {
                            let Some((physical_base, aperture_bytes)) = prove_qemu_common_bar_aperture(
                                bus,slot,function,caps.common_bar,bars.common,
                                caps.common_offset,caps.common_length,
                            ) else { return false; };
                            let window = QemuBarWindow {
                                physical_base,
                                aperture_bytes,
                                common_offset: caps.common_offset,
                                common_length: caps.common_length,
                                is_memory: bars.common != virtio_gpu_pci_bars::BarKind::Io,
                            };
                            summary.common_window = Some(window);
                            #[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
                            {
                                // The existing BAR-size proof covers only
                                // common_bar. A separate notify BAR must be
                                // independently sized before any access.
                                summary.notify_window = Some(QemuNotifyWindow {
                                    physical_base:window.physical_base,
                                    aperture_bytes:window.aperture_bytes,
                                    notify_offset:caps.notify_offset,
                                    notify_length:caps.notify_length,
                                    notify_multiplier:caps.notify_multiplier,
                                    same_measured_bar:caps.notify_bar==caps.common_bar,
                                });
                            }
                            #[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
                            {
                                // Only this QEMU layout is safe with the one
                                // already measured physical BAR. Different
                                // device BARs need independent sizing first.
                                if caps.device_bar != caps.common_bar {
                                    serial::write_line("WOLFOS_VIRTIO_GPU_DEVICE_MMIO_FAIL separate_bar_unmeasured");
                                    return false;
                                }
                                summary.device_window = Some(QemuDeviceWindow {
                                    physical_base: window.physical_base,
                                    aperture_bytes: window.aperture_bytes,
                                    is_memory: window.is_memory,
                                    device_offset: caps.device_offset,
                                    device_length: caps.device_length,
                                });
                            }
                        }
                    },
                    Err(error) => {
                        serial::write_fmt(format_args!(
                            "WOLFOS_VIRTIO_GPU_BARS_FAIL {error:?}\n"
                        ));
                        return false;
                    }
                }
            }
            true
        }
        Ok(_) => {
            serial::write_line("WOLFOS_VIRTIO_GPU_PCI_CAPS_FAIL insufficient_caps");
            false
        }
        Err(error) => {
            serial::write_fmt(format_args!(
                "WOLFOS_VIRTIO_GPU_PCI_CAPS_FAIL {error:?}\n"
            ));
            false
        }
    }
}

fn record(
    summary: &mut PciSummary,
    bus: u8,
    slot: u8,
    function: u8,
    vendor: u16,
    device: u16,
) {
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    let command = read_u32(bus, slot, function, 0x04) as u16;
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if command & (1 << 2) != 0 {
        summary.bus_master_enabled += 1;
    }
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if vendor == 0x1234 && device == 0x11e8 {
        summary.qemu_edu_count += 1;
        summary.qemu_edu = Some(PciAddress {
            bus,
            device: slot,
            function,
        });
    }
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    if vendor == 0x8086 && device == 0x2922 {
        summary.qemu_ahci_count += 1;
        summary.qemu_ahci_bdf = Some(PciAddress {
            bus,
            device: slot,
            function,
        });
    }
    let revision_and_class = read_u32(bus, slot, function, 0x08);
    let class = (revision_and_class >> 24) as u8;
    let subclass = (revision_and_class >> 16) as u8;
    let prog_if = (revision_and_class >> 8) as u8;

    if summary.devices < MAX_LOGGED {
        serial::write_fmt(format_args!(
            "WOLFOS_PCI_DEVICE {:02x}:{:02x}.{} vendor={:04x} device={:04x} class={:02x}:{:02x}:{:02x}\n",
            bus, slot, function, vendor, device, class, subclass, prog_if
        ));
    }
    summary.devices += 1;
    #[cfg(wolfos_desktop)]
    crate::device_watch::record((bus, slot, function));
    match class {
        0x01 => summary.storage += 1,
        0x02 => summary.networks += 1,
        0x03 => {
            summary.displays += 1;
            if vendor == 0x1234 && device == 0x1111 {
                summary.qemu_stdvga += 1;
                #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
                {
                    summary.qemu_stdvga_bdf = Some(PciAddress {
                        bus,
                        device: slot,
                        function,
                    });
                }
            }
            serial::write_fmt(format_args!(
                "WOLFOS_GPU_DETECTED vendor={:04x} device={:04x} bus={:02x} slot={:02x}\n",
                vendor, device, bus, slot
            ));
            // Identification is NOT permission to bind any accelerated
            // driver. This stage neither configures BARs nor touches DMA.
            if let Some(identity) = DisplayIdentity::from_pci(vendor, device, class) {
                serial::write_fmt(format_args!(
                    "WOLFOS_GPU_MODEL vendor={:04x} device={:04x} model={}\n",
                    vendor, device, identity.model.label(),
                ));
                serial::write_fmt(format_args!(
                    "WOLFOS_GPU_DRIVER_POLICY vendor={:04x} device={:04x} family={} native=none cfg_write=0\n",
                    vendor, device, identity.family.label(),
                ));
            }
            // Selection-grade exact identity: subsystem IDs (0x2C) join the
            // vendor/device/revision/class words already read. One extra
            // read-only config dword per display function; nothing is
            // written to the device and selection still binds nothing.
            // The subsystem registers exist only in a type-0 header, so
            // the header type (0x0C byte 3, low 7 bits) is validated
            // BEFORE interpreting offset 0x2C: a non-type-0 function is
            // counted as a display device above but never yields a
            // selection identity (its 0x2C bytes are bridge registers,
            // not subsystem IDs). Multifunction bit 7 is masked off.
            let header_type = crate::driver_security::pci_header_type(
                read_u32(bus, slot, function, 0x0c),
            );
            if header_type != 0 {
                // Counted as a skipped enumeration entry, so stored
                // completeness can never claim `complete` over it.
                summary.display_identities.record_skipped();
                serial::write_fmt(format_args!(
                    "WOLFOS_GPU_IDENTITY_SKIP vendor={:04x} device={:04x} header_type={} reason=non_type0 stored=0 cfg_write=0\n",
                    vendor, device, header_type,
                ));
            } else {
                let subsystem = read_u32(bus, slot, function, 0x2c);
                let exact = PciIdentity::from_config_words(
                    (u32::from(device) << 16) | u32::from(vendor),
                    revision_and_class,
                    subsystem,
                );
                // Legacy CF8/CFC discovery is segment 0 by construction.
                let discovered = DiscoveredDevice::new(
                    exact,
                    crate::driver_security::PciLocation {
                        segment: 0,
                        bus,
                        device: slot,
                        function,
                    },
                );
                let (index, stored) = summary.display_identities.record(discovered);
                serial::write_fmt(format_args!(
                    "WOLFOS_GPU_IDENTITY vendor={:04x} device={:04x} subsystem_vendor={:04x} subsystem_device={:04x} revision={:02x} class={:02x} subclass={:02x} prog_if={:02x} index={} stored={} cfg_write=0\n",
                    exact.vendor_id,
                    exact.device_id,
                    exact.subsystem_vendor_id,
                    exact.subsystem_device_id,
                    exact.revision,
                    exact.class,
                    exact.subclass,
                    exact.programming_interface,
                    index,
                    u8::from(stored),
                ));
                // QXL ROM BAR sizing (QEMU-only stage): exact 1b36:0100
                // display function, sane restored probe, no MMIO yet.
                #[cfg(feature = "qemu-qxl-rom-smoke")]
                if vendor == 0x1b36 && device == 0x0100 {
                    summary.qemu_qxl_count += 1;
                    summary.qxl_rom_window = prove_qemu_qxl_rom_bar(bus, slot, function);
                }
            }
            #[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
            if let Some(probe) = crate::display_driver_policy::diagnostic_probe(
                vendor, device, class, subclass,
            ) {
                if !probe.permits_device_writes() && {
                    #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
                    let inspected = inspect_qemu_virtio_gpu(bus, slot, function, summary);
                    #[cfg(not(feature = "qemu-virtio-gpu-common-mmio-smoke"))]
                    let inspected = inspect_qemu_virtio_gpu(bus, slot, function);
                    inspected
                } {
                    summary.virtio_gpu_caps_verified += 1;
                    #[cfg(feature = "qemu-virtio-gpu-bar-size-smoke")]
                    { summary.virtio_gpu_bar_size_verified += 1; }
                }
            }
        }
        _ => {}
    }
}

/// Scan 256 buses, 32 slots, and function 1..7 only for multifunction devices.
/// Legacy access is deliberately serialized by the single-CPU startup phase.
pub fn discover() -> PciSummary {
    let mut summary = PciSummary {
        devices: 0, displays: 0, networks: 0, storage: 0, qemu_stdvga: 0,
        display_identities: DisplayIdentitySlots::new(),
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        bus_master_enabled: 0,
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        qemu_edu_count: 0,
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        qemu_edu: None,
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        qemu_stdvga_bdf: None,
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        qemu_ahci_count: 0,
        #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
        qemu_ahci_bdf: None,
        #[cfg(feature = "qemu-virtio-gpu-pci-smoke")]
        virtio_gpu_caps_verified: 0,
        #[cfg(feature = "qemu-virtio-gpu-bar-size-smoke")]
        virtio_gpu_bar_size_verified: 0,
        #[cfg(feature = "qemu-virtio-gpu-common-mmio-smoke")]
        common_window: None,
        #[cfg(feature = "qemu-virtio-gpu-notify-ro-smoke")]
        notify_window: None,
        #[cfg(feature = "qemu-virtio-gpu-device-mmio-smoke")]
        device_window: None,
        #[cfg(feature = "qemu-qxl-rom-smoke")]
        qemu_qxl_count: 0,
        #[cfg(feature = "qemu-qxl-rom-smoke")]
        qxl_rom_window: None,
    };
    for bus in 0u16..=255 {
        for slot in 0u8..32 {
            let b = bus as u8;
            let Some((vendor, device)) = probe(b, slot, 0) else { continue; };
            record(&mut summary, b, slot, 0, vendor, device);
            let header = (read_u32(b, slot, 0, 0x0c) >> 16) as u8;
            if header & 0x80 == 0 { continue; }
            for function in 1u8..8 {
                if let Some((vendor, device)) = probe(b, slot, function) {
                    record(&mut summary, b, slot, function, vendor, device);
                }
            }
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_PCI_OK devices={} displays={} networks={} storage={}\n",
        summary.devices, summary.displays, summary.networks, summary.storage
    ));
    // The desktop needs no network (ADR-0391). It starts no network
    // driver, since production DMA stays off, so any adapter found is
    // left alone and boot goes on offline either way.
    #[cfg(wolfos_desktop)]
    serial::write_fmt(format_args!("WOLFOS_NETWORK_OFFLINE adapters={} drivers=0\n", summary.networks));
    #[cfg(any(feature = "qemu-iommu-smoke", feature = "qemu-amdvi-smoke"))]
    serial::write_fmt(format_args!(
        "WOLFOS_QEMU_IOMMU_PCI_INITIAL bus_master_enabled={}\n",
        summary.bus_master_enabled
    ));
    summary
}
