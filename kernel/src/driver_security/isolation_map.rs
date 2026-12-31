//! Per-function DMA isolation map (ADR-0319).
//!
//! At boot every PCI function is resolved to the remapping unit the
//! firmware says translates it (DMAR or IVRS), and that unit's live state,
//! as its registers read during detection, is turned into the binding
//! gate's isolation evidence for the function. Read only: nothing here
//! programs a unit, reads a table the kernel does not own, or permits DMA.
//!
//! The map answers the question a driver binding asks first, before any
//! domain exists: is this function behind a unit at all, is that claim one
//! the firmware makes unambiguously, does it enumerate the whole isolation
//! group, and is the unit translating right now. At boot the kernel owns
//! no translation tables, so the VT-d evidence is derived with no table
//! read (`root_table` and `context_table` zero): a unit that firmware left
//! translating gives `iommu_unit_enabled`, and nothing more, because the
//! tables it walks are not the kernel's.

use super::vtd_isolation::{self, VtdFunctionView};
use super::{DmaIsolationEvidence, PciLocation};

/// How the firmware tables claim one function.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Claim {
    /// No unit claims it: DMA from it can never be translated.
    Unclaimed,
    /// The firmware's own claims conflict or are malformed for it; the
    /// resolver refused rather than pick a unit.
    Refused,
    /// A DMAR remapping unit claims it, by a single-hop endpoint scope
    /// (`endpoint`) or by its include-all flag.
    Vtd { register_base: u64, endpoint: bool, group_complete: bool, members: usize },
    /// An IVHD block claims it, by a specific entry (`specific`) or by an
    /// all-requesters entry.
    AmdVi { register_base: u64, specific: bool, group_complete: bool, members: usize },
}

impl Claim {
    pub(crate) const fn register_base(self) -> Option<u64> {
        match self {
            Self::Vtd { register_base, .. } | Self::AmdVi { register_base, .. } => Some(register_base),
            Self::Unclaimed | Self::Refused => None,
        }
    }

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Unclaimed => "unclaimed",
            Self::Refused => "refused",
            Self::Vtd { endpoint: true, .. } => "endpoint",
            Self::Vtd { endpoint: false, .. } => "include_all",
            Self::AmdVi { specific: true, .. } => "specific",
            Self::AmdVi { specific: false, .. } => "all",
        }
    }

    const fn group(self) -> (bool, usize) {
        match self {
            Self::Vtd { group_complete, members, .. } | Self::AmdVi { group_complete, members, .. } => {
                (group_complete, members)
            }
            Self::Unclaimed | Self::Refused => (false, 0),
        }
    }
}

/// What detection read from the claiming unit, if it verified one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Live {
    /// Detection did not verify a unit at the claimed register base.
    Unverified,
    Vtd { gsts: u32, rtaddr: u64, address_width: u8 },
    AmdVi { translation_enabled: bool },
}

/// One function's entry in the map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FunctionIsolation {
    pub claim: Claim,
    /// The claiming unit was verified by detection, of the claim's family.
    pub unit_verified: bool,
    /// The claiming unit is translating now (VT-d TES and RTPS, AMD-Vi
    /// IommuEn), whoever turned it on.
    pub translating: bool,
    /// VT-d interrupt remapping is on through a latched table with
    /// compatibility-format interrupts refused. AMD-Vi has no verified
    /// remapping producer, so this is false for it.
    pub interrupts_remapped: bool,
    pub evidence: DmaIsolationEvidence,
}

/// Classify one function from its firmware claim and the claiming unit's
/// live state. Fails closed: a claim and a live state of different
/// families, or a unit detection did not verify, give no property.
pub(crate) fn classify(function: PciLocation, claim: Claim, live: Live) -> FunctionIsolation {
    let denied = FunctionIsolation {
        claim,
        unit_verified: false,
        translating: false,
        interrupts_remapped: false,
        evidence: DmaIsolationEvidence::denies_all(),
    };
    match (claim, live) {
        (Claim::Vtd { .. }, Live::Vtd { gsts, rtaddr, address_width }) => {
            // No table page is the kernel's at boot, so none is read.
            let view = VtdFunctionView {
                function,
                address_width,
                gsts,
                rtaddr,
                root_table: 0,
                root_entry: [0; 2],
                context_table: 0,
                context_entry: [0; 2],
                domain_sharers: 0,
            };
            FunctionIsolation {
                claim,
                unit_verified: true,
                translating: vtd_isolation::unit_enabled(&view),
                interrupts_remapped: vtd_isolation::interrupts_remapped(&view),
                evidence: vtd_isolation::evidence(&view, None),
            }
        }
        (Claim::AmdVi { .. }, Live::AmdVi { translation_enabled }) => FunctionIsolation {
            unit_verified: true,
            translating: translation_enabled,
            ..denied
        },
        _ => denied,
    }
}

