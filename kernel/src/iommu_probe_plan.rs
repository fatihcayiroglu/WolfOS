//! Validate the complete firmware IOMMU probe set before mapping any page.
//! A segment identifier is a firmware claim, not a separate physical aperture.
use crate::iommu_backend::{DeclaredUnits, FirmwareIommuBackend};

const PAGE_BYTES: u64 = 4096;
const VTD_PROBE_BYTES: u64 = PAGE_BYTES;
// AMD-Vi status is at 0x2020: the read-only mapping covers three pages.
const AMDVI_PROBE_BYTES: u64 = 3 * PAGE_BYTES;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeRefusal {
    UnsupportedBackend,
    IncompleteSet,
    ConflictingRepeat,
    InvalidAddressWidth,
    InvalidRegisterBase,
    OverlappingApertures,
}

impl ProbeRefusal {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::UnsupportedBackend => "unsupported_backend",
            Self::IncompleteSet => "incomplete_unit_set",
            Self::ConflictingRepeat => "repeated_register_window",
            Self::InvalidAddressWidth => "invalid_physical_address_width",
            Self::InvalidRegisterBase => "invalid_register_base",
            Self::OverlappingApertures => "overlapping_register_windows",
        }
    }
}

/// Return exactly the page span each subsequent read-only mapping will use.
/// No read is permitted if any declared window is outside either the CPU's
/// physical address width or the firmware unit's width, or if two windows
/// overlap (even when their segment numbers differ). Legitimate same-unit
/// IVHD repetitions already coalesced by DeclaredUnits remain supported.
pub(crate) fn preflight(
    backend: FirmwareIommuBackend,
    units: &DeclaredUnits,
    cpu_width: u8,
) -> Result<u64, ProbeRefusal> {
    let bytes = match backend {
        FirmwareIommuBackend::IntelVtd => VTD_PROBE_BYTES,
        FirmwareIommuBackend::AmdVi => AMDVI_PROBE_BYTES,
        _ => return Err(ProbeRefusal::UnsupportedBackend),
    };
    if units.declared() == 0 || units.declared() != units.iter().count() {
        return Err(ProbeRefusal::IncompleteSet);
    }
    if units.conflicting_repeats() != 0 {
        return Err(ProbeRefusal::ConflictingRepeat);
    }
    if !(32..=52).contains(&cpu_width) {
        return Err(ProbeRefusal::InvalidAddressWidth);
    }
    // First validate every range without performing unchecked arithmetic.
    for unit in units.iter() {
        if !(32..=52).contains(&unit.physical_address_width) {
            return Err(ProbeRefusal::InvalidAddressWidth);
        }
        let limit = 1u64 << cpu_width.min(unit.physical_address_width);
        if unit.register_base == 0 || unit.register_base % PAGE_BYTES != 0
            || unit.register_base.checked_add(bytes).is_none_or(|end| end > limit)
        {
            return Err(ProbeRefusal::InvalidRegisterBase);
        }
    }
    // All exclusive ends are now known to be representable.
    for (index, unit) in units.iter().enumerate() {
        for previous in units.iter().take(index) {
            if unit.register_base < previous.register_base + bytes
                && previous.register_base < unit.register_base + bytes
            {
                return Err(ProbeRefusal::OverlappingApertures);
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iommu_backend::{DeclaredUnit, MAX_DETECTED_IOMMU_UNITS};

    fn unit(segment: u16, register_base: u64, physical_address_width: u8) -> DeclaredUnit {
        DeclaredUnit { segment, register_base, physical_address_width }
    }

    #[test]
    fn distinct_segments_and_adjacent_vtd_windows_are_valid() {
        let mut units = DeclaredUnits::dmar();
        units.push(unit(0, 0xfed9_0000, 48));
        units.push(unit(7, 0xfed9_1000, 48));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 48), Ok(4096));
    }

    #[test]
    fn physical_alias_across_segments_refuses_entire_set() {
        for backend in [FirmwareIommuBackend::IntelVtd, FirmwareIommuBackend::AmdVi] {
            let mut units = if backend == FirmwareIommuBackend::IntelVtd {
                DeclaredUnits::dmar()
            } else {
                DeclaredUnits::ivrs()
            };
            units.push(unit(0, 0xfed9_0000, 48));
            units.push(unit(7, 0xfed9_0000, 48));
            assert_eq!(preflight(backend, &units, 48), Err(ProbeRefusal::OverlappingApertures));
        }
    }

    #[test]
    fn amdvi_partial_overlap_and_adjacent_apertures() {
        let mut overlapping = DeclaredUnits::ivrs();
        overlapping.push(unit(0, 0xfed8_0000, 48));
        overlapping.push(unit(0, 0xfed8_2000, 48));
        assert_eq!(
            preflight(FirmwareIommuBackend::AmdVi, &overlapping, 48),
            Err(ProbeRefusal::OverlappingApertures)
        );
        let mut adjacent = DeclaredUnits::ivrs();
        adjacent.push(unit(0, 0xfed8_0000, 48));
        adjacent.push(unit(1, 0xfed8_3000, 48));
        assert_eq!(preflight(FirmwareIommuBackend::AmdVi, &adjacent, 48), Ok(0x3000));
    }

    #[test]
    fn same_unit_ivhd_merge_is_not_a_second_aperture() {
        let mut units = DeclaredUnits::ivrs();
        units.push(unit(1, 0xfed8_0000, 48));
        units.push(unit(1, 0xfed8_0000, 48));
        assert_eq!(units.declared(), 1);
        assert_eq!(preflight(FirmwareIommuBackend::AmdVi, &units, 48), Ok(0x3000));
        let mut repeats = DeclaredUnits::dmar();
        repeats.push(unit(1, 0xfed8_0000, 48));
        repeats.push(unit(1, 0xfed8_0000, 48));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &repeats, 48),
            Err(ProbeRefusal::ConflictingRepeat));
    }

    #[test]
    fn checks_cpu_and_firmware_limits_including_last_mapped_page() {
        let mut units = DeclaredUnits::dmar();
        units.push(unit(0, (1u64 << 36) - 4096, 48));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 36), Ok(4096));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 35),
            Err(ProbeRefusal::InvalidRegisterBase));
        let mut amd = DeclaredUnits::ivrs();
        amd.push(unit(0, (1u64 << 36) - 8192, 36));
        assert_eq!(preflight(FirmwareIommuBackend::AmdVi, &amd, 52),
            Err(ProbeRefusal::InvalidRegisterBase));
    }

    #[test]
    fn malformed_addresses_and_widths_refuse_before_access() {
        for base in [0, 0x1001, 1u64 << 52, u64::MAX - 4095] {
            let mut units = DeclaredUnits::dmar();
            units.push(unit(0, base, 52));
            assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 52),
                Err(ProbeRefusal::InvalidRegisterBase));
        }
        let mut units = DeclaredUnits::dmar();
        units.push(unit(0, 0xfed9_0000, 64));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 52),
            Err(ProbeRefusal::InvalidAddressWidth));
        let mut valid = DeclaredUnits::dmar();
        valid.push(unit(0, 0xfed9_0000, 48));
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &valid, 0),
            Err(ProbeRefusal::InvalidAddressWidth));
    }

    #[test]
    fn refuses_empty_overflowed_and_unsupported_sets() {
        let mut units = DeclaredUnits::dmar();
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 48),
            Err(ProbeRefusal::IncompleteSet));
        for i in 0..=MAX_DETECTED_IOMMU_UNITS {
            units.push(unit(0, 0xfed9_0000 + i as u64 * 4096, 48));
        }
        assert_eq!(preflight(FirmwareIommuBackend::IntelVtd, &units, 48),
            Err(ProbeRefusal::IncompleteSet));
        assert_eq!(preflight(FirmwareIommuBackend::Unavailable, &units, 48),
            Err(ProbeRefusal::UnsupportedBackend));
    }

    #[test]
    fn refusal_labels_are_stable() {
        assert_eq!(ProbeRefusal::OverlappingApertures.reason(), "overlapping_register_windows");
        assert_eq!(ProbeRefusal::InvalidRegisterBase.reason(), "invalid_register_base");
    }
}
