//! VT-d interrupt-remapping and queued-invalidation encodings
//! (ADR-0122). Pure functions only: nothing here touches a register
//! or memory. The runtime producer that publishes these encodings
//! (IRTA + SIRTP, queued invalidation, IEC invalidation, IRE) is a
//! later step and must prove each one by readback.
//!
//! Every field below comes from QEMU's VT-d model, the reference the
//! project owner named, read at two versions: v8.2.2 (the version CI
//! runs) and master (both fetched 2026-12-14; SHA-256 sums recorded
//! in ADR-0122):
//!
//! - registers, GCMD/GSTS bits, IRTA, IQA, IQT, ECAP bits and
//!   descriptor masks: `hw/i386/intel_iommu_internal.h`;
//! - IRTE and remappable MSI address layout, SVT/SQ values:
//!   `include/hw/i386/intel_iommu.h`;
//! - semantics (IRTA size, GCMD write interpretation, IRTE checks,
//!   IEC granularity, wait-descriptor status write):
//!   `hw/i386/intel_iommu.c`.
//!
//! The Intel specification itself could not be fetched from this
//! environment; nothing here was inferred from capability values
//! observed at run time.

/// Interrupt Remapping Table Address register (`DMAR_IRTA_REG`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_REG_IRTA: u64 = 0xb8;
/// Invalidation Queue Head (`DMAR_IQH_REG`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_REG_IQH: u64 = 0x80;
/// Invalidation Queue Tail (`DMAR_IQT_REG`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_REG_IQT: u64 = 0x88;
/// Invalidation Queue Address (`DMAR_IQA_REG`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_REG_IQA: u64 = 0x90;

/// ECAP Queued Invalidation support (`VTD_ECAP_QI`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_ECAP_QI: u64 = 1 << 1;
/// ECAP Interrupt Remapping support (`VTD_ECAP_IR`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_ECAP_IR: u64 = 1 << 3;
/// ECAP Extended Interrupt Mode (x2APIC) support (`VTD_ECAP_EIM`).
#[cfg(test)]
pub const VTD_ECAP_EIM: u64 = 1 << 4;

/// GCMD Translation Enable (`VTD_GCMD_TE`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_TE: u32 = 1 << 31;
/// GCMD Set Root Table Pointer, one-shot (`VTD_GCMD_SRTP`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_SRTP: u32 = 1 << 30;
/// GCMD Write Buffer Flush, one-shot (`VTD_GCMD_WBF`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_WBF: u32 = 1 << 27;
/// GCMD Queued Invalidation Enable (`VTD_GCMD_QIE`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_QIE: u32 = 1 << 26;
/// GCMD Interrupt Remapping Enable (`VTD_GCMD_IRE`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_IRE: u32 = 1 << 25;
/// GCMD Set Interrupt Remap Table Pointer, one-shot (`VTD_GCMD_SIRTP`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_SIRTP: u32 = 1 << 24;
/// GCMD Compatibility Format Interrupt (`VTD_GCMD_CFI`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_CFI: u32 = 1 << 23;

/// GSTS Translation Enable Status (`VTD_GSTS_TES`).
pub const VTD_GSTS_TES: u32 = 1 << 31;
/// GSTS Root Table Pointer Status (`VTD_GSTS_RTPS`).
pub const VTD_GSTS_RTPS: u32 = 1 << 30;
/// GSTS Queued Invalidation Enable Status (`VTD_GSTS_QIES`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GSTS_QIES: u32 = 1 << 26;
/// GSTS Interrupt Remapping Enable Status (`VTD_GSTS_IRES`).
pub const VTD_GSTS_IRES: u32 = 1 << 25;
/// GSTS Interrupt Remap Table Pointer Status (`VTD_GSTS_IRTPS`).
pub const VTD_GSTS_IRTPS: u32 = 1 << 24;
/// GSTS Compatibility Format Interrupt Status (`VTD_GSTS_CFIS`).
pub const VTD_GSTS_CFIS: u32 = 1 << 23;

/// GCMD bits that are *levels*: a GCMD write is interpreted against
/// the current GSTS (`changed = status ^ val` in QEMU's
/// `vtd_handle_gcmd_write`), so any of these left out of a write is
/// a request to turn it off. Each sits at the same bit position as
/// its GSTS status bit.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_GCMD_LEVEL_BITS: u32 = VTD_GCMD_TE | VTD_GCMD_QIE | VTD_GCMD_IRE | VTD_GCMD_CFI;
/// GCMD bits that are one-shot commands: acted on whenever they are
/// written as 1 (`if (val & VTD_GCMD_SRTP)` etc.). Their GSTS
/// positions hold *status* (RTPS, WBFS, IRTPS) that must never be
/// echoed back, or the write would re-latch a table pointer.
#[cfg(test)]
pub const VTD_GCMD_ONE_SHOT_BITS: u32 = VTD_GCMD_SRTP | VTD_GCMD_WBF | VTD_GCMD_SIRTP;

