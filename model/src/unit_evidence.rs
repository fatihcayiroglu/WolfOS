//! What a VT-d unit's own registers have to show before the desktop gives it
//! devices (ADR-0607), whoever made the machine.
//!
//! The bits are the Capability and Extended Capability registers' of the
//! Intel VT-d specification (sections 11.4.2 and 11.4.3). Each refusal names
//! what the kernel's driver for the unit would need and does not do.

/// CAP.ND, bits 2:0: 2^(4 + 2 * ND) domain identifiers.
const CAP_ND: u64 = 0x7;
/// CAP.RWBF, bit 4: the unit needs its write buffer flushed after a table
/// changes. The driver never issues that flush.
pub const CAP_RWBF: u64 = 1 << 4;
/// CAP.SAGAW, bits 12:8; its bit 2 (bit 10 here) is the 4-level, 48-bit
/// table the driver builds.
const CAP_SAGAW_4_LEVEL: u64 = 1 << 10;
/// CAP.MGAW, bits 21:16: the widest guest address less one.
const CAP_MGAW_SHIFT: u64 = 16;
/// ECAP.QI, bit 1: queued invalidation, the only invalidation the driver
/// uses once the unit translates.
pub const ECAP_QI: u64 = 1 << 1;
/// ECAP.IR, bit 3: interrupt remapping, which the driver turns on before
/// translation so that no device can send an interrupt it was not given.
pub const ECAP_IR: u64 = 1 << 3;

/// Why a unit is not used, or nothing when its registers show all the driver
/// needs. `domains` is how many domain identifiers the driver uses at once.
pub fn vtd(cap: u64, ecap: u64, domains: u32) -> Result<(), &'static str> {
    // All ones: nothing decodes the address the firmware gave.
    if cap == u64::MAX || ecap == u64::MAX {
        return Err("unit_not_answering");
    }
    if cap & CAP_RWBF != 0 {
        return Err("unit_needs_write_buffer_flush");
    }
    if ecap & ECAP_QI == 0 {
        return Err("unit_without_queued_invalidation");
    }
    if ecap & ECAP_IR == 0 {
        return Err("unit_without_interrupt_remapping");
    }
    if cap & CAP_SAGAW_4_LEVEL == 0 {
        return Err("unit_without_4_level_tables");
    }
    if (cap >> CAP_MGAW_SHIFT & 0x3f) + 1 < 48 {
        return Err("unit_address_width_below_48");
    }
    // Domain 0 is reserved when caching mode is set; it is never used here.
    if 1u64 << (4 + 2 * (cap & CAP_ND)) <= u64::from(domains) {
        return Err("unit_with_too_few_domains");
    }
    Ok(())
}

/// Which of a DMAR's units the desktop gives its devices to, by each unit's
/// segment and whether it translates every device its scopes leave out
/// (INCLUDE_PCI_ALL). The one unit there is; or, of several, as an Intel PC
/// has them (one for the integrated GPU, one for the rest), the one unit on
/// segment 0 that takes every device left over. Devices of the other units
/// are left to them, as the firmware set them up.
pub fn chosen_unit(units: &[(u16, bool)]) -> Result<usize, &'static str> {
    match units {
        [] => Err("no_unit"),
        [(0, _)] => Ok(0),
        [_] => Err("unit_not_on_segment_0"),
        _ => {
            let mut rest = units.iter().enumerate().filter(|(_, (segment, all))| *segment == 0 && *all).map(|(n, _)| n);
            match (rest.next(), rest.next()) {
                (Some(n), None) => Ok(n),
                (None, _) => Err("several_vtd_units"),
                (Some(_), Some(_)) => Err("several_units_take_the_rest"),
            }
        }
    }
}

/// Where one device a firmware-reserved region (RMRR) names is translated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reserved {
    /// By the unit the desktop uses.
    Chosen,
    /// By another unit, which the desktop leaves as it is.
    Other,
    /// By no unit at all.
    Nowhere,
    /// The path or the tables do not say.
    Unknown,
}

