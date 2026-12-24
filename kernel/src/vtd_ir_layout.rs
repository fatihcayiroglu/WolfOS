//! Intel VT-d interrupt-remapping encodings: the queued-invalidation and
//! interrupt-remapping registers, interrupt remapping table entries (IRTEs),
//! remappable-format MSI addresses, invalidation descriptors and decoded
//! interrupt-remapping fault records.
//!
//! Pure encoding: no MMIO, no allocation. Every constructor refuses values
//! that would set a reserved bit or silently truncate a field, so a caller
//! cannot hand the remapping unit a descriptor it would reject or misread.
//! References are to the Intel VT-d specification (rev. 4.x), chapters 5, 6.5,
//! 9.9, 9.10 and 11.4.

#[cfg(test)]
#[path = "msi_address.rs"]
mod msi_address;
// The NVMe IOMMU proof uses the layout but not the remappable address.
#[cfg(all(not(test), feature = "vtd-ir-smoke"))]
use crate::msi_address;

/// Invalidation Queue Head, Tail and Address registers.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REG_IQH: u64 = 0x80;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REG_IQT: u64 = 0x88;
pub const REG_IQA: u64 = 0x90;
/// Interrupt Remapping Table Address register.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REG_IRTA: u64 = 0xb8;
/// Fault Event Control register.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REG_FECTL: u64 = 0x38;

/// Global Command/Status bits. Command bits that report state in GSTS are
/// level-triggered: a GCMD write must repeat every one that is to stay on.
pub const GCMD_TE: u32 = 1 << 31;
pub const GCMD_QIE: u32 = 1 << 26;
pub const GCMD_IRE: u32 = 1 << 25;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const GCMD_SIRTP: u32 = 1 << 24;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const GCMD_CFI: u32 = 1 << 23;
pub const GSTS_TES: u32 = GCMD_TE;
pub const GSTS_QIES: u32 = GCMD_QIE;
pub const GSTS_IRES: u32 = GCMD_IRE;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const GSTS_IRTPS: u32 = GCMD_SIRTP;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const GSTS_CFIS: u32 = GCMD_CFI;
/// The status bits whose command bit must be repeated to keep them on.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const PERSISTENT_STATUS: u32 = GSTS_TES | GSTS_QIES | GSTS_IRES | GSTS_CFIS;

#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const ECAP_QI: u64 = 1 << 1;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const ECAP_IR: u64 = 1 << 3;
#[cfg(test)]
pub const ECAP_EIM: u64 = 1 << 4;

#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FSTS_PFO: u32 = 1;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FSTS_PPF: u32 = 1 << 1;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FSTS_IQE: u32 = 1 << 4;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FSTS_ICE: u32 = 1 << 5;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FSTS_ITE: u32 = 1 << 6;
/// Fault interrupt mask; set means fault events raise no interrupt.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FECTL_IM: u32 = 1 << 31;

/// Fault record: the F (fault) bit in the record's high quadword.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const FRCD_FAULT: u64 = 1 << 63;

/// Interrupt-remapping fault reasons (spec 7.1.3, table 25).
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REASON_REQUEST_RESERVED: u8 = 0x20;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REASON_INDEX_OVER: u8 = 0x21;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REASON_NOT_PRESENT: u8 = 0x22;
#[cfg(test)]
pub const REASON_ROOT_INVALID: u8 = 0x23;
#[cfg(test)]
pub const REASON_IRTE_RESERVED: u8 = 0x24;
#[cfg(test)]
pub const REASON_COMPATIBILITY: u8 = 0x25;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const REASON_SOURCE_ID: u8 = 0x26;

