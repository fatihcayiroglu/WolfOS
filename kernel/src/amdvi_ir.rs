//! AMD-Vi interrupt-remapping encodings (ADR-0174). Pure functions
//! only: nothing here touches a register or memory. A runtime producer
//! that writes these values must still prove each one by readback.
//!
//! AMD's IOMMU specification (publication 48882) cannot be fetched
//! from this environment, so every field below is taken only where two
//! independent implementations agree, read from the project reference
//! set (`wolfos/refs`, SHA-256 sums recorded there and in ADR-0174):
//!
//! - QEMU v8.2.2, the emulator CI runs: `hw/i386/amd_iommu.h`
//!   (`AMDVI_IR_*`, `AMDVI_IRTE_OFFSET`, `union irte`,
//!   `AMDVI_CMD_INVAL_INTR_TABLE`, `AMDVI_MMIO_CONTROL_GAEN`,
//!   `AMDVI_DTE_UPPER_QUAD_RESERVED`) and `hw/i386/amd_iommu.c`
//!   (`amdvi_get_irte`, `amdvi_int_remap_legacy`,
//!   `__amdvi_int_remap_msi`, `amdvi_int_remap_msi`,
//!   `amdvi_inval_inttable`);
//! - Linux v6.12, a production driver: `amd_iommu_types.h`
//!   (`DTE_IRQ_*`, `DTE_INTTAB*`, `union irte`, `CMD_INV_IRT`,
//!   `DEV_ENTRY_*_PASS`, `CONTROL_GA_EN`) and `iommu.c`
//!   (`set_dte_irq_entry`, `build_inv_irt`, `irte_prepare`,
//!   `irte_deactivate`, `fill_msi_msg`).
//!
//! Where the two differ, WolfOS uses only the value both treat the
//! same way: the pass-through bits (NMI, INIT, ExtInt, LINT0/1) stay
//! clear (Linux reads them in quadword 2, QEMU in quadword 3, and
//! QEMU refuses any nonzero quadword 3), and IRTE bit 7 stays clear
//! (Linux reserves it, QEMU refuses it as guest mode). Only the
//! legacy 32-bit IRTE format with guest virtual APIC disabled is
//! encoded. Nothing here was inferred from capability values seen at
//! run time.

/// DTE quadword 2 bit 0, interrupt map valid (`DTE_IRQ_REMAP_ENABLE`,
/// `AMDVI_IR_REMAP_ENABLE`). Clear means the unit forwards interrupts
/// untranslated (QEMU `amdvi_int_remap_msi` copies the message).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_IV: u64 = 1;
/// DTE quadword 2 bits 4:1, interrupt table length: `2^n` entries
/// (`DTE_INTTABLEN_MASK`, `DTE_INTTABLEN_VALUE << 1`).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_INTTABLEN_SHIFT: u32 = 1;
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_INTTABLEN_MASK: u64 = 0xf << AMDVI_DTE2_INTTABLEN_SHIFT;
/// DTE quadword 2 interrupt table root. Linux masks bits 51:6
/// (`DTE_IRQ_PHYS_ADDR_MASK` = `GENMASK_ULL(51, 6)`) but QEMU reads
/// only bits 50:6 (`AMDVI_IR_PHYS_ADDR_MASK` = `((1 << 45) - 1) << 6`),
/// so WolfOS uses the bits both read and refuses a root above bit 50.
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_IRT_ROOT_MASK: u64 = ((1u64 << 45) - 1) << 6;
/// DTE quadword 2 bits 61:60, interrupt control
/// (`DTE_IRQ_REMAP_INTCTL_MASK`, `AMDVI_IR_INTCTL_SHIFT`).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_INTCTL_SHIFT: u32 = 60;
#[cfg(test)]
pub const AMDVI_DTE2_INTCTL_MASK: u64 = 3 << AMDVI_DTE2_INTCTL_SHIFT;
/// Interrupt control "remap through the table"
/// (`DTE_IRQ_REMAP_INTCTL`, `AMDVI_IR_INTCTL_REMAP`).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_DTE2_INTCTL_REMAP: u64 = 2 << AMDVI_DTE2_INTCTL_SHIFT;
/// Pass-through bits Linux places in quadword 2 (`DEV_ENTRY_INIT_PASS`
/// 0xb8, `_EINT_PASS` 0xb9, `_NMI_PASS` 0xba, `_LINT0_PASS` 0xbe,
/// `_LINT1_PASS` 0xbf). WolfOS never sets them.
#[cfg(test)]
pub const AMDVI_DTE2_PASS_BITS: u64 = (1 << 56) | (1 << 57) | (1 << 58) | (1 << 62) | (1 << 63);
/// Bits QEMU refuses in quadword 2 (`AMDVI_DTE_UPPER_QUAD_RESERVED`).
#[cfg(test)]
pub const AMDVI_DTE2_QEMU_RESERVED: u64 = 0x08f0_0000_0000_0000;
/// Interrupt table root alignment (`DTE_INTTAB_ALIGNMENT`; QEMU's mask
/// only needs 64, Linux allocates at 128, so WolfOS requires 128).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_IRT_ALIGNMENT: u64 = 128;
/// Largest table length field WolfOS encodes: Linux v6.12 states that
/// AMD IOMMU hardware supports only 512 IRTEs (`DTE_INTTABLEN_VALUE`
/// 9, `MAX_IRQS_PER_TABLE`).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_IRT_MAX_LEN_FIELD: u8 = 9;
/// Bytes per legacy IRTE (`union irte` is one `u32`; QEMU's
/// `amdvi_get_irte` reads at `index << 2`).
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const AMDVI_IRTE_BYTES: u64 = 4;