/// Whether a reserved region keeps the chosen unit from being used: the
/// firmware goes on using that memory by DMA, and the unit would refuse it.
/// What is not known counts against it.
pub fn reserved_blocks(devices: impl IntoIterator<Item = Reserved>) -> bool {
    devices.into_iter().any(|device| matches!(device, Reserved::Chosen | Reserved::Unknown))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_the_unit_that_takes_the_rest() {
        assert_eq!(chosen_unit(&[(0, true)]), Ok(0));
        assert_eq!(chosen_unit(&[(0, false)]), Ok(0));
        assert_eq!(chosen_unit(&[(1, true)]), Err("unit_not_on_segment_0"));
        assert_eq!(chosen_unit(&[]), Err("no_unit"));
        // An Intel PC: the GPU's unit first, then the one for the rest.
        assert_eq!(chosen_unit(&[(0, false), (0, true)]), Ok(1));
        assert_eq!(chosen_unit(&[(0, true), (0, false), (0, false)]), Ok(0));
        assert_eq!(chosen_unit(&[(0, false), (0, false)]), Err("several_vtd_units"));
        assert_eq!(chosen_unit(&[(0, true), (0, true)]), Err("several_units_take_the_rest"));
        assert_eq!(chosen_unit(&[(0, false), (1, true)]), Err("several_vtd_units"));
    }

    #[test]
    fn a_reserved_region_blocks_only_the_chosen_units_devices() {
        assert!(!reserved_blocks([]));
        assert!(!reserved_blocks([Reserved::Other]));
        assert!(!reserved_blocks([Reserved::Other, Reserved::Nowhere]));
        assert!(reserved_blocks([Reserved::Other, Reserved::Chosen]));
        assert!(reserved_blocks([Reserved::Unknown]));
    }

    /// QEMU 8.2's intel-iommu with aw-bits=48, intremap=on, caching-mode=on,
    /// as `WOLFOS_DEVICES_BEGIN` logged its registers on q35.
    const QEMU_CAP: u64 = 0x00d2_008c_222f_0686;
    const QEMU_ECAP: u64 = 0x0000_0000_00f0_0f4a;

    #[test]
    fn takes_a_unit_with_everything_the_driver_uses() {
        assert_eq!(vtd(QEMU_CAP, QEMU_ECAP, 5), Ok(()));
    }

    #[test]
    fn a_unit_that_does_not_answer_is_not_one() {
        assert_eq!(vtd(u64::MAX, QEMU_ECAP, 5), Err("unit_not_answering"));
        assert_eq!(vtd(QEMU_CAP, u64::MAX, 5), Err("unit_not_answering"));
        // Nothing there may also read as zeros, which lack every feature.
        assert_eq!(vtd(0, 0, 5), Err("unit_without_queued_invalidation"));
    }

    #[test]
    fn names_each_missing_feature() {
        assert_eq!(vtd(QEMU_CAP | CAP_RWBF, QEMU_ECAP, 5), Err("unit_needs_write_buffer_flush"));
        assert_eq!(vtd(QEMU_CAP, QEMU_ECAP & !ECAP_QI, 5), Err("unit_without_queued_invalidation"));
        assert_eq!(vtd(QEMU_CAP, QEMU_ECAP & !ECAP_IR, 5), Err("unit_without_interrupt_remapping"));
        assert_eq!(vtd(QEMU_CAP & !CAP_SAGAW_4_LEVEL, QEMU_ECAP, 5), Err("unit_without_4_level_tables"));
        // MGAW 38: a 39-bit unit.
        let narrow = QEMU_CAP & !(0x3f << CAP_MGAW_SHIFT) | 38 << CAP_MGAW_SHIFT;
        assert_eq!(vtd(narrow, QEMU_ECAP, 5), Err("unit_address_width_below_48"));
    }

    #[test]
    fn counts_domains_from_nd() {
        // ND 0: 16 identifiers, 0 of them reserved for caching mode.
        let few = QEMU_CAP & !CAP_ND;
        assert_eq!(vtd(few, QEMU_ECAP, 15), Ok(()));
        assert_eq!(vtd(few, QEMU_ECAP, 16), Err("unit_with_too_few_domains"));
        assert_eq!(vtd(few | 1, QEMU_ECAP, 63), Ok(()));
    }
}