#[cfg(any(test, feature = "vtd-ir-smoke"))]
const PAGE_MASK: u64 = 0xfff;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IRTA_EIME: u64 = 1 << 11;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IRTA_SIZE_MAX: u8 = 15;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IQA_QS_MAX: u8 = 7;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const DESC_IEC: u64 = 0x4;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const DESC_WAIT: u64 = 0x5;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IEC_INDEX_SELECTIVE: u64 = 1 << 4;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IEC_MASK_MAX: u8 = 0x1f;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const WAIT_STATUS_WRITE: u64 = 1 << 5;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const IRTE_PRESENT: u64 = 1;
#[cfg(any(test, feature = "vtd-ir-smoke"))]
const SVT_ALL_BITS: u64 = 1 << 18;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub enum LayoutError {
    /// A table, queue or status address that is not suitably aligned.
    Misaligned,
    /// An address above the width the unit can reach.
    AddressTooWide,
    /// A size or index outside what the field can hold.
    FieldOverflow,
}

#[cfg(any(test, feature = "vtd-ir-smoke"))]
impl LayoutError {
    #[cfg(any(test, feature = "vtd-ir-smoke"))]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Misaligned => "misaligned",
            Self::AddressTooWide => "address_too_wide",
            Self::FieldOverflow => "field_overflow",
        }
    }
}

#[cfg(any(test, feature = "vtd-ir-smoke"))]
fn check_page(base: u64, address_width: u8) -> Result<(), LayoutError> {
    if base & PAGE_MASK != 0 {
        return Err(LayoutError::Misaligned);
    }
    if address_width < 64 && base >> address_width != 0 {
        return Err(LayoutError::AddressTooWide);
    }
    Ok(())
}

/// Entries in a remapping table whose IRTA size field is `size_field`.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn irt_entries(size_field: u8) -> u32 {
    1 << (size_field as u32 + 1)
}

/// Bytes of an interrupt remapping table: 16 per entry.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
#[cfg(any(test, feature = "nvme-iommu-smoke"))]
pub const fn irt_bytes(size_field: u8) -> u64 {
    irt_entries(size_field) as u64 * 16
}

/// IRTA value: table base, xAPIC (EIME clear) or x2APIC mode, and size.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn irta(
    base: u64,
    address_width: u8,
    size_field: u8,
    x2apic: bool,
) -> Result<u64, LayoutError> {
    check_page(base, address_width)?;
    if size_field > IRTA_SIZE_MAX {
        return Err(LayoutError::FieldOverflow);
    }
    Ok(base | if x2apic { IRTA_EIME } else { 0 } | u64::from(size_field))
}

/// Descriptors in a 128-bit invalidation queue of queue-size field `qs`.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn iq_entries(qs: u8) -> u32 {
    1 << (qs as u32 + 8)
}

/// IQA value for a 128-bit-descriptor queue.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn iqa(base: u64, address_width: u8, qs: u8) -> Result<u64, LayoutError> {
    check_page(base, address_width)?;
    if qs > IQA_QS_MAX {
        return Err(LayoutError::FieldOverflow);
    }
    Ok(base | u64::from(qs))
}

/// What an IQA read-back says after the saved value was written back with
/// queued invalidation off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub enum IqaReadback {
    /// The register reads back exactly the saved value.
    Exact,
    /// The register still names the queue this run programmed, with the
    /// saved low bits. QEMU 8.2.2 does this: it latches the queue address
    /// when QI is enabled and reads that latch back, not the raw register.
    /// The unit names no address but the saved one or ours.
    LatchedOurs,
    /// Anything else: a value neither the firmware nor this run wrote.
    Foreign,
}

/// Classify an IQA read-back taken after writing `saved` back, where
/// `programmed` is the IQA value this run wrote before enabling QI.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn iqa_readback(readback: u64, saved: u64, programmed: u64) -> IqaReadback {
    const LOW: u64 = 0xfff;
    if readback == saved {
        IqaReadback::Exact
    } else if readback & LOW == saved & LOW && readback & !LOW == programmed & !LOW {
        IqaReadback::LatchedOurs
    } else {
        IqaReadback::Foreign
    }
}

/// IQT/IQH value for descriptor `index` (128-bit descriptors).
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn queue_offset(index: u32) -> u64 {
    (index as u64) << 4
}