/// IRTA Extended Interrupt Mode Enable (`VTD_IRTA_EIME`).
#[cfg(test)]
pub const VTD_IRTA_EIME: u64 = 1 << 11;
/// IRTA size field (`VTD_IRTA_SIZE_MASK`): the table holds
/// `2^(S + 1)` entries (`vtd_interrupt_remap_table_setup`).
pub const VTD_IRTA_SIZE_MASK: u64 = 0xf;
/// Bytes per IRTE (`union VTD_IR_TableEntry`: two `uint64_t`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_IRTE_BYTES: u64 = 16;

/// IQA Descriptor Width bit: set selects 256-bit descriptors
/// (`VTD_IQA_DW_MASK`). WolfOS uses 128-bit descriptors only.
#[cfg(test)]
pub const VTD_IQA_DW: u64 = 1 << 11;
/// IQA Queue Size field (`VTD_IQA_QS`): `2^(QS + 8)` 128-bit entries.
pub const VTD_IQA_QS_MASK: u64 = 0x7;
/// Bytes per 128-bit invalidation descriptor.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_QI_DESCRIPTOR_BYTES: u64 = 16;

/// Invalidation descriptor types (`VTD_INV_DESC_*`).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_CC: u64 = 0x1;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IOTLB: u64 = 0x2;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IEC: u64 = 0x4;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_WAIT: u64 = 0x5;
/// IEC descriptor granularity: set = index-selective, clear = global
/// (`vtd_iec_notify_all(s, !inv_desc->iec.granularity, ...)`).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_INV_DESC_IEC_INDEXED: u64 = 1 << 4;
/// Wait descriptor Status Write (`VTD_INV_DESC_WAIT_SW`). QEMU 8.2.2
/// asserts that SW and IF are never both set, so WolfOS sets SW only.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_WAIT_SW: u64 = 1 << 5;

/// Context-cache descriptor granularity field (`VTD_INV_DESC_CC_G`),
/// its global value (`VTD_INV_DESC_CC_GLOBAL`) and the reserved bits
/// QEMU refuses in the low quadword (`VTD_INV_DESC_CC_RSVD`; the high
/// quadword must be zero).
#[cfg(test)]
pub const VTD_INV_DESC_CC_G: u64 = 3 << 4;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const VTD_INV_DESC_CC_GLOBAL: u64 = 1 << 4;
/// Device-selective granularity (`VTD_INV_DESC_CC_DEVICE`, 11b at 5:4),
/// with the domain id at 31:16 (`VTD_INV_DESC_CC_DID`), the source id
/// at 47:32 (`VTD_INV_DESC_CC_SID`) and the function mask at 49:48
/// (`VTD_INV_DESC_CC_FM`). Cross-checked against Linux v6.12
/// `QI_CC_DID`/`QI_CC_SID`/`QI_CC_FM`/`QI_CC_GRAN` and FreeBSD 14.1
/// `DMAR_IQ_DESCR_CTX_DEV`/`_DID`/`_SRC`/`_FM` (ADR-0173).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_CC_DEVICE: u64 = 3 << 4;
#[cfg(test)]
pub const VTD_INV_DESC_CC_RSVD: u64 = 0xfffc_0000_0000_ffc0;

/// IOTLB descriptor granularity field (`VTD_INV_DESC_IOTLB_G`) and
/// its domain-selective value (`VTD_INV_DESC_IOTLB_DOMAIN`).
#[cfg(test)]
pub const VTD_INV_DESC_IOTLB_G: u64 = 3 << 4;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IOTLB_DOMAIN: u64 = 2 << 4;
/// IOTLB descriptor domain id position (`VTD_INV_DESC_IOTLB_DID`:
/// bits 31:16 of the low quadword).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IOTLB_DID_SHIFT: u32 = 16;
/// IOTLB descriptor drain-reads and drain-writes bits. QEMU does not
/// decode them but leaves them outside `VTD_INV_DESC_IOTLB_RSVD_LO`;
/// the positions are Linux v6.12's `QI_IOTLB_DR` (bit 7) and
/// `QI_IOTLB_DW` (bit 6) in `drivers/iommu/intel/iommu.h`.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IOTLB_DR: u64 = 1 << 7;
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_INV_DESC_IOTLB_DW: u64 = 1 << 6;
/// Reserved bits QEMU refuses in an IOTLB descriptor
/// (`VTD_INV_DESC_IOTLB_RSVD_LO`, `VTD_INV_DESC_IOTLB_RSVD_HI`).
#[cfg(test)]
pub const VTD_INV_DESC_IOTLB_RSVD_LO: u64 = 0xffff_ffff_0000_f100;
#[cfg(test)]
pub const VTD_INV_DESC_IOTLB_RSVD_HI: u64 = 0xf80;