/// Counts over every function in the map.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Tally {
    pub functions: u32,
    pub unclaimed: u32,
    pub refused: u32,
    /// Claimed by a single-hop DMAR endpoint scope or a specific IVHD entry.
    pub named: u32,
    /// Claimed only by a DMAR include-all flag or an IVHD all entry.
    pub catch_all: u32,
    /// Claimed with a firmware group the resolver could enumerate whole.
    pub group_complete: u32,
    pub unit_unverified: u32,
    pub translating: u32,
    pub interrupts_remapped: u32,
    pub domain_attached: u32,
    pub permits: u32,
}

impl Tally {
    pub(crate) fn record(&mut self, entry: &FunctionIsolation) {
        self.functions = self.functions.saturating_add(1);
        let counter = match entry.claim {
            Claim::Unclaimed => &mut self.unclaimed,
            Claim::Refused => &mut self.refused,
            Claim::Vtd { endpoint: true, .. } | Claim::AmdVi { specific: true, .. } => &mut self.named,
            Claim::Vtd { .. } | Claim::AmdVi { .. } => &mut self.catch_all,
        };
        *counter = counter.saturating_add(1);
        if entry.claim.group().0 {
            self.group_complete = self.group_complete.saturating_add(1);
        }
        if entry.claim.register_base().is_some() && !entry.unit_verified {
            self.unit_unverified = self.unit_unverified.saturating_add(1);
        }
        for (flag, counter) in [
            (entry.translating, &mut self.translating),
            (entry.interrupts_remapped, &mut self.interrupts_remapped),
            (entry.evidence.flags()[4], &mut self.domain_attached),
            (entry.evidence.permits_dma(), &mut self.permits),
        ] {
            if flag {
                *counter = counter.saturating_add(1);
            }
        }
    }
}

/// The group shape of a claim, for the per-function line.
pub(crate) const fn group_of(claim: Claim) -> (bool, usize) {
    claim.group()
}


/// Resolve one firmware claim using the function's complete segment/BDF.
/// One traversal returns both claim and firmware group: no duplicate
/// parser pass and no fallback from a foreign segment or missing table.
pub(crate) fn resolve_claim(
    backend: crate::iommu_backend::FirmwareIommuBackend,
    table: Option<&crate::acpi_tables::Sdt<'_>>,
    location: PciLocation,
) -> Claim {
    use crate::acpi_tables::{
        TableError, TranslationClaim, dmar_translated_endpoint, dmar_units,
        ivrs_hardware_blocks, ivrs_translated_endpoint,
    };
    use crate::iommu_backend::FirmwareIommuBackend;

    if location.device >= 32 || location.function >= 8 {
        return Claim::Refused;
    }
    let Some(table) = table else {
        return match backend {
            FirmwareIommuBackend::IntelVtd | FirmwareIommuBackend::AmdVi => Claim::Refused,
            _ => Claim::Unclaimed,
        };
    };
    let PciLocation { segment, bus, device, function } = location;
    // Both shared endpoint resolvers already compute the firmware group.
    // Keep its diagnostic metadata from that same traversal, rather than
    // duplicating the parser or leaving the binding lookup unused.
    let result = match backend {
        FirmwareIommuBackend::IntelVtd => dmar_units(table)
            .and_then(|units| dmar_translated_endpoint(units, segment, bus, device, function)),
        FirmwareIommuBackend::AmdVi => ivrs_hardware_blocks(table)
            .and_then(|blocks| ivrs_translated_endpoint(blocks, segment, bus, device, function)),
        _ => return Claim::Unclaimed,
    };
    let endpoint = match result {
        Ok(endpoint) => endpoint,
        Err(TableError::UnclaimedDevice) => return Claim::Unclaimed,
        Err(_) => return Claim::Refused,
    };
    if (endpoint.segment(), endpoint.bus(), endpoint.device(), endpoint.function())
        != (segment, bus, device, function)
    {
        return Claim::Refused;
    }
    let (group_complete, members) = endpoint.firmware_group();
    let register_base = endpoint.unit_base();
    match (backend, endpoint.claim()) {
        (FirmwareIommuBackend::IntelVtd, kind @ (TranslationClaim::DmarEndpoint | TranslationClaim::DmarIncludeAll | TranslationClaim::DmarSubHierarchy)) =>
            Claim::Vtd { register_base, endpoint: kind == TranslationClaim::DmarEndpoint, group_complete, members },
        (FirmwareIommuBackend::AmdVi, kind @ (TranslationClaim::IvrsSpecific | TranslationClaim::IvrsAll)) =>
            Claim::AmdVi { register_base, specific: kind == TranslationClaim::IvrsSpecific, group_complete, members },
        _ => Claim::Refused,
    }
}

