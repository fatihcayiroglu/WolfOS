//! What hardware the machine has, and what WolfOS does with it.
//!
//! A bounded list of the PCI functions discovery found at boot, each with a
//! plain name for its class and how far a normal boot supports it. Class
//! codes come from the PCI Code and ID Assignment specification; the driver
//! column says only what this kernel does, never what a device could do.

/// One PCI function, as discovery read it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Found {
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class: u8,
    pub subclass: u8,
    pub interface: u8,
}

/// How a normal boot treats a function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Support {
    /// In use, without DMA.
    Used(&'static str),
    /// Works without a driver of its own.
    NotNeeded,
    /// There is a driver that passed its QEMU proofs. It needs DMA, so a boot
    /// starts it only behind an IOMMU, on a machine it was tried on: the
    /// words for when it does not, and for when it does.
    Held(&'static str, &'static str),
    /// No driver.
    None,
}

impl Support {
    /// `in_use` is whether a driver has the function now.
    pub const fn label(self, in_use: bool) -> &'static str {
        match self {
            Self::Used(what) => what,
            Self::Held(held, used) => if in_use { used } else { held },
            Self::NotNeeded => "none needed",
            Self::None => "no driver",
        }
    }
}

impl Found {
    /// A short plain name for the function's class.
    pub const fn kind(&self) -> &'static str {
        match (self.class, self.subclass, self.interface) {
            (0x01, 0x01, _) => "IDE disk controller",
            (0x01, 0x06, _) => "SATA disk controller",
            (0x01, 0x08, _) => "NVMe disk",
            (0x01, ..) => "storage controller",
            (0x02, 0x00, _) => "Ethernet",
            (0x02, 0x80, _) => "wireless or other network",
            (0x02, ..) => "network controller",
            (0x03, ..) => "display",
            (0x04, 0x03, _) => "sound (HD Audio)",
            (0x04, ..) => "multimedia",
            (0x05, ..) => "memory",
            (0x06, 0x00, _) => "host bridge",
            (0x06, 0x01, _) => "ISA bridge",
            (0x06, 0x04, _) => "PCI bridge",
            (0x06, ..) => "bridge",
            (0x07, ..) => "communication",
            (0x08, ..) => "system device",
            (0x09, ..) => "input device",
            (0x0c, 0x03, 0x00 | 0x10) => "USB 1 controller",
            (0x0c, 0x03, 0x20) => "USB 2 controller",
            (0x0c, 0x03, 0x30) => "USB 3 controller",
            (0x0c, 0x03, 0x40) => "USB 4 controller",
            (0x0c, 0x03, _) => "USB",
            (0x0c, 0x05, _) => "SMBus",
            (0x0c, ..) => "serial bus",
            (0x0d, 0x11, _) => "Bluetooth",
            (0x0d, 0x20 | 0x21, _) => "Wi-Fi",
            (0x0d, ..) => "wireless",
            (0x10, ..) => "encryption",
            _ => "other device",
        }
    }

    pub const fn support(&self) -> Support {
        match (self.vendor_id, self.device_id) {
            (0x1af4, 0x1041) => return Support::Held("virtio-net, held", "virtio-net, in use"),
            (0x8086, 0x10d3) => return Support::Held("82574L, held", "82574L, in use"),
            _ => {}
        }
        match (self.class, self.subclass, self.interface) {
            // Only compatibility mode has the fixed ports the driver uses.
            (0x01, 0x01, interface) if interface & 1 == 0 => Support::Used("ATA PIO"),
            (0x01, 0x06, 0x01) => Support::Held("AHCI, held", "AHCI, in use"),
            (0x01, 0x08, 0x02) => Support::Held("NVMe, held", "NVMe, in use"),
            (0x03, ..) => Support::Used("boot screen only"),
            (0x04, 0x03, _) => Support::Held("HD Audio, held", "HD Audio, in use"),
            (0x06, ..) | (0x05, ..) => Support::NotNeeded,
            (0x0c, 0x03, 0x30) => Support::Held("xHCI, held", "xHCI, in use"),
            _ => Support::None,
        }
    }
}

