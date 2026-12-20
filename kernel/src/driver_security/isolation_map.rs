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
}