/// Why an encoding was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub enum VtdIrEncodingError {
    /// Address zero, unaligned, or beyond the unit's address width.
    InvalidAddress,
    /// Table or queue size not representable.
    InvalidSize,
    /// Vector below 0x20 (exceptions) or 0xff (spurious).
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    InvalidVector,
    /// Index beyond the table, or a GCMD request mixing bit kinds.
    InvalidField,
}

/// A GCMD value that changes exactly one level bit (set or clear)
/// and keeps every other level bit as GSTS reports it, with no
/// one-shot command. `bit` must be one of TE, QIE, IRE.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_gcmd_level(gsts: u32, bit: u32, on: bool) -> Result<u32, VtdIrEncodingError> {
    if bit != VTD_GCMD_TE && bit != VTD_GCMD_QIE && bit != VTD_GCMD_IRE {
        return Err(VtdIrEncodingError::InvalidField);
    }
    let kept = gsts & VTD_GCMD_LEVEL_BITS;
    Ok(if on { kept | bit } else { kept & !bit })
}

/// A GCMD value issuing exactly one one-shot command (SRTP, WBF or
/// SIRTP) while keeping every level bit as GSTS reports it.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_gcmd_one_shot(gsts: u32, command: u32) -> Result<u32, VtdIrEncodingError> {
    if command != VTD_GCMD_SRTP && command != VTD_GCMD_WBF && command != VTD_GCMD_SIRTP {
        return Err(VtdIrEncodingError::InvalidField);
    }
    Ok((gsts & VTD_GCMD_LEVEL_BITS) | command)
}

#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
const fn address_ok(address: u64, alignment: u64, address_width: u8) -> bool {
    address != 0
        && address % alignment == 0
        && address_width >= 12
        && address_width <= 64
        && (address_width == 64 || address >> address_width == 0)
}

/// IRTA value for a table of `2^(size_field + 1)` entries at
/// `table`, in xAPIC mode (EIME clear). The table must be aligned to
/// its own size (at least 4 KiB) and inside the unit's address width.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_irta(table: u64, size_field: u8, address_width: u8) -> Result<u64, VtdIrEncodingError> {
    if size_field as u64 > VTD_IRTA_SIZE_MASK {
        return Err(VtdIrEncodingError::InvalidSize);
    }
    let bytes = vtd_irta_entries(size_field) * VTD_IRTE_BYTES;
    let alignment = if bytes > 4096 { bytes } else { 4096 };
    if !address_ok(table, alignment, address_width) {
        return Err(VtdIrEncodingError::InvalidAddress);
    }
    Ok(table | size_field as u64)
}

/// Entries described by an IRTA size field.
pub const fn vtd_irta_entries(size_field: u8) -> u64 {
    1u64 << ((size_field as u64 & VTD_IRTA_SIZE_MASK) + 1)
}

/// Delivery of a remapped interrupt. Only the modes WolfOS uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub enum VtdIrDelivery {
    /// Fixed delivery to one physical xAPIC ID, edge triggered.
    FixedPhysicalEdge { apic_id: u8 },
}

/// Source-ID verification for an IRTE (`VTD_SVT_*`, `VTD_SQ_*`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub enum VtdIrSourceCheck {
    /// SVT=1, SQ=0: the requester ID must match all 16 bits.
    Exact { requester_id: u16 },
}

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_PRESENT: u64 = 1 << 0;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_VECTOR_SHIFT: u32 = 16;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_DEST_SHIFT: u32 = 32;
/// xAPIC destination sits in bits 15:8 of the 32-bit Destination ID
/// field when EIME is clear (`VTD_IR_APIC_DEST_MASK` 0xff00).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_XAPIC_DEST_SHIFT: u32 = IRTE_DEST_SHIFT + 8;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_SVT_SHIFT: u32 = 18;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_SQ_SHIFT: u32 = 16;
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
const IRTE_SVT_ALL: u64 = 0x1;
/// Low-qword reserved fields QEMU faults on: bits 14:12 and 31:24.
#[cfg(test)]
const IRTE_LOW_RESERVED: u64 = (0x7 << 12) | (0xff << 24);
/// High-qword reserved field: bits 63:20.
#[cfg(test)]
const IRTE_HIGH_RESERVED: u64 = !0xf_ffff;

