//! Measured presence of a driver's PCI function (ADR-0194).
//!
//! A driver is admitted for one exact identity tuple at one segment/BDF
//! (`DeviceBinding`). While it runs, the function behind that address can
//! go away (surprise removal, a link that dropped) or be replaced by a
//! different function at the same address. Either way the driver is now
//! programming something it was not admitted for, and the IOMMU domain it
//! attached still translates that requester id.
//!
//! The supervisor decides this from its own reads of the function's
//! configuration space, never from a driver's report: the identification
//! dword (0x00), the revision/class dword (0x08), the header type
//! (byte 0x0e) and the subsystem dword (0x2c), compared with the admitted
//! tuple through the same decoder discovery uses
//! ([`super::PciIdentity::from_config_words`]). The identification dword is
//! read again last; a function that changed during the reads is not
//! present.
//!
//! What this proves: at the moment of the reads, the address answers with
//! the admitted identity (or does not). What it does not prove: that it is
//! the same physical part (a second card with the same identity tuple is
//! indistinguishable here), or anything about the device's internal state.
//!
//! No writes.
//!
//! Encodings (Linux 6.12 `pci_regs.h`, QEMU 8.2.2
//! `standard-headers/linux/pci_regs.h`, which agree): `PCI_VENDOR_ID`
//! 0x00, `PCI_DEVICE_ID` 0x02, `PCI_CLASS_REVISION` 0x08,
//! `PCI_HEADER_TYPE` 0x0e masked 0x7f with `PCI_HEADER_TYPE_NORMAL` 0,
//! `PCI_SUBSYSTEM_VENDOR_ID` 0x2c, `PCI_SUBSYSTEM_ID` 0x2e. A
//! configuration read of a function that is not there returns all ones:
//! QEMU 8.2.2 `pci_host.c` (`pci_host_config_read_common` and
//! `pci_data_read` return `~0` for no device, no power or an ejected
//! one), and Linux 6.12 `pci.c` `pci_dev_wait` treats an all-ones read
//! (`PCI_POSSIBLE_ERROR`) as a function that does not answer.
//!
//! A function in reset may answer with a retry status instead of its
//! vendor id; that reads as [`FunctionPresence::Changed`] here and stops
//! the driver, which is the safe side for a running driver.

use super::group_audit::PciConfigRead;
use super::{PciIdentity, PciLocation};

const CONFIG_ID: u8 = 0x00;
const CONFIG_CLASS_REVISION: u8 = 0x08;
/// The dword holding `PCI_HEADER_TYPE` (byte 0x0e) in bits 16..24.
const CONFIG_HEADER_DWORD: u8 = 0x0c;
const CONFIG_SUBSYSTEM: u8 = 0x2c;
const HEADER_TYPE_MASK: u32 = 0x7f;
const HEADER_TYPE_NORMAL: u32 = 0;
const VENDOR_NONE: u32 = 0xffff;

/// What the supervisor's reads found at the admitted address.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FunctionPresence {
    /// The address answers with the admitted identity, stable across the
    /// reads, as a normal (type 0) header.
    Present,
    /// Nothing answers: the vendor id reads all ones (or the address is
    /// out of range for the reader).
    Absent,
    /// Something answers that is not the admitted function: another
    /// identity, another header type, or an identity that changed while
    /// it was being read.
    Changed,
}

/// Reads the function at `location` and compares it with `admitted`.
pub(crate) fn function_presence(
    config: &impl PciConfigRead,
    location: PciLocation,
    admitted: PciIdentity,
) -> FunctionPresence {
    let PciLocation { segment, bus, device, function } = location;
    if device >= 32 || function >= 8 {
        return FunctionPresence::Absent;
    }
    let read = |offset| config.read_u32(segment, bus, device, function, offset);
    let id = read(CONFIG_ID);
    if id & 0xffff == VENDOR_NONE {
        return FunctionPresence::Absent;
    }
    let class_revision = read(CONFIG_CLASS_REVISION);
    let header = read(CONFIG_HEADER_DWORD);
    let subsystem = read(CONFIG_SUBSYSTEM);
    let again = read(CONFIG_ID);
    if again & 0xffff == VENDOR_NONE {
        return FunctionPresence::Absent;
    }
    if again != id || (header >> 16) & HEADER_TYPE_MASK != HEADER_TYPE_NORMAL {
        return FunctionPresence::Changed;
    }
    if PciIdentity::from_config_words(id, class_revision, subsystem) != admitted {
        return FunctionPresence::Changed;
    }
    FunctionPresence::Present
}