/// Match a firmware claim to the live snapshot of its exact segment and
/// physical aperture. A partial/non-ready detection remains diagnostic;
/// none of these register snapshots can establish ownership or DMA access.
pub(crate) fn live_for_claim(
    detection: &crate::iommu_backend::IommuDetection,
    location: PciLocation,
    claim: Claim,
) -> Live {
    use crate::iommu_backend::LiveUnitState;
    claim.register_base()
        .and_then(|base| detection.live_unit(location.segment, base))
        .map_or(Live::Unverified, |unit| match unit.state {
            LiveUnitState::Vtd { gsts, rtaddr, address_width } => Live::Vtd { gsts, rtaddr, address_width },
            LiveUnitState::AmdVi { translation_enabled } => Live::AmdVi { translation_enabled },
        })
}

/// A bounded classification pass over an independently bounded inventory.
/// Even when firmware presents many functions, expensive ACPI group
/// resolution stops at the classification limit. Omitted devices are
/// counted explicitly, never described as unclaimed or fully audited.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct SegmentTally {
    pub observed: usize,
    pub classified: Tally,
    pub omitted: usize,
}

impl SegmentTally {
    pub(crate) fn record(
        &mut self,
        limit: usize,
        classify: impl FnOnce() -> FunctionIsolation,
    ) -> Option<FunctionIsolation> {
        self.observed += 1;
        if self.classified.functions as usize >= limit {
            self.omitted += 1;
            return None;
        }
        let entry = classify();
        self.classified.record(&entry);
        Some(entry)
    }