/// A present, remappable-format IRTE: fault reporting on (FPD
/// clear), physical destination mode, no redirection hint, edge
/// trigger, fixed delivery, IRTE mode 0 (remapped, not posted).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_irte(
    vector: u8,
    delivery: VtdIrDelivery,
    source: VtdIrSourceCheck,
) -> Result<[u64; 2], VtdIrEncodingError> {
    if vector < 0x20 || vector == 0xff {
        return Err(VtdIrEncodingError::InvalidVector);
    }
    let VtdIrDelivery::FixedPhysicalEdge { apic_id } = delivery;
    let VtdIrSourceCheck::Exact { requester_id } = source;
    let low = IRTE_PRESENT
        | ((vector as u64) << IRTE_VECTOR_SHIFT)
        | ((apic_id as u64) << IRTE_XAPIC_DEST_SHIFT);
    let high = requester_id as u64 | (IRTE_SVT_ALL << IRTE_SVT_SHIFT) | (0 << IRTE_SQ_SHIFT);
    Ok([low, high])
}

/// Read back an IRTE and confirm it is exactly what [`vtd_irte`]
/// would write for these parameters. Exact equality also proves the
/// reserved fields are clear, because [`vtd_irte`] never sets them.
#[cfg(test)]
pub fn vtd_irte_matches(
    entry: [u64; 2],
    vector: u8,
    delivery: VtdIrDelivery,
    source: VtdIrSourceCheck,
) -> bool {
    vtd_irte(vector, delivery, source) == Ok(entry)
}

/// A non-present IRTE: an interrupt naming this index faults.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const VTD_IRTE_NOT_PRESENT: [u64; 2] = [0, 0];

/// Remappable-format MSI address and data for `index` (`union
/// VTD_IR_MSIAddress`): 0xFEE in bits 31:20, index[14:0] in 19:5,
/// interrupt format 1 in bit 4, sub-handle valid in bit 3,
/// index[15] in bit 2. With SHV set the data word is the sub-handle,
/// which WolfOS keeps at 0, so the data word is 0.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_remapped_msi(index: u16) -> (u32, u32) {
    (msi_address::remappable(index), 0)
}

#[allow(dead_code)]
#[cfg(test)]
#[path = "msi_address.rs"]
mod msi_address;
// Only the remapped-MSI encoder above uses it.
#[cfg(all(not(test), feature = "qemu-iommu-smoke"))]
use crate::msi_address;

/// IQA value for a 128-bit-descriptor queue of `2^(qs + 8)` entries
/// at `queue`. The queue must be aligned to its size (at least
/// 4 KiB) and inside the unit's address width.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_iqa(queue: u64, qs: u8, address_width: u8) -> Result<u64, VtdIrEncodingError> {
    if qs as u64 > VTD_IQA_QS_MASK {
        return Err(VtdIrEncodingError::InvalidSize);
    }
    let bytes = vtd_iqa_entries(qs) * VTD_QI_DESCRIPTOR_BYTES;
    if !address_ok(queue, bytes, address_width) {
        return Err(VtdIrEncodingError::InvalidAddress);
    }
    Ok(queue | qs as u64)
}

/// Entries in a 128-bit-descriptor queue for a QS value.
pub const fn vtd_iqa_entries(qs: u8) -> u64 {
    1u64 << ((qs as u64 & VTD_IQA_QS_MASK) + 8)
}

/// IQT/IQH value naming descriptor slot `index` in a 128-bit queue
/// of `entries` slots (`VTD_IQT_QT`: bits 18:4).
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_queue_offset(index: u64, entries: u64) -> Result<u64, VtdIrEncodingError> {
    if index >= entries || entries > 0x8000 {
        return Err(VtdIrEncodingError::InvalidField);
    }
    Ok(index << 4)
}

/// Global interrupt-entry-cache invalidation descriptor.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_iec_global() -> [u64; 2] {
    [VTD_INV_DESC_IEC, 0]
}

/// Index-selective IEC invalidation of `2^mask_log2` entries
/// starting at `index` (index in bits 47:32, mask in 31:27).
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_iec_indexed(index: u16, mask_log2: u8) -> Result<[u64; 2], VtdIrEncodingError> {
    if mask_log2 > 16 || (mask_log2 < 16 && index as u64 % (1u64 << mask_log2) != 0) {
        return Err(VtdIrEncodingError::InvalidField);
    }
    Ok([
        VTD_INV_DESC_IEC | VTD_INV_DESC_IEC_INDEXED | ((mask_log2 as u64) << 27) | ((index as u64) << 32),
        0,
    ])
}

/// Global context-cache invalidation descriptor.
#[cfg(any(test, feature = "qemu-iommu-smoke"))]
pub const fn vtd_cc_global() -> [u64; 2] {
    [VTD_INV_DESC_CC | VTD_INV_DESC_CC_GLOBAL, 0]
}