/// Legacy IRTE fields (`union irte` in both sources): valid bit 0,
/// no-fault bit 1, interrupt type bits 4:2, request EOI bit 5,
/// destination mode bit 6, bit 7 (Linux reserved, QEMU guest mode),
/// destination bits 15:8, vector bits 23:16, reserved bits 31:24.
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const AMDVI_IRTE_VALID: u32 = 1;
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const AMDVI_IRTE_DEST_SHIFT: u32 = 8;
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const AMDVI_IRTE_VECTOR_SHIFT: u32 = 16;
/// Every IRTE bit WolfOS ever sets: valid, destination, vector. Fixed
/// delivery (type 0), no suppress-fault, no request EOI, physical
/// destination mode, bit 7 and bits 31:24 clear.
#[cfg(test)]
pub const AMDVI_IRTE_WOLFOS_BITS: u32 = AMDVI_IRTE_VALID | (0xff << 8) | (0xff << 16);

/// MSI data bits 10:0 select the IRTE (`AMDVI_IRTE_OFFSET` 0x7ff;
/// Linux `fill_msi_msg` sets the data to the index).
#[cfg(test)]
pub const AMDVI_MSI_INDEX_MASK: u32 = 0x7ff;
/// MSI address Linux programs (`X86_MSI_BASE_ADDRESS_LOW`, high 0):
/// the start of the window QEMU accepts (`AMDVI_INT_ADDR_FIRST`),
/// with destination-mode bit 2 clear (QEMU refuses it set).
pub const AMDVI_MSI_ADDRESS: u64 = msi_address::MSI_ADDRESS_BASE as u64;
const _: () = assert!(AMDVI_MSI_ADDRESS & 0b100 == 0, "destination mode must be physical");

// The one MSI address encoder (ADR-0202), shared with msi_layout,
// hpet_timer_plan and the VT-d layouts.
#[cfg(test)]
#[path = "msi_address.rs"]
mod msi_address;
#[cfg(not(test))]
use crate::msi_address;
/// A compatibility-format (non-remappable) MSI to one xAPIC; the AMD-Vi
/// smoke uses it to show that such a message is dropped by the blocking
/// table. Only that smoke sends one.
#[cfg(feature = "qemu-amdvi-smoke")]
pub(crate) use msi_address::fixed_physical as compat_msi;
/// QEMU reads the delivery mode from MSI data bits 10:8, which overlap
/// the index; only fixed (0) and arbitrated (1) are remapped. WolfOS
/// keeps those bits zero, so it uses indices below 256 only.
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const AMDVI_MSI_FIXED_INDEX_LIMIT: u32 = 256;