    /// A partial inventory or classification budget must never be printed
    /// as a complete map. An empty segment list is different from refusal.
    pub(crate) fn status(&self, inventory_status: &str) -> &'static str {
        match inventory_status {
            "none" if self.observed == 0 => "none",
            "complete" if self.omitted == 0 => "complete",
            "complete" => "classification_limited",
            _ => "incomplete",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::vtd_isolation::{GSTS_CFIS, GSTS_IRES, GSTS_IRTPS, GSTS_RTPS, GSTS_TES};

    const AT: PciLocation = PciLocation { segment: 0, bus: 0, device: 3, function: 0 };
    const VTD: Claim = Claim::Vtd { register_base: 0xfed9_0000, endpoint: false, group_complete: false, members: 0 };
    const NAMED: Claim = Claim::Vtd { register_base: 0xfed9_0000, endpoint: true, group_complete: true, members: 2 };
    const AMD: Claim = Claim::AmdVi { register_base: 0xfeb8_0000, specific: true, group_complete: false, members: 1 };

    fn vtd(gsts: u32) -> Live {
        Live::Vtd { gsts, rtaddr: 0x7f00_0000, address_width: 39 }
    }

    #[test]
    fn a_unit_firmware_left_off_gives_no_property() {
        let entry = classify(AT, VTD, vtd(0));
        assert!(entry.unit_verified);
        assert!(!entry.translating && !entry.interrupts_remapped);
        assert_eq!(entry.evidence.flags(), [false; 6]);
        assert!(!entry.evidence.permits_dma());
        assert_eq!(entry.evidence.first_missing(), Some("remapping_table_valid"));
    }

    #[test]
    fn a_translating_unit_is_seen_but_its_tables_are_not_read() {
        let entry = classify(AT, NAMED, vtd(GSTS_TES | GSTS_RTPS | GSTS_IRES | GSTS_IRTPS));
        assert!(entry.translating);
        assert!(entry.interrupts_remapped);
        let flags = entry.evidence.flags();
        // Unit and interrupt remapping are observed; the table, domain,
        // group and mappings properties need tables the kernel owns.
        assert_eq!(flags, [false, true, true, false, false, false]);
        assert!(!entry.evidence.permits_dma());
    }

    #[test]
    fn compatibility_format_interrupts_are_not_remapping() {
        let entry = classify(AT, VTD, vtd(GSTS_TES | GSTS_RTPS | GSTS_IRES | GSTS_IRTPS | GSTS_CFIS));
        assert!(entry.translating);
        assert!(!entry.interrupts_remapped);
        assert!(!entry.evidence.flags()[2]);
    }

    #[test]
    fn translation_without_a_latched_root_is_not_enabled() {
        assert!(!classify(AT, VTD, vtd(GSTS_TES)).translating);
        assert!(!classify(AT, VTD, vtd(GSTS_RTPS)).translating);
    }

    #[test]
    fn an_unverified_or_foreign_unit_fails_closed() {
        let translating = vtd(GSTS_TES | GSTS_RTPS);
        for (claim, live) in [
            (VTD, Live::Unverified),
            (VTD, Live::AmdVi { translation_enabled: true }),
            (AMD, translating),
            (Claim::Unclaimed, translating),
            (Claim::Refused, translating),
        ] {
            let entry = classify(AT, claim, live);
            assert!(!entry.unit_verified, "{claim:?} {live:?}");
            assert!(!entry.translating && !entry.interrupts_remapped);
            assert_eq!(entry.evidence, DmaIsolationEvidence::denies_all());
        }
    }

    #[test]
    fn amd_vi_reports_translation_and_never_remapping() {
        let entry = classify(AT, AMD, Live::AmdVi { translation_enabled: true });
        assert!(entry.unit_verified && entry.translating);
        assert!(!entry.interrupts_remapped);
        assert!(!entry.evidence.permits_dma());
        assert!(!classify(AT, AMD, Live::AmdVi { translation_enabled: false }).translating);
    }

    #[test]
    fn the_tally_counts_each_claim_kind_once() {
        let mut tally = Tally::default();
        for entry in [
            classify(AT, VTD, vtd(0)),
            classify(AT, NAMED, vtd(GSTS_TES | GSTS_RTPS)),
            classify(AT, Claim::Unclaimed, Live::Unverified),
            classify(AT, Claim::Refused, Live::Unverified),
            classify(AT, VTD, Live::Unverified),
            classify(AT, AMD, Live::AmdVi { translation_enabled: false }),
        ] {
            tally.record(&entry);
        }
        assert_eq!(
            tally,
            Tally {
                functions: 6,
                unclaimed: 1,
                refused: 1,
                named: 2,
                catch_all: 2,
                group_complete: 1,
                unit_unverified: 1,
                translating: 1,
                interrupts_remapped: 0,
                domain_attached: 0,
                permits: 0,
            }
        );
    }

    #[test]
    fn claim_names_and_bases() {
        let all = Claim::AmdVi { register_base: 0xfeb8_0000, specific: false, group_complete: false, members: 0 };
        assert_eq!(
            [VTD, NAMED, AMD, all, Claim::Unclaimed, Claim::Refused].map(Claim::name),
            ["include_all", "endpoint", "specific", "all", "unclaimed", "refused"]
        );
        assert_eq!(VTD.register_base(), Some(0xfed9_0000));
        assert_eq!(Claim::Refused.register_base(), None);
        assert_eq!(group_of(NAMED), (true, 2));
        assert_eq!(group_of(Claim::Unclaimed), (false, 0));
    }
    fn table_bytes(signature: &[u8; 4], units: &[(u16, u64, bool)]) -> Vec<u8> {
        // Each record is one DRHD / IVHD with either a single scope for
        // 00:03.0 or a catch-all claim. Same BDF may exist in many segments.
        let total = 48 + units.iter().map(|(_, _, all)| if signature == b"DMAR" {
            if *all { 16 } else { 24 }
        } else { 28 }).sum::<usize>();
        let mut bytes = vec![0u8; total];
        bytes[..4].copy_from_slice(signature);
        bytes[4..8].copy_from_slice(&(total as u32).to_le_bytes());
        if signature == b"DMAR" { bytes[36] = 39; }
        let mut off = 48;
        for &(segment, base, all) in units {
            if signature == b"DMAR" {
                let len = if all { 16 } else { 24 };
                bytes[off + 2..off + 4].copy_from_slice(&(len as u16).to_le_bytes());
                bytes[off + 4] = u8::from(all);
                bytes[off + 6..off + 8].copy_from_slice(&segment.to_le_bytes());
                bytes[off + 8..off + 16].copy_from_slice(&base.to_le_bytes());
                if !all {
                    bytes[off + 16..off + 24].copy_from_slice(&[1, 8, 0, 0, 0, 0, 3, 0]);
                }
                off += len;
            } else {
                bytes[off] = 0x10;
                bytes[off + 2..off + 4].copy_from_slice(&28u16.to_le_bytes());
                bytes[off + 8..off + 16].copy_from_slice(&base.to_le_bytes());
                bytes[off + 16..off + 18].copy_from_slice(&segment.to_le_bytes());
                bytes[off + 24..off + 28].copy_from_slice(
                    if all { &[1, 0, 0, 0] } else { &[2, 0x18, 0, 0] });
                off += 28;
            }
        }
        bytes[9] = 0u8.wrapping_sub(bytes.iter().fold(0u8, |acc, &v| acc.wrapping_add(v)));
        bytes
    }

    #[test]
    fn dmar_resolution_preserves_nonzero_segment_and_group() {
        use crate::acpi_tables::parse_sdt;
        use crate::iommu_backend::FirmwareIommuBackend::IntelVtd;
        let bytes = table_bytes(b"DMAR", &[(0, 0xfed9_0000, true),
                                          (7, 0xfed9_1000, false)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(resolve_claim(IntelVtd, Some(&table), AT), VTD);
        let nonzero = PciLocation { segment: 7, ..AT };
        assert_eq!(resolve_claim(IntelVtd, Some(&table), nonzero), Claim::Vtd {
            register_base: 0xfed9_1000, endpoint: true, group_complete: true, members: 1,
        });
        assert_eq!(resolve_claim(IntelVtd, Some(&table), PciLocation { segment: 8, ..AT }),
            Claim::Unclaimed);
        assert_eq!(resolve_claim(IntelVtd, Some(&table), PciLocation { device: 4, ..nonzero }),
            Claim::Unclaimed);
    }

    #[test]
    fn ivrs_resolution_never_uses_a_foreign_segment_catch_all() {
        use crate::acpi_tables::parse_sdt;
        use crate::iommu_backend::FirmwareIommuBackend::AmdVi;
        let bytes = table_bytes(b"IVRS", &[(0, 0xfed8_0000, true),
                                          (7, 0xfed8_4000, false)]);
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(resolve_claim(AmdVi, Some(&table), AT), Claim::AmdVi {
            register_base: 0xfed8_0000, specific: false, group_complete: false, members: 0,
        });
        let loc = PciLocation { segment: 7, ..AT };
        assert_eq!(resolve_claim(AmdVi, Some(&table), loc), Claim::AmdVi {
            register_base: 0xfed8_4000, specific: true, group_complete: true, members: 1,
        });
        assert_eq!(resolve_claim(AmdVi, Some(&table), PciLocation { bus: 1, ..loc }), Claim::Unclaimed);
        assert_eq!(resolve_claim(AmdVi, Some(&table), PciLocation { segment: 8, ..AT }), Claim::Unclaimed);
    }

    #[test]
    fn malformed_ambiguous_or_missing_firmware_is_not_unclaimed() {
        use crate::acpi_tables::parse_sdt;
        use crate::iommu_backend::FirmwareIommuBackend::{AmdVi, IntelVtd, Unavailable};
        let bytes = table_bytes(b"DMAR", &[(7, 0xfed9_0000, false), (7, 0xfed9_1000, false)]);
        let loc = PciLocation { segment: 7, ..AT };
        let table = parse_sdt(&bytes).unwrap();
        assert_eq!(resolve_claim(IntelVtd, Some(&table), loc), Claim::Refused);
        assert_eq!(resolve_claim(AmdVi, Some(&table), loc), Claim::Refused);
        assert_eq!(resolve_claim(IntelVtd, None, loc), Claim::Refused);
        assert_eq!(resolve_claim(Unavailable, None, loc), Claim::Unclaimed);
        assert_eq!(resolve_claim(IntelVtd, Some(&table), PciLocation { function: 8, ..loc }),
            Claim::Refused);
    }

    #[test]
    fn live_state_is_keyed_by_segment_and_base_not_the_bdf_alone() {
        use crate::iommu_backend::{FirmwareIommuBackend, IommuDetection, LiveUnit, LiveUnitState};
        let mut detection = IommuDetection::new(FirmwareIommuBackend::IntelVtd, 2);
        detection.record_live(LiveUnit { segment: 0, register_base: 0xfed9_0000,
            state: LiveUnitState::Vtd { gsts: GSTS_TES | GSTS_RTPS,
                rtaddr: 0x1000, address_width: 39 } });
        detection.record_live(LiveUnit { segment: 7, register_base: 0xfed9_1000,
            state: LiveUnitState::Vtd { gsts: 0, rtaddr: 0x2000, address_width: 39 } });
        let loc = PciLocation { segment: 7, ..AT };
        assert_eq!(live_for_claim(&detection, loc, VTD), Live::Unverified);
        let claim = Claim::Vtd { register_base: 0xfed9_1000, endpoint: true,
            group_complete: true, members: 1 };
        let entry = classify(loc, claim, live_for_claim(&detection, loc, claim));
        assert!(entry.unit_verified);
        assert!(!entry.translating);
        assert!(!entry.evidence.permits_dma());
        assert_eq!(live_for_claim(&detection, AT, claim), Live::Unverified);
    }

    #[test]
    fn an_amdvi_unit_seen_translating_is_verified_but_still_permits_no_dma() {
        use crate::iommu_backend::{FirmwareIommuBackend, IommuDetection, LiveUnit, LiveUnitState};
        let mut detection = IommuDetection::new(FirmwareIommuBackend::AmdVi, 1);
        detection.record_live(LiveUnit { segment: 0, register_base: 0xfeb8_0000,
            state: LiveUnitState::AmdVi { translation_enabled: true } });
        let live = live_for_claim(&detection, AT, AMD);
        assert_eq!(live, Live::AmdVi { translation_enabled: true });
        let entry = classify(AT, AMD, live);
        assert!(entry.unit_verified && entry.translating);
        assert!(!entry.evidence.permits_dma());
        let elsewhere = Claim::AmdVi { register_base: 0xfeb9_0000, specific: true, group_complete: false, members: 1 };
        assert_eq!(live_for_claim(&detection, AT, elsewhere), Live::Unverified);
    }

    #[test]
    fn bounded_classification_never_counts_omitted_devices_as_unclaimed() {
        let mut map = SegmentTally::default();
        assert_eq!(map.status("none"), "none");
        assert!(map.record(1, || classify(AT, VTD, vtd(0))).is_some());
        assert!(map.record(1, || panic!("classification beyond budget")).is_none());
        assert_eq!((map.observed, map.classified.functions, map.omitted), (2, 1, 1));
        assert_eq!(map.classified.unclaimed, 0);
        assert_eq!(map.status("complete"), "classification_limited");
        assert_eq!(map.status("read_refused"), "incomplete");
        assert_eq!(map.status("none"), "incomplete");
    }

    #[test]
    fn successful_partial_inventory_cannot_claim_dma_authorisation() {
        let mut map = SegmentTally::default();
        let loc = PciLocation { segment: 7, ..AT };
        let entry = map.record(2, || classify(loc, NAMED,
            vtd(GSTS_TES | GSTS_RTPS | GSTS_IRES | GSTS_IRTPS))).unwrap();
        assert!(entry.unit_verified && entry.translating);
        assert_eq!(map.status("complete"), "complete");
        assert_eq!(map.status("budget_exhausted"), "incomplete");
        assert_eq!(map.classified.permits, 0);
        assert!(!entry.evidence.permits_dma());
    }

}