/// Device-selective context-cache invalidation of the one function
/// `source_id` (bus << 8 | device << 3 | function; function mask 0)
/// in `domain` (ADR-0173). Domain id 0 is refused: WolfOS never leases
/// it.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_cc_device(domain: u16, source_id: u16) -> Result<[u64; 2], VtdIrEncodingError> {
    if domain == 0 {
        return Err(VtdIrEncodingError::InvalidField);
    }
    Ok([
        VTD_INV_DESC_CC
            | VTD_INV_DESC_CC_DEVICE
            | ((domain as u64) << 16)
            | ((source_id as u64) << 32),
        0,
    ])
}

/// Domain-selective IOTLB invalidation descriptor for `domain`,
/// asking the unit to drain pending DMA reads and/or writes first.
/// Domain id 0 is refused: WolfOS never leases it.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_iotlb_domain(
    domain: u16,
    drain_reads: bool,
    drain_writes: bool,
) -> Result<[u64; 2], VtdIrEncodingError> {
    if domain == 0 {
        return Err(VtdIrEncodingError::InvalidField);
    }
    let mut low = VTD_INV_DESC_IOTLB
        | VTD_INV_DESC_IOTLB_DOMAIN
        | ((domain as u64) << VTD_INV_DESC_IOTLB_DID_SHIFT);
    if drain_reads {
        low |= VTD_INV_DESC_IOTLB_DR;
    }
    if drain_writes {
        low |= VTD_INV_DESC_IOTLB_DW;
    }
    Ok([low, 0])
}