/// The descriptor index an IQH/IQT value names.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn queue_index(register: u64) -> u32 {
    ((register >> 4) & 0x7fff) as u32
}

/// GCMD value that changes only `enable`/`disable`, keeping every other
/// persistent state the unit reports in GSTS.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn command(status: u32, enable: u32, disable: u32) -> u32 {
    (status & PERSISTENT_STATUS & !disable) | enable
}

/// How the remapping unit checks a message's requester (source-id).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub enum SourceCheck {
    /// No check: any requester may use the entry.
    None,
    /// The requester must match this bus/device/function exactly.
    Exact(u16),
}

/// A 128-bit interrupt remapping table entry, low and high quadwords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub struct Irte {
    pub low: u64,
    pub high: u64,
}

#[cfg(any(test, feature = "vtd-ir-smoke"))]
impl Irte {
    #[cfg(any(test, feature = "nvme-iommu-smoke"))]
    pub const NOT_PRESENT: Self = Self { low: 0, high: 0 };

    /// A present, remapped (not posted) entry: fixed delivery, edge
    /// triggered, physical destination `apic_id` in xAPIC mode, faults
    /// reported.
    #[cfg(any(test, feature = "vtd-ir-smoke"))]
    pub const fn xapic_fixed(vector: u8, apic_id: u8, source: SourceCheck) -> Self {
        let high = match source {
            SourceCheck::None => 0,
            SourceCheck::Exact(sid) => sid as u64 | SVT_ALL_BITS,
        };
        Self {
            low: IRTE_PRESENT | (vector as u64) << 16 | (apic_id as u64) << 40,
            high,
        }
    }

    #[cfg(any(test, feature = "vtd-ir-smoke"))]
    pub const fn present(&self) -> bool {
        self.low & IRTE_PRESENT != 0
    }

    #[cfg(any(test, feature = "nvme-iommu-smoke"))]
    pub const fn vector(&self) -> u8 {
        (self.low >> 16) as u8
    }

    /// The xAPIC destination: bits 15:8 of the destination field.
    #[cfg(any(test, feature = "nvme-iommu-smoke"))]
    pub const fn xapic_destination(&self) -> u8 {
        (self.low >> 40) as u8
    }

    /// The same entry with its present bit clear, for a two-step update of
    /// both halves that never exposes a half-written present entry.
    #[cfg(any(test, feature = "vtd-ir-smoke"))]
    pub const fn withdrawn(&self) -> Self {
        Self {
            low: self.low & !IRTE_PRESENT,
            high: self.high,
        }
    }

    /// Reserved bits: 12..=14 and 24..=31 low, 20..=63 high. IM (bit 15)
    /// must stay clear for a remapped entry.
    #[cfg(any(test, feature = "vtd-ir-smoke"))]
    pub const fn reserved_clear(&self) -> bool {
        self.low & (0x7 << 12 | 1 << 15 | 0xff << 24) == 0 && self.high >> 20 == 0
    }
}

/// Remappable-format MSI address for `handle`, with the subhandle-valid bit
/// set: the message data is then a subhandle added to the handle, and its
/// upper 16 bits are reserved, so a caller sends data 0 to reach `handle`.
/// Without SHV the unit would compare the data's vector with the entry's.
#[cfg(any(test, any(feature = "qemu-iommu-smoke", feature = "vtd-ir-smoke")))]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn remappable_msi_address(handle: u16) -> u32 {
    msi_address::remappable(handle)
}

/// The handle a remappable-format MSI address names; None for an address
/// in compatibility format or outside the interrupt window.
#[cfg(any(test, any(feature = "qemu-iommu-smoke", feature = "vtd-ir-smoke")))]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn remappable_handle(address: u32) -> Option<u16> {
    msi_address::remappable_handle(address)
}

#[cfg(test)]
const DESC_IOTLB: u64 = 0x2;
#[cfg(test)]
const IOTLB_DOMAIN_SELECTIVE: u64 = 2 << 4;