/// QEMU smoke evidence: the identity tuple QEMU 8.2.2 gives its `edu`
/// device. `edu.c`: vendor `PCI_VENDOR_ID_QEMU` (0x1234, `pci.h`), device
/// 0x11e8, revision 0x10, class `PCI_CLASS_OTHERS` (0xff, `pci_ids.h`)
/// written as the 16-bit class word at 0x0a; no subsystem of its own, so
/// `pci_qdev_realize` writes the defaults `PCI_SUBVENDOR_ID_REDHAT_QUMRANET`
/// 0x1af4 and `PCI_SUBDEVICE_ID_QEMU` 0x1100 (`pci.h`).
#[cfg(feature = "qemu-iommu-smoke")]
const QEMU_EDU_IDENTITY: PciIdentity = PciIdentity {
    vendor_id: 0x1234,
    device_id: 0x11e8,
    subsystem_vendor_id: 0x1af4,
    subsystem_device_id: 0x1100,
    revision: 0x10,
    class: 0x00,
    subclass: 0xff,
    programming_interface: 0x00,
};

/// The smoke's three readings of real configuration space.
#[cfg(feature = "qemu-iommu-smoke")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct EduPresence {
    /// The edu function against its documented identity.
    pub present: FunctionPresence,
    /// The edu function against that identity with another device id.
    pub other_identity: FunctionPresence,
    /// A device number on the same bus that nothing occupies.
    pub vacant: FunctionPresence,
}

/// Reads the edu function at `bus:device.function` three ways, and the
/// empty `vacant` device on the same bus, through legacy configuration
/// I/O. Read-only.
#[cfg(feature = "qemu-iommu-smoke")]
pub(crate) fn qemu_edu_presence(bus: u8, device: u8, function: u8, vacant: u8) -> EduPresence {
    let config = super::register_readback::LegacyConfig;
    let at = |device| PciLocation { segment: 0, bus, device, function };
    let mut other = QEMU_EDU_IDENTITY;
    other.device_id ^= 1;
    EduPresence {
        present: function_presence(&config, at(device), QEMU_EDU_IDENTITY),
        other_identity: function_presence(&config, at(device), other),
        vacant: function_presence(&config, PciLocation { segment: 0, bus, device: vacant, function: 0 }, QEMU_EDU_IDENTITY),
    }
}

#[cfg(test)]
mod tests {
    use super::super::group_audit::fake::{FakeConfig, FakeFunction, FakePort};
    use super::*;
    use core::cell::Cell;

    const AT: PciLocation = PciLocation { segment: 0, bus: 3, device: 0, function: 0 };
    static CLASS_AND_SUBSYSTEM: &[(u16, u32)] = &[(0x08, 0x0c03_3010), (0x2c, 0x5678_1af4)];

    fn admitted() -> PciIdentity {
        PciIdentity::from_config_words(0x1234_8086, 0x0c03_3010, 0x5678_1af4)
    }

    fn function() -> FakeFunction {
        let mut function = FakeFunction::endpoint(AT.segment, AT.bus, AT.device, AT.function);
        function.overrides = CLASS_AND_SUBSYSTEM;
        function
    }