/// The first `N` functions found, and how many there were.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Inventory<const N: usize> {
    found: [Found; N],
    total: usize,
}

impl<const N: usize> Inventory<N> {
    pub const fn new() -> Self {
        const EMPTY: Found =
            Found { bus: 0, device: 0, function: 0, vendor_id: 0, device_id: 0, class: 0, subclass: 0, interface: 0 };
        Self { found: [EMPTY; N], total: 0 }
    }

    pub fn record(&mut self, found: Found) {
        if let Some(slot) = self.found.get_mut(self.total) {
            *slot = found;
        }
        self.total = self.total.saturating_add(1);
    }

    pub fn functions(&self) -> &[Found] {
        &self.found[..self.total.min(N)]
    }

    /// Every function counted, listed or not.
    pub const fn total(&self) -> usize {
        self.total
    }
}

impl<const N: usize> Default for Inventory<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(ids: (u16, u16), class: (u8, u8, u8)) -> Found {
        Found { vendor_id: ids.0, device_id: ids.1, class: class.0, subclass: class.1, interface: class.2, ..Found::default() }
    }

    #[test]
    fn only_what_a_normal_boot_uses_is_called_used() {
        for (class, kind, support) in [
            ((0x01, 0x01, 0x80), "IDE disk controller", Support::Used("ATA PIO")),
            ((0x01, 0x01, 0x8f), "IDE disk controller", Support::None),
            ((0x01, 0x06, 0x01), "SATA disk controller", Support::Held("AHCI, held", "AHCI, in use")),
            ((0x01, 0x06, 0x00), "SATA disk controller", Support::None),
            ((0x01, 0x08, 0x02), "NVMe disk", Support::Held("NVMe, held", "NVMe, in use")),
            ((0x02, 0x80, 0x00), "wireless or other network", Support::None),
            ((0x03, 0x00, 0x00), "display", Support::Used("boot screen only")),
            ((0x04, 0x03, 0x00), "sound (HD Audio)", Support::Held("HD Audio, held", "HD Audio, in use")),
            ((0x06, 0x00, 0x00), "host bridge", Support::NotNeeded),
            ((0x0c, 0x03, 0x20), "USB 2 controller", Support::None),
            ((0x0c, 0x03, 0x30), "USB 3 controller", Support::Held("xHCI, held", "xHCI, in use")),
            ((0x0d, 0x11, 0x00), "Bluetooth", Support::None),
            ((0xff, 0x00, 0x00), "other device", Support::None),
        ] {
            let device = found((0x1234, 0x5678), class);
            assert_eq!((device.kind(), device.support()), (kind, support), "{class:x?}");
        }
    }

    #[test]
    fn a_driver_that_needs_dma_is_in_use_only_while_it_is() {
        let disk = found((0x1b36, 0x0010), (0x01, 0x08, 0x02)).support();
        assert_eq!((disk.label(false), disk.label(true)), ("NVMe, held", "NVMe, in use"));
        assert_eq!(Support::None.label(true), "no driver");
    }

    #[test]
    fn ethernet_drivers_match_exact_parts_only() {
        let ethernet = (0x02, 0x00, 0x00);
        assert_eq!(found((0x8086, 0x10d3), ethernet).support(), Support::Held("82574L, held", "82574L, in use"));
        assert_eq!(found((0x1af4, 0x1041), ethernet).support(), Support::Held("virtio-net, held", "virtio-net, in use"));
        for other in [(0x8086, 0x10d4), (0x8086, 0x1041), (0x1af4, 0x1000), (0x10ec, 0x8168)] {
            assert_eq!(found(other, ethernet).support(), Support::None);
        }
    }

    #[test]
    fn a_full_list_still_counts() {
        let mut list = Inventory::<2>::new();
        assert!(list.functions().is_empty());
        for device in 0..5 {
            list.record(Found { device, ..Found::default() });
        }
        assert_eq!(list.functions().iter().map(|f| f.device).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(list.total(), 5);
    }
}