/// IRTEs in the shared blocking table (ADR-0179): the length-field-9
/// table of 512 entries (2 KiB). It covers every index a fixed or
/// arbitrated MSI can select: data bits 10:8 are the delivery mode, so
/// such an MSI's index is at most 0x1ff, and QEMU 8.2.2 reads the IRTE
/// at `(data & 0x7ff) << 2` without checking IntTabLen.
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_BLOCKING_IRT_ENTRIES: usize = 512;

/// The table is exactly 512 IRTEs, every one zero (RemapEn=0, Linux
/// `irte_deactivate`), so every MSI that selects it is target-aborted.
#[cfg(any(test, amdvi_unit))]
pub fn amdvi_blocking_irt_ok(entries: &[u32]) -> bool {
    entries.len() == AMDVI_BLOCKING_IRT_ENTRIES && entries.iter().all(|&entry| entry == AMDVI_IRTE_BLOCKED)
}

/// INVALIDATE_INTERRUPT_TABLE command opcode in quadword 0 bits 63:60
/// (`CMD_INV_IRT` 0x05 via `CMD_SET_TYPE` at `data[1]` bit 28,
/// `AMDVI_CMD_INVAL_INTR_TABLE`). Device id in bits 15:0
/// (`build_inv_irt`); QEMU refuses bits 59:16 or quadword 1 nonzero.
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const AMDVI_CMD_INVALIDATE_INTERRUPT_TABLE: u64 = 0x5 << 60;

/// Control register guest virtual APIC enable (`CONTROL_GA_EN` 17,
/// `AMDVI_MMIO_CONTROL_GAEN`). Set selects 128-bit IRTEs; the legacy
/// encodings here are only valid while it reads clear.
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const AMDVI_CONTROL_GA_ENABLE: u64 = 1 << 17;

/// Why an encoding was refused.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, amdvi_unit))]
pub enum AmdViIrEncodingError {
    /// Table root zero, unaligned or above bit 50.
    InvalidAddress,
    /// Table length field above 9.
    InvalidSize,
    /// Vector below 0x20 (exceptions) or 0xff (spurious).
    #[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
    InvalidVector,
    /// Index outside the table or outside fixed-delivery data.
    #[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
    InvalidIndex,
}

/// Entries described by a table length field.
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const fn amdvi_irt_entries(len_field: u8) -> u32 {
    1u32 << (len_field as u32 & 0xf)
}

/// Bytes a table of `2^len_field` legacy IRTEs occupies.
#[cfg(any(test, feature = "qemu-amdvi-smoke"))]
pub const fn amdvi_irt_bytes(len_field: u8) -> u64 {
    amdvi_irt_entries(len_field) as u64 * AMDVI_IRTE_BYTES
}

/// DTE quadword 2 for remapping through a legacy table of
/// `2^len_field` entries at `table`: root, length, IntCtl = remap,
/// IV = 1, every pass-through bit clear (Linux `set_dte_irq_entry`
/// composition; QEMU `amdvi_get_irte` / `__amdvi_int_remap_msi`
/// decoding).
#[cfg(any(test, amdvi_unit))]
pub const fn amdvi_dte_interrupt_quad(table: u64, len_field: u8) -> Result<u64, AmdViIrEncodingError> {
    if len_field > AMDVI_IRT_MAX_LEN_FIELD {
        return Err(AmdViIrEncodingError::InvalidSize);
    }
    if table == 0 || table % AMDVI_IRT_ALIGNMENT != 0 || table & !AMDVI_DTE2_IRT_ROOT_MASK != 0 {
        return Err(AmdViIrEncodingError::InvalidAddress);
    }
    Ok(table
        | AMDVI_DTE2_INTCTL_REMAP
        | ((len_field as u64) << AMDVI_DTE2_INTTABLEN_SHIFT)
        | AMDVI_DTE2_IV)
}

/// The fields of a DTE quadword 2 that WolfOS wrote, decoded for
/// readback: `Some((table, len_field))` only when the value is exactly
/// what [`amdvi_dte_interrupt_quad`] produces for them.
#[cfg(any(test, amdvi_unit))]
pub const fn amdvi_dte_interrupt_readback(quad: u64) -> Option<(u64, u8)> {
    let table = quad & AMDVI_DTE2_IRT_ROOT_MASK;
    let len_field = ((quad & AMDVI_DTE2_INTTABLEN_MASK) >> AMDVI_DTE2_INTTABLEN_SHIFT) as u8;
    match amdvi_dte_interrupt_quad(table, len_field) {
        Ok(expected) if expected == quad => Some((table, len_field)),
        _ => None,
    }
}