/// A 128-bit invalidation descriptor, low and high quadwords.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub type Descriptor = [u64; 2];

/// Interrupt entry cache invalidation of every entry.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn iec_global() -> Descriptor {
    [DESC_IEC, 0]
}

/// Interrupt entry cache invalidation of the 2^mask entries starting at
/// `index` (which must be aligned to that count).
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn iec_entries(index: u16, mask: u8) -> Result<Descriptor, LayoutError> {
    if mask > IEC_MASK_MAX || (mask < 16 && u32::from(index) & ((1 << mask) - 1) != 0) {
        return Err(LayoutError::FieldOverflow);
    }
    Ok([
        DESC_IEC | IEC_INDEX_SELECTIVE | u64::from(mask) << 27 | u64::from(index) << 32,
        0,
    ])
}

/// IOTLB invalidation of every entry tagged with `domain` (descriptor type
/// 2, granularity 10). The drain bits stay clear; domain 0 is reserved.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
#[cfg(test)]
#[cfg(any(test, feature = "nvme-iommu-smoke"))]
pub fn iotlb_domain(domain: u16) -> Result<Descriptor, LayoutError> {
    if domain == 0 {
        return Err(LayoutError::FieldOverflow);
    }
    Ok([
        DESC_IOTLB | IOTLB_DOMAIN_SELECTIVE | u64::from(domain) << 16,
        0,
    ])
}

/// Invalidation wait that writes `data` to the dword at `status_address`
/// once every earlier descriptor has completed.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn wait(data: u32, status_address: u64, address_width: u8) -> Result<Descriptor, LayoutError> {
    if status_address & 3 != 0 {
        return Err(LayoutError::Misaligned);
    }
    if address_width < 64 && status_address >> address_width != 0 {
        return Err(LayoutError::AddressTooWide);
    }
    Ok([
        DESC_WAIT | WAIT_STATUS_WRITE | u64::from(data) << 32,
        status_address,
    ])
}

/// One interrupt-remapping fault, decoded from a fault record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub struct InterruptFault {
    pub index: u16,
    pub source_id: u16,
    pub reason: u8,
}

/// The interrupt-remapping fault a record holds; None if the record is
/// empty or holds a DMA-remapping fault (reason below 0x20).
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub fn interrupt_fault(low: u64, high: u64) -> Option<InterruptFault> {
    if high & FRCD_FAULT == 0 {
        return None;
    }
    let reason = (high >> 32) as u8;
    if !(REASON_REQUEST_RESERVED..=REASON_SOURCE_ID).contains(&reason) {
        return None;
    }
    Some(InterruptFault {
        index: (low >> 48) as u16,
        source_id: high as u16,
        reason,
    })
}