/// Invalidation wait descriptor that writes `data` to the 4-byte
/// aligned `status` address when every earlier descriptor completed.
#[cfg(any(test, feature = "qemu-iommu-smoke", feature = "nvme-iommu-smoke"))]
pub const fn vtd_wait_status(status: u64, data: u32, address_width: u8) -> Result<[u64; 2], VtdIrEncodingError> {
    if !address_ok(status, 4, address_width) {
        return Err(VtdIrEncodingError::InvalidAddress);
    }
    Ok([VTD_INV_DESC_WAIT | VTD_INV_DESC_WAIT_SW | ((data as u64) << 32), status])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QEMU's `VTD_INV_DESC_TYPE`: bits 11:9 extend bits 3:0.
    fn descriptor_type(low: u64) -> u64 {
        ((low >> 5) & 0x70) | (low & 0xf)
    }

    #[test]
    fn global_context_cache_descriptor_matches_qemu_and_linux() {
        let [low, high] = vtd_cc_global();
        assert_eq!([low, high], [0x11, 0]);
        // QEMU `vtd_process_context_cache_desc`: no reserved bit, high
        // quadword zero, granularity global.
        assert_eq!(descriptor_type(low), VTD_INV_DESC_CC);
        assert_eq!(low & VTD_INV_DESC_CC_RSVD, 0);
        assert_eq!(low & VTD_INV_DESC_CC_G, VTD_INV_DESC_CC_GLOBAL);
        // Linux `QI_CC_TYPE | QI_CC_GRAN(DMA_CCMD_GLOBAL_INVL)`:
        // 0x1 | ((1 << 61) >> (61 - 4)).
        assert_eq!(low, 0x1 | ((1u64 << 61) >> 57));
    }

    #[test]
    fn device_context_cache_descriptor_matches_qemu_linux_and_freebsd() {
        // 00:02.0 in domain 1, and 0x41:03.1 in domain 0xffff.
        assert_eq!(vtd_cc_device(1, 0x0010), Ok([0x0000_0010_0001_0031, 0]));
        assert_eq!(vtd_cc_device(0xffff, 0x4119), Ok([0x4119_ffff_0031, 0]));
        assert_eq!(vtd_cc_device(0, 0x0010), Err(VtdIrEncodingError::InvalidField));
        let [low, high] = vtd_cc_device(0x1234, 0xbeef).unwrap();
        assert_eq!(high, 0);
        // QEMU `vtd_process_context_cache_desc`: type, no reserved bit,
        // device granularity, `VTD_INV_DESC_CC_SID(lo)` = (lo >> 32) &
        // 0xffff, `VTD_INV_DESC_CC_FM(lo)` = (lo >> 48) & 3 = 0.
        assert_eq!(descriptor_type(low), VTD_INV_DESC_CC);
        assert_eq!(low & VTD_INV_DESC_CC_RSVD, 0);
        assert_eq!(low & VTD_INV_DESC_CC_G, VTD_INV_DESC_CC_DEVICE);
        assert_eq!((low >> 32) & 0xffff, 0xbeef);
        assert_eq!((low >> 48) & 3, 0);
        assert_eq!((low >> 16) & 0xffff, 0x1234);
        // Linux `QI_CC_FM(0) | QI_CC_SID(sid) | QI_CC_DID(did) |
        // QI_CC_GRAN(DMA_CCMD_DEVICE_INVL) | QI_CC_TYPE`.
        assert_eq!(low, (0xbeef_u64 << 32) | (0x1234_u64 << 16) | ((3u64 << 61) >> 57) | 0x1);
        // FreeBSD `DMAR_IQ_DESCR_CTX_INV | DMAR_IQ_DESCR_CTX_DEV |
        // DMAR_IQ_DESCR_CTX_DID(did) | DMAR_IQ_DESCR_CTX_SRC(sid)`.
        assert_eq!(low, 0x1 | (0x3 << 4) | (0x1234_u64 << 16) | (0xbeef_u64 << 32));
    }

    #[test]
    fn domain_iotlb_descriptor_matches_qemu_and_linux() {
        assert_eq!(vtd_iotlb_domain(5, false, false), Ok([0x0005_0022, 0]));
        assert_eq!(vtd_iotlb_domain(0xffff, true, true), Ok([0xffff_00e2, 0]));
        assert_eq!(vtd_iotlb_domain(1, true, false), Ok([0x0001_00a2, 0]));
        assert_eq!(vtd_iotlb_domain(1, false, true), Ok([0x0001_0062, 0]));
        assert_eq!(vtd_iotlb_domain(0, false, false), Err(VtdIrEncodingError::InvalidField));
        for domain in [1u16, 2, 0x80, 0x1234, 0xffff] {
            for (reads, writes) in [(false, false), (true, false), (false, true), (true, true)] {
                let [low, high] = vtd_iotlb_domain(domain, reads, writes).unwrap();
                // QEMU's `vtd_process_iotlb_desc` accepts it as domain-selective
                // for exactly this id.
                assert_eq!(descriptor_type(low), VTD_INV_DESC_IOTLB);
                assert_eq!(low & VTD_INV_DESC_IOTLB_RSVD_LO, 0);
                assert_eq!(high & VTD_INV_DESC_IOTLB_RSVD_HI, 0);
                assert_eq!(low & VTD_INV_DESC_IOTLB_G, VTD_INV_DESC_IOTLB_DOMAIN);
                assert_eq!((low >> 16) & 0xffff, u64::from(domain));
                // Linux `qi_flush_iotlb` bits: DR 7, DW 6, granularity
                // `DMA_TLB_DSI_FLUSH >> (60 - 4)` = 2 << 4.
                assert_eq!(low & (1 << 7) != 0, reads);
                assert_eq!(low & (1 << 6) != 0, writes);
                assert_eq!(low & (3 << 4), (2u64 << 60) >> 56);
            }
        }
    }

    #[test]
    fn gcmd_writes_keep_levels_and_never_echo_status() {
        // GSTS with TE, RTPS, QIES, IRTPS and an unrelated status bit.
        let gsts = VTD_GSTS_TES | VTD_GSTS_RTPS | VTD_GSTS_QIES | VTD_GSTS_IRTPS | (1 << 27);
        assert_eq!(vtd_gcmd_level(gsts, VTD_GCMD_IRE, true), Ok(VTD_GCMD_TE | VTD_GCMD_QIE | VTD_GCMD_IRE));
        assert_eq!(vtd_gcmd_level(gsts, VTD_GCMD_TE, false), Ok(VTD_GCMD_QIE));
        assert_eq!(vtd_gcmd_one_shot(gsts, VTD_GCMD_SIRTP), Ok(VTD_GCMD_TE | VTD_GCMD_QIE | VTD_GCMD_SIRTP));
        assert_eq!(vtd_gcmd_one_shot(0, VTD_GCMD_SRTP), Ok(VTD_GCMD_SRTP));
        // Mixing kinds, or asking for CFI, is refused.
        assert!(vtd_gcmd_level(gsts, VTD_GCMD_SIRTP, true).is_err());
        assert!(vtd_gcmd_level(gsts, VTD_GCMD_CFI, true).is_err());
        assert!(vtd_gcmd_one_shot(gsts, VTD_GCMD_IRE).is_err());
        assert!(vtd_gcmd_one_shot(gsts, VTD_GCMD_SRTP | VTD_GCMD_SIRTP).is_err());
        // Status and command bits line up as QEMU defines them.
        assert_eq!(VTD_GCMD_LEVEL_BITS, 0x8680_0000);
        assert_eq!(VTD_GCMD_ONE_SHOT_BITS, 0x4900_0000);
        assert_eq!(VTD_GCMD_LEVEL_BITS & VTD_GCMD_ONE_SHOT_BITS, 0);
        for (command, status) in [
            (VTD_GCMD_TE, VTD_GSTS_TES),
            (VTD_GCMD_SRTP, VTD_GSTS_RTPS),
            (VTD_GCMD_QIE, VTD_GSTS_QIES),
            (VTD_GCMD_IRE, VTD_GSTS_IRES),
            (VTD_GCMD_SIRTP, VTD_GSTS_IRTPS),
            (VTD_GCMD_CFI, VTD_GSTS_CFIS),
        ] {
            assert_eq!(command, status);
        }
    }

    #[test]
    fn irta_encodes_aligned_table_and_size() {
        assert_eq!(vtd_irta_entries(0), 2);
        assert_eq!(vtd_irta_entries(7), 256);
        assert_eq!(vtd_irta_entries(15), 65536);
        // 256 entries = 4 KiB.
        assert_eq!(vtd_irta(0x7_0000, 7, 39), Ok(0x7_0007));
        // 65536 entries = 1 MiB: needs 1 MiB alignment.
        assert_eq!(vtd_irta(0x10_0000, 15, 39), Ok(0x10_000f));
        assert_eq!(vtd_irta(0x8_0000, 15, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_irta(0x7_0800, 0, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_irta(0, 7, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_irta(1 << 39, 7, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_irta((1 << 39) - 4096, 7, 39), Ok(((1 << 39) - 4096) | 7));
        assert_eq!(vtd_irta(0x7_0000, 16, 39), Err(VtdIrEncodingError::InvalidSize));
        assert_eq!(vtd_irta(0x7_0000, 7, 11), Err(VtdIrEncodingError::InvalidAddress));
        // EIME stays clear: xAPIC mode only.
        assert_eq!(vtd_irta(0x7_0000, 7, 39).unwrap() & VTD_IRTA_EIME, 0);
    }

    #[test]
    fn irte_places_every_field_where_qemu_reads_it() {
        let entry = vtd_irte(
            0x41,
            VtdIrDelivery::FixedPhysicalEdge { apic_id: 3 },
            VtdIrSourceCheck::Exact { requester_id: 0x0010 },
        )
        .unwrap();
        // present=1, FPD=0, DM=0, RH=0, TM=0, DLM=0, IM=0,
        // vector=0x41 at 23:16, xAPIC ID 3 at 47:40.
        assert_eq!(entry[0], 0x0000_0300_0041_0001);
        // source id 0x10, SQ=0 at 17:16, SVT=1 at 19:18.
        assert_eq!(entry[1], 0x0000_0000_0004_0010);
        // Decoded the way vtd_remap_irq_get does without EIME.
        let dest_id = entry[0] >> 32;
        assert_eq!((dest_id & 0xff00) >> 8, 3);
        assert_eq!((entry[0] >> 16) & 0xff, 0x41);
        assert_eq!(entry[0] & 1, 1);
        assert_eq!((entry[0] >> 15) & 1, 0);
        assert_eq!(entry[1] & 0xffff, 0x10);
        assert_eq!((entry[1] >> 18) & 3, 1);
        assert_eq!((entry[1] >> 16) & 3, 0);
        assert_eq!(entry[0] & IRTE_LOW_RESERVED, 0);
        assert_eq!(entry[1] & IRTE_HIGH_RESERVED, 0);
        let max = vtd_irte(
            0xfe,
            VtdIrDelivery::FixedPhysicalEdge { apic_id: 0xff },
            VtdIrSourceCheck::Exact { requester_id: 0xffff },
        )
        .unwrap();
        assert_eq!(max, [0x0000_ff00_00fe_0001, 0x0000_0000_0004_ffff]);
        for vector in [0x00, 0x1f, 0xff] {
            assert_eq!(
                vtd_irte(vector, VtdIrDelivery::FixedPhysicalEdge { apic_id: 0 }, VtdIrSourceCheck::Exact { requester_id: 0 }),
                Err(VtdIrEncodingError::InvalidVector)
            );
        }
        assert_eq!(VTD_IRTE_NOT_PRESENT[0] & 1, 0);
    }

    #[test]
    fn irte_readback_must_match_exactly() {
        let delivery = VtdIrDelivery::FixedPhysicalEdge { apic_id: 1 };
        let source = VtdIrSourceCheck::Exact { requester_id: 0x18 };
        let entry = vtd_irte(0x50, delivery, source).unwrap();
        assert!(vtd_irte_matches(entry, 0x50, delivery, source));
        assert!(!vtd_irte_matches(entry, 0x51, delivery, source));
        assert!(!vtd_irte_matches(entry, 0x50, VtdIrDelivery::FixedPhysicalEdge { apic_id: 2 }, source));
        assert!(!vtd_irte_matches(entry, 0x50, delivery, VtdIrSourceCheck::Exact { requester_id: 0x19 }));
        for flip in [1u64 << 1, 1 << 2, 1 << 4, 1 << 12, 1 << 15, 1 << 24, 1 << 63] {
            assert!(!vtd_irte_matches([entry[0] ^ flip, entry[1]], 0x50, delivery, source));
        }
        for flip in [1u64 << 16, 1 << 19, 1 << 20, 1 << 63] {
            assert!(!vtd_irte_matches([entry[0], entry[1] ^ flip], 0x50, delivery, source));
        }
        assert!(!vtd_irte_matches(VTD_IRTE_NOT_PRESENT, 0x50, delivery, source));
    }

    #[test]
    fn remapped_msi_address_splits_the_index_like_qemu() {
        // Decode as vtd_interrupt_remap_msi does.
        for index in [0u16, 1, 0x7fff, 0x8000, 0xabcd, 0xffff] {
            let (address, data) = vtd_remapped_msi(index);
            assert_eq!(data, 0);
            assert_eq!(address >> 20, 0xfee);
            assert_eq!((address >> 4) & 1, 1, "remappable format");
            assert_eq!((address >> 3) & 1, 1, "sub-handle valid");
            let decoded = (((address >> 2) & 1) << 15) | ((address >> 5) & 0x7fff);
            assert_eq!(decoded as u16, index);
            assert_eq!(address & 0x3, 0);
        }
        assert_eq!(vtd_remapped_msi(0).0, 0xfee0_0018);
        assert_eq!(vtd_remapped_msi(1).0, 0xfee0_0038);
        assert_eq!(vtd_remapped_msi(0x8000).0, 0xfee0_001c);
    }

    #[test]
    fn queue_registers_and_descriptors_encode_per_qemu() {
        assert_eq!(vtd_iqa_entries(0), 256);
        assert_eq!(vtd_iqa(0x9_0000, 0, 39), Ok(0x9_0000));
        assert_eq!(vtd_iqa(0x9_0000, 0, 39).unwrap() & VTD_IQA_DW, 0);
        assert_eq!(vtd_iqa(0x10_0000, 4, 39), Ok(0x10_0004));
        // 4096 entries * 16 bytes = 64 KiB alignment.
        assert_eq!(vtd_iqa(0x9_1000, 4, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_iqa(0x9_0000, 8, 39), Err(VtdIrEncodingError::InvalidSize));
        assert_eq!(vtd_queue_offset(0, 256), Ok(0));
        assert_eq!(vtd_queue_offset(2, 256), Ok(0x20));
        assert_eq!(vtd_queue_offset(256, 256), Err(VtdIrEncodingError::InvalidField));
        // QEMU's VTD_IQT_QT (128-bit) recovers the slot.
        assert_eq!((vtd_queue_offset(255, 256).unwrap() >> 4) & 0x7fff, 255);

        let global = vtd_iec_global();
        assert_eq!(descriptor_type(global[0]), VTD_INV_DESC_IEC);
        assert_eq!(global[0] & VTD_INV_DESC_IEC_INDEXED, 0, "global granularity");
        assert_eq!(global, [0x4, 0]);
        let indexed = vtd_iec_indexed(0x20, 3).unwrap();
        assert_eq!(indexed[0], 0x0000_0020_1800_0014);
        assert_eq!(descriptor_type(indexed[0]), VTD_INV_DESC_IEC);
        // Master's reserved mask for IEC descriptors stays clear.
        assert_eq!(indexed[0] & 0xffff_0000_07ff_f1e0, 0);
        assert_eq!(vtd_iec_indexed(0x21, 3), Err(VtdIrEncodingError::InvalidField));
        assert_eq!(vtd_iec_indexed(0, 17), Err(VtdIrEncodingError::InvalidField));
        assert!(vtd_iec_indexed(0, 16).is_ok());

        let wait = vtd_wait_status(0xa_0040, 0x5a5a_0001, 39).unwrap();
        assert_eq!(wait, [0x5a5a_0001_0000_0025, 0xa_0040]);
        assert_eq!(descriptor_type(wait[0]), VTD_INV_DESC_WAIT);
        // v8.2.2 reserved low mask 0xffffff80 and high mask 3 stay clear;
        // master's 0xfffff100 (plus bit 7) too. IF (bit 4) is never set.
        assert_eq!(wait[0] & 0xffff_ff80, 0);
        assert_eq!(wait[0] & (1 << 4), 0);
        assert_eq!(wait[1] & 3, 0);
        assert_eq!(vtd_wait_status(0xa_0042, 1, 39), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_wait_status(1 << 39, 1, 39), Err(VtdIrEncodingError::InvalidAddress));
        // Address widths outside 12..=64 are refused, not shifted.
        assert_eq!(vtd_wait_status(4, 1, 11), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_wait_status(4, 1, 65), Err(VtdIrEncodingError::InvalidAddress));
        assert_eq!(vtd_wait_status(4, 1, 64), Ok([0x0000_0001_0000_0025, 4]));
    }
}