/// A valid legacy IRTE delivering `vector` with fixed delivery to the
/// xAPIC id `destination` in physical mode (Linux `irte_prepare` +
/// `irte_activate` with dest mode physical; QEMU
/// `amdvi_int_remap_legacy` accepts it).
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const fn amdvi_irte(vector: u8, destination: u8) -> Result<u32, AmdViIrEncodingError> {
    if vector < 0x20 || vector == 0xff {
        return Err(AmdViIrEncodingError::InvalidVector);
    }
    Ok(AMDVI_IRTE_VALID
        | ((destination as u32) << AMDVI_IRTE_DEST_SHIFT)
        | ((vector as u32) << AMDVI_IRTE_VECTOR_SHIFT))
}

/// An IRTE that remaps nothing: valid clear (Linux `irte_deactivate`;
/// QEMU target-aborts the request).
#[cfg(any(test, amdvi_unit))]
pub const AMDVI_IRTE_BLOCKED: u32 = 0;

/// MSI address and data that select IRTE `index` of a table of
/// `2^len_field` entries (Linux `fill_msi_msg`). The index must lie in
/// the table and below 256, so data bits 10:8 read as fixed delivery.
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const fn amdvi_remappable_msi(index: u32, len_field: u8) -> Result<(u64, u32), AmdViIrEncodingError> {
    if len_field > AMDVI_IRT_MAX_LEN_FIELD {
        return Err(AmdViIrEncodingError::InvalidSize);
    }
    if index >= amdvi_irt_entries(len_field) || index >= AMDVI_MSI_FIXED_INDEX_LIMIT {
        return Err(AmdViIrEncodingError::InvalidIndex);
    }
    Ok((AMDVI_MSI_ADDRESS, index))
}