/// PCI requester id of bus/device/function.
#[cfg(any(test, feature = "vtd-ir-smoke"))]
pub const fn source_id(bus: u8, device: u8, function: u8) -> u16 {
    (bus as u16) << 8 | ((device as u16) & 0x1f) << 3 | (function as u16) & 0x7
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iqa_readback_accepts_only_saved_or_our_latched_queue() {
        let ours = iqa(0x1234_5000, 39, 0).unwrap();
        assert_eq!(iqa_readback(0, 0, ours), IqaReadback::Exact);
        assert_eq!(
            iqa_readback(0x7000_0003, 0x7000_0003, ours),
            IqaReadback::Exact
        );
        // QEMU 8.2.2: the latched queue address with the saved size field.
        assert_eq!(iqa_readback(0x1234_5000, 0, ours), IqaReadback::LatchedOurs);
        assert_eq!(
            iqa_readback(0x1234_5002, 0x7000_0002, ours),
            IqaReadback::LatchedOurs
        );
        // Low bits that are neither saved nor ours, or another address.
        assert_eq!(iqa_readback(0x1234_5001, 0, ours), IqaReadback::Foreign);
        assert_eq!(iqa_readback(0x1234_6000, 0, ours), IqaReadback::Foreign);
        assert_eq!(iqa_readback(0x1_1234_5000, 0, ours), IqaReadback::Foreign);
        assert_eq!(iqa_readback(0x1234_5800, 0, ours), IqaReadback::Foreign);
    }

    #[test]
    fn table_and_queue_sizes() {
        assert_eq!(irt_entries(7), 256);
        assert_eq!(irt_bytes(7), 4096);
        assert_eq!(irt_entries(15), 65536);
        assert_eq!(iq_entries(0), 256);
        assert_eq!(iq_entries(0) as u64 * 16, 4096);
        assert_eq!(queue_offset(3), 0x30);
        assert_eq!(queue_index(0x30), 3);
        assert_eq!(queue_index(queue_offset(255)), 255);
    }

    #[test]
    fn irta_and_iqa_refuse_bad_bases_and_sizes() {
        assert_eq!(irta(0x1234_5000, 48, 7, false), Ok(0x1234_5007));
        assert_eq!(irta(0x1234_5000, 48, 7, true), Ok(0x1234_5807));
        assert_eq!(
            irta(0x1234_5008, 48, 7, false),
            Err(LayoutError::Misaligned)
        );
        assert_eq!(
            irta(1 << 48, 48, 7, false),
            Err(LayoutError::AddressTooWide)
        );
        assert_eq!(irta(0x1000, 48, 16, false), Err(LayoutError::FieldOverflow));
        assert_eq!(iqa(0x7000, 39, 0), Ok(0x7000));
        assert_eq!(iqa(0x7000, 39, 7), Ok(0x7007));
        assert_eq!(iqa(0x7000, 39, 8), Err(LayoutError::FieldOverflow));
        assert_eq!(iqa(0x7800, 39, 0), Err(LayoutError::Misaligned));
        assert_eq!(iqa(1 << 39, 39, 0), Err(LayoutError::AddressTooWide));
    }

    #[test]
    fn command_keeps_only_persistent_state() {
        // IRTPS and RTPS are one-shot reports and must never be echoed.
        let status = GSTS_QIES | GSTS_IRTPS | 1 << 30;
        assert_eq!(command(status, GCMD_IRE, 0), GCMD_QIE | GCMD_IRE);
        assert_eq!(command(status, GCMD_SIRTP, 0), GCMD_QIE | GCMD_SIRTP);
        assert_eq!(command(GSTS_QIES | GSTS_IRES, 0, GCMD_IRE), GCMD_QIE);
        assert_eq!(command(GSTS_QIES, 0, GCMD_QIE), 0);
        assert_eq!(command(GSTS_TES | GSTS_CFIS, 0, 0), GCMD_TE | GCMD_CFI);
    }

    #[test]
    fn irte_layout() {
        let entry = Irte::xapic_fixed(0x46, 3, SourceCheck::Exact(0x0018));
        assert_eq!(entry.low, 1 | 0x46 << 16 | 3 << 40);
        assert_eq!(entry.high, 0x0018 | 1 << 18);
        assert!(entry.present());
        assert!(entry.reserved_clear());
        assert_eq!(entry.vector(), 0x46);
        assert_eq!(entry.xapic_destination(), 3);
        let open = Irte::xapic_fixed(0xff, 0xff, SourceCheck::None);
        assert_eq!(open.high, 0);
        assert!(open.reserved_clear());
        let withdrawn = entry.withdrawn();
        assert!(!withdrawn.present());
        assert_eq!(withdrawn.high, entry.high);
        assert_eq!(withdrawn.vector(), 0x46);
        assert!(!Irte::NOT_PRESENT.present());
        assert!(
            !Irte {
                low: 1 << 15 | 1,
                high: 0
            }
            .reserved_clear()
        );
        assert!(
            !Irte {
                low: 1 | 1 << 24,
                high: 0
            }
            .reserved_clear()
        );
        assert!(
            !Irte {
                low: 1,
                high: 1 << 20
            }
            .reserved_clear()
        );
    }

    #[test]
    fn remappable_addresses_round_trip() {
        assert_eq!(remappable_msi_address(0), 0xfee0_0018);
        assert_eq!(remappable_msi_address(1), 0xfee0_0038);
        assert_eq!(remappable_msi_address(256), 0xfee0_2018);
        assert_eq!(remappable_msi_address(0x8000), 0xfee0_001c);
        for handle in [0u16, 1, 255, 256, 0x7fff, 0x8000, 0xffff] {
            assert_eq!(
                remappable_handle(remappable_msi_address(handle)),
                Some(handle)
            );
        }
        // Compatibility format and addresses outside the window are not handles.
        assert_eq!(remappable_handle(0xfee0_0000), None);
        assert_eq!(remappable_handle(0xfed0_0018), None);
    }

    #[test]
    fn iotlb_domain_descriptor() {
        let [low, high] = iotlb_domain(1).unwrap();
        assert_eq!(low, 0x1_0022);
        assert_eq!(high, 0);
        assert_eq!(iotlb_domain(0xffff).unwrap()[0] >> 16, 0xffff);
        // QEMU 8.2's reserved bits for this descriptor: low 63:32 and 15:8.
        assert_eq!(low & 0xffff_ffff_0000_ff00, 0);
        assert_eq!(iotlb_domain(0), Err(LayoutError::FieldOverflow));
    }

    #[test]
    fn invalidation_descriptors() {
        assert_eq!(iec_global(), [0x4, 0]);
        assert_eq!(iec_entries(0, 0), Ok([0x14, 0]));
        assert_eq!(iec_entries(5, 0), Ok([0x14 | 5 << 32, 0]));
        assert_eq!(iec_entries(8, 3), Ok([0x14 | 3 << 27 | 8 << 32, 0]));
        assert_eq!(iec_entries(9, 3), Err(LayoutError::FieldOverflow));
        assert_eq!(iec_entries(0, 32), Err(LayoutError::FieldOverflow));
        let [low, high] = wait(0xdead_beef, 0x9000, 48).unwrap();
        assert_eq!(low, 0x25 | 0xdead_beef << 32);
        // Reserved low bits 7..=31 stay clear; the status address is the high half.
        assert_eq!(low & 0xffff_ff80, 0);
        assert_eq!(high, 0x9000);
        assert_eq!(wait(1, 0x9002, 48), Err(LayoutError::Misaligned));
        assert_eq!(wait(1, 1 << 48, 48), Err(LayoutError::AddressTooWide));
    }

    #[test]
    fn interrupt_faults_decode_and_dma_faults_do_not() {
        let low = 256u64 << 48;
        let high = FRCD_FAULT | u64::from(REASON_INDEX_OVER) << 32 | 0x0018;
        assert_eq!(
            interrupt_fault(low, high),
            Some(InterruptFault {
                index: 256,
                source_id: 0x0018,
                reason: REASON_INDEX_OVER,
            })
        );
        assert_eq!(interrupt_fault(low, high & !FRCD_FAULT), None);
        // Reason 5 is a DMA write-permission fault, not an interrupt fault.
        assert_eq!(interrupt_fault(0x7000, FRCD_FAULT | 5 << 32 | 0x10), None);
        assert_eq!(interrupt_fault(0, FRCD_FAULT | 0x27 << 32), None);
        for reason in [
            REASON_REQUEST_RESERVED,
            REASON_NOT_PRESENT,
            REASON_ROOT_INVALID,
            REASON_IRTE_RESERVED,
            REASON_COMPATIBILITY,
            REASON_SOURCE_ID,
        ] {
            let fault = interrupt_fault(0, FRCD_FAULT | u64::from(reason) << 32).unwrap();
            assert_eq!(fault.reason, reason);
        }
    }

    #[test]
    fn source_ids() {
        assert_eq!(source_id(0, 3, 0), 0x0018);
        assert_eq!(source_id(0, 2, 0), 0x0010);
        assert_eq!(source_id(1, 31, 7), 0x01ff);
    }
}