    /// Serves `inner`, but the identification dword reads `later` from
    /// the `after`-th read on.
    struct Swapped<'a> {
        inner: &'a FakeConfig,
        later: u32,
        after: u32,
        id_reads: Cell<u32>,
    }

    impl PciConfigRead for Swapped<'_> {
        type Port = FakePort;

        fn read_u32(&self, segment: u16, bus: u8, device: u8, function: u8, offset: u8) -> u32 {
            if offset == CONFIG_ID {
                let reads = self.id_reads.get();
                self.id_reads.set(reads + 1);
                if reads >= self.after {
                    return self.later;
                }
            }
            self.inner.read_u32(segment, bus, device, function, offset)
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            device: u8,
            function: u8,
            check: impl FnOnce(&Self::Port) -> R,
        ) -> Option<R> {
            self.inner.with_port(segment, bus, device, function, check)
        }
    }

    #[test]
    fn the_admitted_function_is_present() {
        let config = FakeConfig::new(&[function()]);
        assert_eq!(function_presence(&config, AT, admitted()), FunctionPresence::Present);
    }

    #[test]
    fn a_function_that_does_not_answer_is_absent() {
        let config = FakeConfig::new(&[function()]);
        let elsewhere = PciLocation { device: 1, ..AT };
        assert_eq!(function_presence(&config, elsewhere, admitted()), FunctionPresence::Absent);
        let mut vendorless = function();
        vendorless.id = 0x1234_ffff;
        assert_eq!(
            function_presence(&FakeConfig::new(&[vendorless]), AT, admitted()),
            FunctionPresence::Absent,
        );
        for location in [PciLocation { device: 32, ..AT }, PciLocation { function: 8, ..AT }] {
            assert_eq!(function_presence(&config, location, admitted()), FunctionPresence::Absent);
        }
    }

    #[test]
    fn every_field_of_the_tuple_is_compared() {
        let config = FakeConfig::new(&[function()]);
        let base = admitted();
        let mut variants = [base; 8];
        variants[0].vendor_id ^= 1;
        variants[1].device_id ^= 1;
        variants[2].subsystem_vendor_id ^= 1;
        variants[3].subsystem_device_id ^= 1;
        variants[4].revision ^= 1;
        variants[5].class ^= 1;
        variants[6].subclass ^= 1;
        variants[7].programming_interface ^= 1;
        for (index, expected) in variants.into_iter().enumerate() {
            assert_eq!(function_presence(&config, AT, expected), FunctionPresence::Changed, "field {index}");
        }
    }

    #[test]
    fn another_header_type_is_not_the_admitted_function() {
        for header in [1 << 16, 2 << 16] {
            let mut bridge = function();
            bridge.header = header;
            assert_eq!(
                function_presence(&FakeConfig::new(&[bridge]), AT, admitted()),
                FunctionPresence::Changed,
            );
        }
        // The multifunction flag (bit 7 of the header type) is not part of it.
        let mut multifunction = function();
        multifunction.header = 0x80 << 16;
        assert_eq!(
            function_presence(&FakeConfig::new(&[multifunction]), AT, admitted()),
            FunctionPresence::Present,
        );
    }

    /// Answers every address with `function`'s dwords, as a reader that
    /// ignored the device and function number would.
    struct Anywhere(FakeConfig);

    impl PciConfigRead for Anywhere {
        type Port = FakePort;

        fn read_u32(&self, segment: u16, bus: u8, _: u8, _: u8, offset: u8) -> u32 {
            self.0.read_u32(segment, bus, AT.device, AT.function, offset)
        }

        fn with_port<R>(
            &self,
            segment: u16,
            bus: u8,
            _: u8,
            _: u8,
            check: impl FnOnce(&Self::Port) -> R,
        ) -> Option<R> {
            self.0.with_port(segment, bus, AT.device, AT.function, check)
        }
    }

    #[test]
    fn an_address_outside_the_bus_is_absent_whatever_the_reader_returns() {
        let anywhere = Anywhere(FakeConfig::new(&[function()]));
        assert_eq!(function_presence(&anywhere, PciLocation { device: 31, ..AT }, admitted()), FunctionPresence::Present);
        assert_eq!(function_presence(&anywhere, PciLocation { function: 7, ..AT }, admitted()), FunctionPresence::Present);
        assert_eq!(function_presence(&anywhere, PciLocation { device: 32, ..AT }, admitted()), FunctionPresence::Absent);
        assert_eq!(function_presence(&anywhere, PciLocation { function: 8, ..AT }, admitted()), FunctionPresence::Absent);
    }

    #[test]
    fn a_function_that_changes_or_leaves_during_the_reads_is_not_present() {
        // Nothing answered first: absent, even if the admitted function
        // answers the second identification read.
        let empty = FakeConfig::new(&[]);
        let late = Swapped { inner: &empty, later: 0x1234_8086, after: 1, id_reads: Cell::new(0) };
        assert_eq!(function_presence(&late, AT, admitted()), FunctionPresence::Absent);
        assert_eq!(late.id_reads.get(), 1, "nothing more is read once nothing answers");

        let inner = FakeConfig::new(&[function()]);
        let replaced = Swapped { inner: &inner, later: 0x4321_8086, after: 1, id_reads: Cell::new(0) };
        assert_eq!(function_presence(&replaced, AT, admitted()), FunctionPresence::Changed);
        assert_eq!(replaced.id_reads.get(), 2, "identification read again last");
        let removed = Swapped { inner: &inner, later: u32::MAX, after: 1, id_reads: Cell::new(0) };
        assert_eq!(function_presence(&removed, AT, admitted()), FunctionPresence::Absent);
        // The admitted identity appearing only on the second read is still
        // a change from what answered first.
        let mut first = function();
        first.id = 0x4321_8086;
        let inner = FakeConfig::new(&[first]);
        let arrived = Swapped { inner: &inner, later: 0x1234_8086, after: 1, id_reads: Cell::new(0) };
        assert_eq!(function_presence(&arrived, AT, admitted()), FunctionPresence::Changed);
    }
}