/// INVALIDATE_INTERRUPT_TABLE for `device_id` (Linux `build_inv_irt`).
#[cfg(any(test, feature = "qemu-amdvi-smoke", protected_desktop))]
pub const fn amdvi_cmd_invalidate_interrupt_table(device_id: u16) -> [u64; 2] {
    [AMDVI_CMD_INVALIDATE_INTERRUPT_TABLE | device_id as u64, 0]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_control_reads_remap_and_the_msi_data_holds_only_the_index() {
        for len_field in 0..=AMDVI_IRT_MAX_LEN_FIELD {
            let quad = amdvi_dte_interrupt_quad(AMDVI_IRT_ALIGNMENT * 3, len_field).unwrap();
            assert_eq!(quad & AMDVI_DTE2_INTCTL_MASK, AMDVI_DTE2_INTCTL_REMAP, "{len_field}");
            let entries = amdvi_irt_entries(len_field).min(AMDVI_MSI_FIXED_INDEX_LIMIT);
            for index in [0, entries / 2, entries - 1] {
                let (_, data) = amdvi_remappable_msi(index, len_field).unwrap();
                assert_eq!((data & AMDVI_MSI_INDEX_MASK, data & !AMDVI_MSI_INDEX_MASK), (index, 0));
            }
        }
    }

    /// QEMU `__amdvi_int_remap_msi` + `amdvi_get_irte` decoding of a
    /// DTE quadword 2 and an MSI: (IV, IntCtl, IRT root, IRTE offset).
    fn qemu_decode(dte2: u64, msi_data: u32) -> (bool, u64, u64, u64) {
        let iv = dte2 & 1 != 0;
        let int_ctl = (dte2 >> 60) & 3;
        let root = dte2 & (((1u64 << 45) - 1) << 6);
        let offset = u64::from(msi_data & 0x7ff) << 2;
        (iv, int_ctl, root, offset)
    }

    /// Linux `set_dte_irq_entry` composition on a zero quadword 2.
    fn linux_compose(table: u64, len_value: u64) -> u64 {
        let mut dte = 0u64;
        dte &= !(((1u64 << 46) - 1) << 6); // GENMASK_ULL(51, 6)
        dte |= table;
        dte |= 2u64 << 60; // DTE_IRQ_REMAP_INTCTL
        dte |= len_value << 1; // DTE_INTTABLEN
        dte |= 1; // DTE_IRQ_REMAP_ENABLE
        dte
    }

    /// The fields of `union irte` in declaration order (both sources):
    /// (valid, no_fault, int_type, rq_eoi, dm, bit7, destination,
    /// vector, reserved).
    fn irte_fields(value: u32) -> (u32, u32, u32, u32, u32, u32, u32, u32, u32) {
        (
            value & 1,
            (value >> 1) & 1,
            (value >> 2) & 7,
            (value >> 5) & 1,
            (value >> 6) & 1,
            (value >> 7) & 1,
            (value >> 8) & 0xff,
            (value >> 16) & 0xff,
            value >> 24,
        )
    }

    #[test]
    fn dte_interrupt_quad_matches_qemu_and_linux() {
        let quad = amdvi_dte_interrupt_quad(0x7_8000, 9).unwrap();
        assert_eq!(quad, 0x2000_0000_0007_8013);
        assert_eq!(quad, linux_compose(0x7_8000, 9));
        let (iv, int_ctl, root, offset) = qemu_decode(quad, 3);
        assert!(iv);
        assert_eq!(int_ctl, 2);
        assert_eq!(root, 0x7_8000);
        assert_eq!(offset, 12);
        assert_eq!(quad & AMDVI_DTE2_QEMU_RESERVED, 0);
        assert_eq!(quad & AMDVI_DTE2_PASS_BITS, 0);
        let top = amdvi_dte_interrupt_quad(0x0007_ffff_ffff_ff80, 0).unwrap();
        assert_eq!(top, 0x2007_ffff_ffff_ff81);
        assert_eq!(qemu_decode(top, 0).2, 0x0007_ffff_ffff_ff80);
        assert_eq!(top, linux_compose(0x0007_ffff_ffff_ff80, 0));
    }

    #[test]
    fn dte_interrupt_quad_refuses_bad_roots_and_lengths() {
        assert_eq!(amdvi_dte_interrupt_quad(0, 1), Err(AmdViIrEncodingError::InvalidAddress));
        assert_eq!(amdvi_dte_interrupt_quad(0x1040, 1), Err(AmdViIrEncodingError::InvalidAddress));
        // Bit 51: Linux would write it, QEMU would not read it.
        for root in [1u64 << 51, 1 << 52] {
            assert_eq!(amdvi_dte_interrupt_quad(root, 1), Err(AmdViIrEncodingError::InvalidAddress));
        }
        assert_eq!(amdvi_dte_interrupt_quad(0x1000, 10), Err(AmdViIrEncodingError::InvalidSize));
        assert!(amdvi_dte_interrupt_quad(0x1080, 9).is_ok());
    }

    #[test]
    fn dte_interrupt_readback_accepts_only_the_exact_value() {
        let quad = amdvi_dte_interrupt_quad(0x7_8000, 4).unwrap();
        assert_eq!(amdvi_dte_interrupt_readback(quad), Some((0x7_8000, 4)));
        for bit in [0u32, 51, 52, 56, 57, 58, 59, 61, 62, 63] {
            assert_eq!(amdvi_dte_interrupt_readback(quad ^ (1 << bit)), None, "bit {bit}");
        }
        assert_eq!(amdvi_dte_interrupt_readback(quad | (1 << 5)), None);
        assert_eq!(amdvi_dte_interrupt_readback(0), None);
    }

    #[test]
    fn irte_matches_union_irte_in_both_sources() {
        let irte = amdvi_irte(0x41, 0x02).unwrap();
        assert_eq!(irte, 0x0041_0201);
        assert_eq!(irte_fields(irte), (1, 0, 0, 0, 0, 0, 0x02, 0x41, 0));
        assert_eq!(irte & !AMDVI_IRTE_WOLFOS_BITS, 0);
        assert_eq!(amdvi_irte(0xfe, 0xff).unwrap(), 0x00fe_ff01);
        assert_eq!(irte_fields(AMDVI_IRTE_BLOCKED).0, 0);
    }

    #[test]
    fn irte_refuses_reserved_vectors() {
        for vector in [0u8, 0x1f, 0xff] {
            assert_eq!(amdvi_irte(vector, 0), Err(AmdViIrEncodingError::InvalidVector));
        }
        assert!(amdvi_irte(0x20, 0).is_ok());
    }

    #[test]
    fn remappable_msi_selects_the_index_with_fixed_delivery() {
        let (address, data) = amdvi_remappable_msi(5, 4).unwrap();
        assert_eq!((address, data), (0xfee0_0000, 5));
        // QEMU: address inside 0xfee00000..=0xfeefffff, dest mode
        // (bit 2) clear, delivery mode (data bits 10:8) fixed.
        assert!(address >= 0xfee0_0000 && address + 4 <= 0xfef0_0000);
        assert_eq!((address >> 2) & 1, 0);
        assert_eq!((data >> 8) & 7, 0);
        assert_eq!(qemu_decode(0, data).3, 20);
        assert_eq!(amdvi_remappable_msi(16, 4), Err(AmdViIrEncodingError::InvalidIndex));
        assert_eq!(amdvi_remappable_msi(255, 9), Ok((0xfee0_0000, 255)));
        assert_eq!(amdvi_remappable_msi(256, 9), Err(AmdViIrEncodingError::InvalidIndex));
        assert_eq!(amdvi_remappable_msi(0, 10), Err(AmdViIrEncodingError::InvalidSize));
        assert_eq!(amdvi_remappable_msi(0, 0), Ok((0xfee0_0000, 0)));
        assert_eq!(amdvi_remappable_msi(1, 0), Err(AmdViIrEncodingError::InvalidIndex));
    }

    #[test]
    fn invalidate_interrupt_table_matches_qemu_and_linux() {
        let [low, high] = amdvi_cmd_invalidate_interrupt_table(0x0018);
        assert_eq!([low, high], [0x5000_0000_0000_0018, 0]);
        // Linux: data[0] = devid, data[1] |= 0x05 << 28.
        let data = [0x0018u32, 0x05 << 28, 0, 0];
        assert_eq!(low, u64::from(data[0]) | (u64::from(data[1]) << 32));
        assert_eq!(high, u64::from(data[2]) | (u64::from(data[3]) << 32));
        // QEMU: opcode bits 63:60, bits 59:16 and quadword 1 zero.
        assert_eq!(low >> 60, 0x5);
        assert_eq!((low >> 16) & ((1 << 44) - 1), 0);
        assert_eq!(amdvi_cmd_invalidate_interrupt_table(0xffff)[0], 0x5000_0000_0000_ffff);
    }

    #[test]
    fn table_sizes_follow_the_length_field() {
        assert_eq!(amdvi_irt_entries(0), 1);
        assert_eq!(amdvi_irt_entries(9), 512);
        assert_eq!(amdvi_irt_bytes(9), 2048);
        assert_eq!(amdvi_irt_bytes(5), 128);
        assert_eq!(AMDVI_CONTROL_GA_ENABLE, 0x2_0000);
    }

    #[test]
    fn blocking_table_covers_every_fixed_or_arbitrated_index() {
        assert_eq!(AMDVI_BLOCKING_IRT_ENTRIES as u32, amdvi_irt_entries(AMDVI_IRT_MAX_LEN_FIELD));
        // The largest data a fixed (0) or arbitrated (1) MSI can carry
        // in bits 10:0 is 0x1ff: QEMU's offset stays inside 2 KiB.
        let (_, _, _, offset) = qemu_decode(0, 0x1ff);
        assert_eq!(offset + 4, (AMDVI_BLOCKING_IRT_ENTRIES as u64) * AMDVI_IRTE_BYTES);
        let table = [0u32; AMDVI_BLOCKING_IRT_ENTRIES];
        assert!(amdvi_blocking_irt_ok(&table));
        assert!(!amdvi_blocking_irt_ok(&table[..511]));
        assert!(!amdvi_blocking_irt_ok(&[0u32; 513]));
        for (index, value) in [(0usize, AMDVI_IRTE_VALID), (0x1ff, 2), (0x100, 1 << 31)] {
            let mut bad = table;
            bad[index] = value;
            assert!(!amdvi_blocking_irt_ok(&bad), "{index:#x}={value:#x}");
        }
    }
}
