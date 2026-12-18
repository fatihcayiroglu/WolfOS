//! In-subtree DMA validator: converts exact-encoding audit readbacks
//! over VT-d/AMD-Vi translation tables into sealed
//! [`super::dma_proof::DmaProofBundle`] gate tokens.
//!
//! This module is the producer the sealing in `dma_proof` was built
//! for. The tables and mappings gates are *measured*: every count
//! minted here comes from `contains_*` audit readbacks over the
//! actual table structures (`iommu_backend`), and the domain,
//! segment, ledger instance and lease generation are derived from
//! the live ledger claim by `collect` — never from caller values.
//! A tampered or partially programmed table refuses.
//!
//! Residual producer contract: the unit-enablement,
//! interrupt-remapping and isolation-group counts cannot be observed
//! from the translation tables. The units count is now produced
//! inside the subtree by measured runtime operations
//! (`iommu_backend::enable_vtd_units_os` /
//! `enable_amdvi_units_os`: fresh disabled readbacks, OS enable
//! writes, bounded transition polls over the complete declared
//! set) returning a sealed `iommu_backend::OsEnabledUnits` token;
//! `validate_*` consume that token directly (no caller-supplied
//! units pair exists any more): it must come from the matching
//! backend's producer, cover the ledger claim's segment, and still
//! be current (AMD-Vi: owner epoch and publication generation
//! unchanged since the enable — see ADR-0117/ADR-0118). The
//! isolation-group gate is measured here too: `validate_*` run
//! `group_audit::audit_group` over the firmware group and PCI
//! configuration readbacks (ADR-0120). The interrupt-remapping gate
//! now consumes the sealed `iommu_backend::OsRemappedInterrupts`
//! evidence (ADR-0125): minted only by
//! `vtd_interrupt_remapping_evidence` over the complete declared
//! set from live owners, `VtdIrEnabled` tokens and register
//! readback, it must come from the matching backend, cover exactly
//! the units of the translation-enable token and still be current.
//! No caller-supplied count remains, and since ADR-0135 the tables
//! and mappings gates mint only from `TableAudit` / `MappingAudit`,
//! which only this module builds after its readbacks pass. There is still deliberately no
//! production caller, and AMD-Vi has no IR producer at all (no
//! verified encoding source), so AMD-Vi validation can never mint a
//! bundle outside host-test fixtures — DMA stays denied.
//!
//! Live-table precondition: audits prove the *encodings* in the
//! table structures handed in. Since ADR-0168 the audited root is
//! bound to the hardware: its physical address (VT-d root table) or
//! register value (AMD-Vi device table base) must equal the root the
//! translation-enable token recorded, for the unit that translates
//! the device, when this OS published and read it back before
//! enabling; the token being current says that publication still
//! stands. Since ADR-0169 every audited page (VT-d root, context and
//! second-level pages; AMD-Vi device-table and I/O page-table pages)
//! must also be identified by the `TableFrameOracle` the caller
//! passes: the page object sits at the direct-map address of the
//! physical address it claims, and that frame is held. In the kernel
//! the oracle is the physical frame allocator (`pmm::KernelFrames`).
//! Pinning remains the caller's: a held frame is not freed while its
//! table is live only because the table owns it.
//!
//! Completeness contract: audits prove every *claimed* mapping is
//! installed exactly, and since ADR-0167 that nothing else is:
//! `DmaPageTables::installed_exactly` walks every entry reachable
//! from the root and refuses an unclaimed leaf, a leaf with other
//! bits, a subtree reached twice or a page outside the set
//! (installed = claimed). Pages of the set that no entry reaches are
//! not walked; the hardware never reads them through this root.
//!
//! Since ADR-0171 the audited page tables must also have been built
//! over a `PinnedTableFrames` set pinned for exactly the validated
//! domain (claim id, lease owner, translating unit, backend): those
//! frames go back to the allocator only with that domain's
//! `DomainIdReleased` receipt, after detach and cache flush.
//!
//! Build note: the table types are imported from
//! `crate::iommu_backend` in the kernel build and from the
//! `#[cfg(test)]` path module of the same name in the
//! `driver-security-tests` bin (which is only ever built via
//! `cargo test`, as in the Makefile/CI).

#[cfg(test)]
use super::iommu_backend::{
    AmdViDeviceTable, DmaPageTables, DmaPermissions, DmaTableFormat, FirmwareIommuBackend,
    OsEnabledUnits, OsRemappedInterrupts, PciFunction, TableFrameOracle, VtdContextTable,
    VtdRootTable,
};
#[cfg(not(test))]
use crate::iommu_backend::{
    AmdViDeviceTable, DmaPageTables, DmaPermissions, DmaTableFormat, FirmwareIommuBackend,
    OsEnabledUnits, OsRemappedInterrupts, PciFunction, TableFrameOracle, VtdContextTable,
    VtdRootTable,
};

use crate::dma_protection::{DetachTarget, IommuFamily, PciDevice};
use super::dma_proof::{
    DmaProofBundle, GroupIsolationProof, InterruptRemapProof, MappingsValidated,
    TablesValidated, UnitEnableProof,
};
use super::group_audit::{audit_group, FirmwareIsolationGroup, PciConfigRead};
use super::{DriverError, PciLocation, ResourceLedger, ResourceLease};

/// Table structures that passed their readback audit. Built only
/// in this module, after the `contains_*` checks, so the tables gate
/// cannot be minted from a count argued elsewhere (ADR-0135).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TableAudit {
    structures: u32,
}

impl TableAudit {
    pub(super) const fn structures(&self) -> u32 {
        self.structures
    }

    /// Host-test fixtures only.
    #[cfg(test)]
    pub(super) const fn test_fixture(structures: u32) -> Self {
        Self { structures }
    }
}

/// Claimed mappings that each audited to exactly the installed
/// leaf. Built only by `mappings_audited` (ADR-0135).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct MappingAudit {
    mappings: u32,
}

impl MappingAudit {
    pub(super) const fn mappings(&self) -> u32 {
        self.mappings
    }

    /// Host-test fixtures only.
    #[cfg(test)]
    pub(super) const fn test_fixture(mappings: u32) -> Self {
        Self { mappings }
    }
}

/// Whether `pinned_for` names exactly this domain: its id, the device
/// that owns it, the unit that translates it and that unit's backend.
fn pinned_for_domain(
    pinned_for: Option<DetachTarget>,
    domain: u16,
    owner: PciLocation,
    unit_base: u64,
    family: FirmwareIommuBackend,
) -> bool {
    pinned_for.is_some_and(|pin| {
        pin.domain_id() == domain
            && pin.device()
                == PciDevice {
                    segment: owner.segment,
                    bus: owner.bus,
                    device: owner.device,
                    function: owner.function,
                }
            && pin.unit_base() == unit_base
            && family_of(pin.family()) == family
    })
}

/// The firmware backend a pinned domain's IOMMU family names.
fn family_of(family: IommuFamily) -> FirmwareIommuBackend {
    match family {
        IommuFamily::IntelVtd => FirmwareIommuBackend::IntelVtd,
        IommuFamily::AmdVi => FirmwareIommuBackend::AmdVi,
    }
}

fn location_of(device: PciFunction) -> PciLocation {
    PciLocation {
        segment: device.segment,
        bus: device.bus,
        device: device.device,
        function: device.function,
    }
}

/// Audit every claimed mapping; returns the audited count. Any
/// mapping whose walk does not end at exactly the installed leaf
/// refuses the whole validation, and so does any installed leaf or
/// table structure the claims do not account for (ADR-0167).
fn mappings_audited(
    tables: &DmaPageTables<'_>,
    device: PciFunction,
    mappings: &[(u64, u64, DmaPermissions)],
) -> Result<MappingAudit, DriverError> {
    let count = u32::try_from(mappings.len()).map_err(|_| DriverError::IsolationUnavailable)?;
    for (index, &(iova, physical, permissions)) in mappings.iter().enumerate() {
        // One claim per IOVA: duplicates would re-audit the same
        // leaf and inflate the minted count without measuring
        // anything new.
        if mappings[..index].iter().any(|&(seen, _, _)| seen == iova) {
            return Err(DriverError::IsolationUnavailable);
        }
        if !tables.contains_mapping(device, iova, physical, permissions) {
            return Err(DriverError::IsolationUnavailable);
        }
    }
    // Claimed ⊆ installed is not enough: a leaf nobody claimed would
    // give the device access the bundle never names (ADR-0167).
    tables
        .installed_exactly(device, mappings)
        .map_err(|_| DriverError::IsolationUnavailable)?;
    Ok(MappingAudit { mappings: count })
}

/// Mint the bundle from audited counts. `collect` re-derives the
/// domain/segment from the live ledger claim and re-checks every
/// token, so this helper cannot widen what `validate_*` audited.
fn collect<const N: usize>(
    segment: u16,
    ledger: &ResourceLedger<N>,
    domain_lease: ResourceLease,
    tables: TableAudit,
    mappings: MappingAudit,
    family: FirmwareIommuBackend,
    units: &OsEnabledUnits,
    group: &FirmwareIsolationGroup,
    config: &impl PciConfigRead,
    remap: &OsRemappedInterrupts,
    translation_root: u64,
    pinned_for: Option<DetachTarget>,
) -> Result<DmaProofBundle, DriverError> {
    // The units token must come from this backend's producer, must
    // have enabled a unit in the claim's segment, and must still be
    // in force; otherwise no unit-enable gate is minted.
    if units.family() != family || !units.covers_segment(segment) || !units.is_current() {
        return Err(DriverError::IsolationUnavailable);
    }
    // Interrupt remapping must be in force on exactly the units that
    // translate, from the same backend, minted by its producer and
    // still current (ADR-0125). No caller-supplied count.
    if remap.family() != family
        || remap.declared() != units.declared()
        || !remap.covers_same_units(units)
        || !remap.is_current()
    {
        return Err(DriverError::IsolationUnavailable);
    }
    // The group gate is measured here, at validation time: the
    // firmware claim must be complete, name the lease owner, bind
    // to a unit this token enabled, and every member must pass the
    // PCI readback audit (ADR-0120). No caller-supplied count.
    let owner = domain_lease.owner();
    let target = PciFunction {
        segment: owner.segment,
        bus: owner.bus,
        device: owner.device,
        function: owner.function,
    };
    let audited = audit_group(group, family, target, units, config)
        .map_err(|_| DriverError::IsolationUnavailable)?;
    // The audited translation root must be the one this OS published
    // and read back on the unit that translates the device, before
    // enabling it (ADR-0168); the units token being current (checked
    // above) says that publication is still in force.
    if units.translation_root_of(audited.segment(), audited.register_base())
        != Some(translation_root)
    {
        return Err(DriverError::IsolationUnavailable);
    }
    // The audited page tables must sit in frames pinned for exactly
    // this domain: the claim's domain id, the lease owner, and the
    // unit and backend that translate it (ADR-0171). Pinned frames go
    // back to the allocator only with that domain's release receipt,
    // so they stay the tables' for as long as the IOMMU can walk them.
    let Some((_, domain)) = ledger.domain_of(domain_lease) else {
        return Err(DriverError::IsolationUnavailable);
    };
    if !pinned_for_domain(pinned_for, domain, owner, audited.register_base(), family) {
        return Err(DriverError::IsolationUnavailable);
    }
    // A readback proves the peers quiet now; the ledger keeps them
    // quiet: every other member must be held quiesced by the lease
    // owner, and those holds cannot be released while the owner
    // keeps its DMA domain (ADR-0121).
    if group
        .peers_of(owner)
        .any(|peer| !ledger.holds_quiesced(owner, peer))
    {
        return Err(DriverError::IsolationUnavailable);
    }
    DmaProofBundle::collect(
        ledger,
        domain_lease,
        TablesValidated::from_audit(&tables)?,
        UnitEnableProof::from_units(units)?,
        InterruptRemapProof::from_remap(remap)?,
        GroupIsolationProof::from_audit(&audited)?,
        MappingsValidated::from_audit(&mappings)?,
    )
}

/// Validate Intel VT-d translation state for one device and mint a
/// proof bundle. The ledger claim is the authority for domain and
/// segment; the root→context binding for the device's bus, the
/// context entry for this device/domain/root, and every claimed
/// mapping must audit exactly, or validation refuses.
pub(super) fn validate_vtd<const N: usize>(
    root: &VtdRootTable<'_>,
    context: &VtdContextTable<'_>,
    tables: &DmaPageTables<'_>,
    device: PciFunction,
    mappings: &[(u64, u64, DmaPermissions)],
    ledger: &ResourceLedger<N>,
    domain_lease: ResourceLease,
    units: &OsEnabledUnits,
    group: &FirmwareIsolationGroup,
    config: &impl PciConfigRead,
    remap: &OsRemappedInterrupts,
    frames: &impl TableFrameOracle,
) -> Result<DmaProofBundle, DriverError> {
    let Some((segment, domain)) = ledger.domain_of(domain_lease) else {
        return Err(DriverError::IsolationUnavailable);
    };
    if location_of(device) != domain_lease.owner() {
        return Err(DriverError::IsolationUnavailable);
    }
    // The page tables must be encoded for this backend, and the
    // root table must belong to the ledger claim's segment: audits
    // are only meaningful within one backend's encoding.
    if tables.format() != DmaTableFormat::VtdSecondLevel || root.segment() != segment {
        return Err(DriverError::IsolationUnavailable);
    }
    if !root.contains_context_table(device.bus, context.physical_address())
        || !context.contains_second_level(device, domain, tables.root_address())
    {
        return Err(DriverError::IsolationUnavailable);
    }
    // Every page audited must be the frame its physical address
    // names (ADR-0169), or the audit read memory the IOMMU does not.
    if !root.frames_identified(frames)
        || !context.frames_identified(frames)
        || !tables.frames_identified(frames)
    {
        return Err(DriverError::IsolationUnavailable);
    }
    let mapping_audit = mappings_audited(tables, device, mappings)?;
    // Two table structures audited: the root entry binding this
    // bus to the context page, and the context entry binding this
    // device to the domain's second-level root.
    collect(
        segment,
        ledger,
        domain_lease,
        TableAudit { structures: 2 },
        mapping_audit,
        FirmwareIommuBackend::IntelVtd,
        units,
        group,
        config,
        remap,
        root.physical_address(),
        tables.pinned_for(),
    )
}

/// Validate AMD-Vi translation state for one device and mint a
/// proof bundle. The device-table entry for this
/// device/domain/root/permissions and every claimed mapping must
/// audit exactly, or validation refuses.
/// `device_permissions` is the expected DTE permission set; the
/// audit proves the DTE matches it exactly, while least-privilege
/// policy for the value itself remains the caller's contract.
pub(super) fn validate_amdvi<const N: usize>(
    device_table: &AmdViDeviceTable<'_>,
    tables: &DmaPageTables<'_>,
    device: PciFunction,
    device_permissions: DmaPermissions,
    mappings: &[(u64, u64, DmaPermissions)],
    ledger: &ResourceLedger<N>,
    domain_lease: ResourceLease,
    units: &OsEnabledUnits,
    group: &FirmwareIsolationGroup,
    config: &impl PciConfigRead,
    remap: &OsRemappedInterrupts,
    frames: &impl TableFrameOracle,
) -> Result<DmaProofBundle, DriverError> {
    let Some((segment, domain)) = ledger.domain_of(domain_lease) else {
        return Err(DriverError::IsolationUnavailable);
    };
    if location_of(device) != domain_lease.owner() {
        return Err(DriverError::IsolationUnavailable);
    }
    if tables.format() != DmaTableFormat::AmdViMode4 {
        return Err(DriverError::IsolationUnavailable);
    }
    if !device_table.contains_translation(
        device,
        domain,
        tables.root_address(),
        device_permissions,
    ) {
        return Err(DriverError::IsolationUnavailable);
    }
    // Default deny (ADR-0175): every other entry the table covers is
    // the blocking entry or an installed translation, never V=0, which
    // the unit would pass through untranslated.
    if device_table.default_deny_audit().is_none() {
        return Err(DriverError::IsolationUnavailable);
    }
    // Every page audited must be the frame its physical address
    // names (ADR-0169).
    if !device_table.frames_identified(frames) || !tables.frames_identified(frames) {
        return Err(DriverError::IsolationUnavailable);
    }
    let mapping_audit = mappings_audited(tables, device, mappings)?;
    // One table structure audited: the device-table entry.
    collect(
        segment,
        ledger,
        domain_lease,
        TableAudit { structures: 1 },
        mapping_audit,
        FirmwareIommuBackend::AmdVi,
        units,
        group,
        config,
        remap,
        device_table.register_value(),
        tables.pinned_for(),
    )
}

#[cfg(test)]
mod tests {
    use super::super::iommu_backend::{
        DmaPermissions, IommuTablePage, PciFunction, PinnedTableFrames, TablePageSource,
    };
    use crate::dma_protection::{DetachTarget, IommuFamily, PciDevice};
    use core::ptr::NonNull;
    use super::super::{DmaIsolationEvidence, DriverError, HardwareResource, PciLocation, ResourceLedger};
    use super::super::iommu_backend::{FirmwareIommuBackend, OsEnabledUnits, OsRemappedInterrupts};
    use super::super::acpi_tables::{
        DmarClaim, DmarClaimKind, DmarIsolationGroup, IvrsClaim, IvrsClaimKind,
        IvrsIsolationGroup, MAX_DMAR_GROUP_DEVICES, MAX_IVRS_GROUP_DEVICES,
    };
    use super::super::group_audit::fake::{FakeConfig, FakeFunction};
    use super::super::group_audit::FirmwareIsolationGroup;
    use super::{validate_amdvi, validate_vtd};

    /// The root table the VT-d test audits sits at 0x1000, and the
    /// AMD-Vi device table register reads 0x20_000 (one page).
    const VTD_ROOT: u64 = 0x1000;
    const AMD_DEVICE_TABLE: u64 = 0x20_000;

    fn vtd_units() -> OsEnabledUnits {
        OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE)], false)
            .with_translation_roots(&[VTD_ROOT])
    }

    fn amd_units() -> OsEnabledUnits {
        OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], false)
            .with_translation_roots(&[AMD_DEVICE_TABLE])
    }

    const DEVICE: PciFunction = PciFunction {
        segment: 2,
        bus: 0x40,
        device: 3,
        function: 1,
    };
    const LOCATION: PciLocation = PciLocation {
        segment: 2,
        bus: 0x40,
        device: 3,
        function: 1,
    };
    const READ_WRITE: DmaPermissions = DmaPermissions {
        device_read: true,
        device_write: true,
    };
    fn vtd_remap() -> OsRemappedInterrupts {
        OsRemappedInterrupts::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE)], false)
    }

    fn amd_remap() -> OsRemappedInterrupts {
        OsRemappedInterrupts::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], false)
    }

    const UNIT_BASE: u64 = 0xfed9_0000;

    /// Test frame authority: exactly the (page object, physical
    /// address) pairs registered with `add`/`add_all` are backed.
    #[derive(Clone, Default)]
    struct PageMap(Vec<(u64, u64)>);

    impl PageMap {
        fn add(&mut self, page: &IommuTablePage, physical: u64) {
            self.0.push((page as *const IommuTablePage as u64, physical));
        }

        fn add_all(&mut self, pages: &[IommuTablePage], physical: &[u64]) {
            for (page, &address) in pages.iter().zip(physical) {
                self.add(page, address);
            }
        }

        /// The same map without `physical`'s entries.
        fn without(&self, physical: u64) -> Self {
            Self(self.0.iter().copied().filter(|&(_, p)| p != physical).collect())
        }
    }

    impl PageMap {
        fn add_set<const N: usize>(&mut self, set: &PinnedTableFrames<N>) {
            for (&page, &physical) in set.page_addresses().iter().zip(set.physical()) {
                self.0.push((page, physical));
            }
        }
    }

    /// A table-page source handing out fresh boxed pages at the given
    /// physical addresses, in order (ADR-0171 fixtures).
    struct FixedFrames {
        pages: Vec<Box<IommuTablePage>>,
        physical: Vec<u64>,
        next: usize,
    }

    impl FixedFrames {
        fn new(physical: &[u64]) -> Self {
            Self {
                pages: physical.iter().map(|_| Box::new(IommuTablePage::zeroed())).collect(),
                physical: physical.to_vec(),
                next: 0,
            }
        }
    }

    // SAFETY: each boxed page is handed out once and lives as long as
    // the source; nothing is ever given back.
    unsafe impl TablePageSource for FixedFrames {
        fn allocate(&mut self) -> Option<(NonNull<IommuTablePage>, u64)> {
            let index = self.next;
            let page = self.pages.get_mut(index)?;
            self.next += 1;
            Some((NonNull::from(&mut **page), self.physical[index]))
        }

        fn release(&mut self, _physical: u64) -> bool {
            false
        }
    }

    /// The domain a table set is pinned for.
    fn pin(device: PciFunction, domain: u16, unit_base: u64, family: IommuFamily) -> DetachTarget {
        DetachTarget::host_test_fixture(
            unit_base,
            family,
            PciDevice {
                segment: device.segment,
                bus: device.bus,
                device: device.device,
                function: device.function,
            },
            domain,
        )
    }

    impl super::super::iommu_backend::TableFrameOracle for PageMap {
        fn backs(&self, virtual_address: u64, physical: u64) -> bool {
            self.0.contains(&(virtual_address, physical))
        }
    }

    /// The firmware group of DEVICE (02:40:03.1): both functions of
    /// a multi-function device on a bus no bridge forwards.
    fn vtd_group() -> FirmwareIsolationGroup {
        let mut members = [(0xff, 0xff, 0xff); MAX_DMAR_GROUP_DEVICES];
        members[0] = (0x40, 3, 0);
        members[1] = (0x40, 3, 1);
        FirmwareIsolationGroup::from_dmar(&DmarIsolationGroup::for_test(
            DmarClaim::for_test(2, UNIT_BASE, DmarClaimKind::Endpoint),
            members,
            2,
            true,
        ))
    }

    fn amd_group() -> FirmwareIsolationGroup {
        let mut members = [u16::MAX; MAX_IVRS_GROUP_DEVICES];
        // AMD tests use 02:00:03.1 so the DTE fits one page.
        members[0] = 0x0018;
        members[1] = 0x0019;
        FirmwareIsolationGroup::from_ivrs(&IvrsIsolationGroup::for_test(
            IvrsClaim::for_test(2, UNIT_BASE, IvrsClaimKind::Specific),
            members,
            2,
            true,
        ))
    }

    fn config_on(bus: u8, peer_command: u32) -> FakeConfig {
        let mut function0 = FakeFunction::endpoint(2, bus, 3, 0);
        function0.header = 0x80 << 16;
        function0.command = peer_command;
        FakeConfig::new(&[function0, FakeFunction::endpoint(2, bus, 3, 1)])
    }

    /// Hold function 0 of the owner's device quiesced for the owner.
    fn hold_peer(ledger: &mut ResourceLedger<4>, owner: PciLocation, bus: u8) -> super::super::ResourceLease {
        ledger
            .claim(
                owner,
                HardwareResource::QuiescedFunction { segment: 2, bus, device: 3, function: 0 },
            )
            .unwrap()
    }

    fn config() -> FakeConfig {
        config_on(0x40, 0)
    }

    fn amd_config() -> FakeConfig {
        config_on(0, 0)
    }

    #[test]
    fn pinned_tables_must_name_exactly_the_validated_domain() {
        use super::pinned_for_domain;
        let owner = PciLocation { segment: 4, bus: 9, device: 7, function: 5 };
        let device = PciFunction { segment: 4, bus: 9, device: 7, function: 5 };
        let vtd = FirmwareIommuBackend::IntelVtd;
        let exact = pin(device, 11, UNIT_BASE, IommuFamily::IntelVtd);
        assert!(pinned_for_domain(Some(exact), 11, owner, UNIT_BASE, vtd));
        assert!(!pinned_for_domain(None, 11, owner, UNIT_BASE, vtd));
        assert!(!pinned_for_domain(Some(exact), 12, owner, UNIT_BASE, vtd));
        assert!(!pinned_for_domain(Some(exact), 11, owner, UNIT_BASE + 0x1000, vtd));
        assert!(!pinned_for_domain(Some(exact), 11, owner, UNIT_BASE, FirmwareIommuBackend::AmdVi));
        for other in [
            PciFunction { segment: 3, ..device },
            PciFunction { bus: 8, ..device },
            PciFunction { device: 6, ..device },
            PciFunction { function: 4, ..device },
        ] {
            let moved = pin(other, 11, UNIT_BASE, IommuFamily::IntelVtd);
            assert!(!pinned_for_domain(Some(moved), 11, owner, UNIT_BASE, vtd));
        }
        let amd = pin(device, 11, UNIT_BASE, IommuFamily::AmdVi);
        assert!(pinned_for_domain(Some(amd), 11, owner, UNIT_BASE, FirmwareIommuBackend::AmdVi));
        assert!(!pinned_for_domain(Some(amd), 11, owner, UNIT_BASE, vtd));
    }

    #[test]
    fn vtd_validator_mints_from_audited_tables_and_refuses_drift() {
        use super::super::iommu_backend::{DmaPageTables, DmaTableFormat, VtdContextTable, VtdRootTable};

        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut source = FixedFrames::new(&physical);
        let mut set = PinnedTableFrames::<4>::acquire(
            &mut source,
            pin(DEVICE, 3, UNIT_BASE, IommuFamily::IntelVtd),
        )
        .unwrap();
        let mut frame_map = PageMap::default();
        frame_map.add_set(&set);
        let mut pinned = set.pages_mut();
        let mut tables =
            DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, DEVICE, &mut pinned, 48).unwrap();
        tables
            .map_page(DEVICE, 0x20_000, 0x8_0000, READ_WRITE)
            .unwrap();

        let mut context_page = IommuTablePage::zeroed();
        frame_map.add(&context_page, 0x2000);
        let mut context = VtdContextTable::new(&mut context_page, 0x2000, 2, 48).unwrap();
        context
            .install_second_level(DEVICE, 3, tables.root_address())
            .unwrap();

        let mut root_page = IommuTablePage::zeroed();
        frame_map.add(&root_page, 0x1000);
        let mut root = VtdRootTable::new(&mut root_page, 0x1000, 2, 48).unwrap();
        root.install_context_table(DEVICE.bus, &context).unwrap();

        let mut ledger = ResourceLedger::<4>::new();
        let lease = ledger
            .claim(
                LOCATION,
                HardwareResource::DmaDomain {
                    segment: 2,
                    domain: 3,
                },
            )
            .unwrap();
        let peer_hold = hold_peer(&mut ledger, LOCATION, 0x40);
        let mappings = [(0x20_000, 0x8_0000, READ_WRITE)];

        let bundle = validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .unwrap();
        // Frame identity (ADR-0169): the root, the context page and
        // every page-table page, used or not, must be the frame its
        // physical address names; so must they be with roles swapped.
        for physical in [0x1000, 0x2000, 0x10_000, 0x13_000] {
            assert!(validate_vtd(
                &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map.without(physical),
            )
            .is_err());
        }
        let mut swapped = frame_map.without(0x1000).without(0x2000);
        swapped.add(root.page_for_test(), 0x2000);
        swapped.add(context.page_for_test(), 0x1000);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &swapped,
        )
        .is_err());
        // Pinned frames (ADR-0171): identical tables at the same frames
        // mint only when pinned for this domain, device, unit and
        // backend; unpinned tables refuse.
        // The unit is the one the group's claim names, wherever it sits.
        let moved_base = UNIT_BASE + 0x2000;
        let moved_units = OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, moved_base)], false)
            .with_translation_roots(&[VTD_ROOT]);
        let moved_remap = OsRemappedInterrupts::test_fixture(
            FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, moved_base)], false,
        );
        let mut moved_members = [(0xff, 0xff, 0xff); MAX_DMAR_GROUP_DEVICES];
        moved_members[0] = (0x40, 3, 0);
        moved_members[1] = (0x40, 3, 1);
        let moved_group = FirmwareIsolationGroup::from_dmar(&DmarIsolationGroup::for_test(
            DmarClaim::for_test(2, moved_base, DmarClaimKind::Endpoint),
            moved_members,
            2,
            true,
        ));
        let other_function = PciFunction { function: 0, ..DEVICE };
        let (units, remap, group) = (vtd_units(), vtd_remap(), vtd_group());
        for (target, units, remap, group, mints) in [
            (pin(DEVICE, 3, UNIT_BASE, IommuFamily::IntelVtd), &units, &remap, &group, true),
            (pin(DEVICE, 4, UNIT_BASE, IommuFamily::IntelVtd), &units, &remap, &group, false),
            (pin(other_function, 3, UNIT_BASE, IommuFamily::IntelVtd), &units, &remap, &group, false),
            (pin(DEVICE, 3, UNIT_BASE + 0x1000, IommuFamily::IntelVtd), &units, &remap, &group, false),
            (pin(DEVICE, 3, UNIT_BASE, IommuFamily::AmdVi), &units, &remap, &group, false),
            (pin(DEVICE, 3, moved_base, IommuFamily::IntelVtd), &moved_units, &moved_remap, &moved_group, true),
            (pin(DEVICE, 3, UNIT_BASE, IommuFamily::IntelVtd), &moved_units, &moved_remap, &moved_group, false),
        ] {
            let mut alt_source = FixedFrames::new(&physical);
            let mut alt_set = PinnedTableFrames::<4>::acquire(&mut alt_source, target).unwrap();
            let mut alt_map = frame_map.clone();
            alt_map.add_set(&alt_set);
            let mut alt_pinned = alt_set.pages_mut();
            let mut alt =
                DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, DEVICE, &mut alt_pinned, 48)
                    .unwrap();
            alt.map_page(DEVICE, 0x20_000, 0x8_0000, READ_WRITE).unwrap();
            assert_eq!(alt.root_address(), tables.root_address());
            assert_eq!(
                validate_vtd(
                    &root, &context, &alt, DEVICE, &mappings, &ledger, lease, units, group, &config(), remap, &alt_map,
                )
                .is_ok(),
                mints
            );
        }
        let mut loose_pages = [const { IommuTablePage::zeroed() }; 4];
        let mut loose_map = frame_map.clone();
        loose_map.add_all(&loose_pages, &physical);
        let mut loose_frames = loose_pages.each_mut();
        let mut loose = DmaPageTables::new(DEVICE, &mut loose_frames, &physical, 48).unwrap();
        loose.map_page(DEVICE, 0x20_000, 0x8_0000, READ_WRITE).unwrap();
        assert_eq!(loose.pinned_for(), None);
        assert!(validate_vtd(
            &root, &context, &loose, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &loose_map,
        )
        .is_err());
        assert_eq!(bundle.location(), LOCATION);
        assert_eq!(bundle.domain(), 3);
        assert_eq!(bundle.ledger_id(), lease.ledger_id());
        assert_eq!(bundle.domain_generation(), lease.generation());
        assert!(bundle.counts_complete());
        assert!(DmaIsolationEvidence::from_validated_runtime(&bundle)
            .unwrap()
            .permits_dma());

        // No claimed mappings: the mappings token refuses zero coverage.
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &[], &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // Duplicate IOVA claims refuse instead of inflating the count.
        assert!(validate_vtd(
            &root,
            &context,
            &tables,
            DEVICE,
            &[mappings[0], mappings[0]],
            &ledger,
            lease,
            &vtd_units(),
            &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // The audited root must be the one published on the unit that
        // translates the device (ADR-0168): another root, a token that
        // recorded no roots, and a root recorded only for a unit with
        // the same register base in another segment all refuse.
        let published = |units: &[(u16, u64)], roots: &[u64]| {
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, units.len() as u32, units.len() as u32, units, false)
                .with_translation_roots(roots)
        };
        for units in [
            published(&[(2, UNIT_BASE)], &[VTD_ROOT + 0x1000]),
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE)], false),
            published(&[(3, UNIT_BASE), (2, UNIT_BASE)], &[VTD_ROOT, VTD_ROOT + 0x1000]),
        ] {
            assert!(validate_vtd(
                &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &units, &vtd_group(), &config(), &vtd_remap(), &frame_map,
            )
            .is_err());
        }
        let two = published(&[(3, UNIT_BASE), (2, UNIT_BASE)], &[VTD_ROOT + 0x1000, VTD_ROOT]);
        let two_remap = OsRemappedInterrupts::test_fixture(
            FirmwareIommuBackend::IntelVtd, 2, 2, &[(3, UNIT_BASE), (2, UNIT_BASE)], false,
        );
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &two, &vtd_group(), &config(), &two_remap, &frame_map,
        )
        .is_ok());
        // A leaf nobody claimed refuses (ADR-0167): claimed ⊆
        // installed is not enough. Removing it restores the mint.
        tables.map_page(DEVICE, 0x21_000, 0x9_0000, READ_WRITE).unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        let both = [mappings[0], (0x21_000, 0x9_0000, READ_WRITE)];
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &both, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_ok());
        tables.unmap_page(DEVICE, 0x21_000, 0x9_0000, READ_WRITE).unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_ok());
        // AMD-encoded tables under the VT-d validator refuse on
        // format, even though every encoding audit would pass.
        let mut amd_pages = [const { IommuTablePage::zeroed() }; 4];
        frame_map.add_all(&amd_pages, &physical);
        let mut amd_frames = amd_pages.each_mut();
        let amd_tables = DmaPageTables::with_format(
            super::super::iommu_backend::DmaTableFormat::AmdViMode4,
            DEVICE,
            &mut amd_frames,
            &physical,
            48,
        )
        .unwrap();
        assert!(validate_vtd(
            &root, &context, &amd_tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());

        // An incomplete units token (one of two declared units
        // enabled) refuses at mint time.
        let partial =
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 2, &[(2, UNIT_BASE)], false);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &partial, &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // A units token from the other backend family refuses, even
        // with complete counts over the right segment.
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &amd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // A units token that never enabled a unit in the claim's
        // segment refuses.
        let other_segment =
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(0, UNIT_BASE)], false);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &other_segment, &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // A stale units token (enable no longer in force) refuses.
        let stale = OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE)], true);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &stale, &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // The same audit with the current token still mints: each
        // refusal above is the token's, not the tables'.
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_ok());
        // The interrupt-remapping gate is the sealed evidence, not a
        // count (ADR-0125): stale, from the other backend, for
        // another unit, incomplete, or for a different declared set
        // each refuse with tables, units and group intact.
        let remap = |family, remapped, declared, units: &[(u16, u64)], stale| {
            OsRemappedInterrupts::test_fixture(family, remapped, declared, units, stale)
        };
        let vtd = FirmwareIommuBackend::IntelVtd;
        for bad in [
            remap(vtd, 1, 1, &[(2, UNIT_BASE)], true),
            remap(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], false),
            remap(vtd, 1, 1, &[(2, UNIT_BASE + 0x1000)], false),
            remap(vtd, 1, 1, &[(0, UNIT_BASE)], false),
            remap(vtd, 0, 1, &[(2, UNIT_BASE)], false),
            remap(vtd, 1, 2, &[(2, UNIT_BASE)], false),
            remap(vtd, 2, 2, &[(2, UNIT_BASE), (2, UNIT_BASE + 0x1000)], false),
            remap(vtd, 0, 0, &[], false),
            // Counts that claim a second unit the evidence never named.
            remap(vtd, 2, 2, &[(2, UNIT_BASE)], false),
        ] {
            assert!(validate_vtd(
                &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &bad, &frame_map,
            )
            .is_err());
        }
        // The group gate is measured, not supplied: a sibling that
        // can master the bus, a group claimed by a unit this token
        // did not enable, an AMD claim, or a claim missing the
        // owner's sibling each refuse with tables and token intact.
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config_on(0x40, 0x4), &vtd_remap(), &frame_map,
        )
        .is_err());
        let other_unit = OsEnabledUnits::test_fixture(FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE + 0x1000)], false);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &other_unit, &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &amd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        let mut only_owner = [(0xff, 0xff, 0xff); MAX_DMAR_GROUP_DEVICES];
        only_owner[0] = (0x40, 3, 1);
        let missing_sibling = FirmwareIsolationGroup::from_dmar(&DmarIsolationGroup::for_test(
            DmarClaim::for_test(2, UNIT_BASE, DmarClaimKind::Endpoint),
            only_owner,
            1,
            true,
        ));
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &missing_sibling, &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // The peer hold cannot be dropped under the live domain, and
        // the peer cannot claim anything for itself.
        assert_eq!(ledger.release(peer_hold), Err(DriverError::ResourceConflict));
        assert_eq!(
            ledger.claim(
                PciLocation { function: 0, ..LOCATION },
                HardwareResource::Interrupt { vector: 0x50 },
            ),
            Err(DriverError::ResourceConflict)
        );
        // A quiet readback without the ledger hold does not mint.
        let mut unheld = ResourceLedger::<4>::new();
        let unheld_lease = unheld
            .claim(LOCATION, HardwareResource::DmaDomain { segment: 2, domain: 3 })
            .unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &unheld, unheld_lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // A hold on the wrong peer does not count either.
        unheld
            .claim(LOCATION, HardwareResource::QuiescedFunction { segment: 2, bus: 0x40, device: 4, function: 0 })
            .unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &unheld, unheld_lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        hold_peer(&mut unheld, LOCATION, 0x40);
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &unheld, unheld_lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_ok());
        // A device that is not the lease owner refuses.
        assert!(validate_vtd(
            &root,
            &context,
            &tables,
            PciFunction {
                function: 2,
                ..DEVICE
            },
            &mappings,
            &ledger,
            lease,
            &vtd_units(),
            &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // A claimed mapping that is not installed refuses.
        assert!(validate_vtd(
            &root,
            &context,
            &tables,
            DEVICE,
            &[(0x20_000, 0x9_0000, READ_WRITE)],
            &ledger,
            lease,
            &vtd_units(),
            &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // Domain binding: a same-owner lease for domain 4 refuses
        // against the context installed for domain 3.
        let mut ledger_c = ResourceLedger::<4>::new();
        let lease_c = ledger_c
            .claim(
                LOCATION,
                HardwareResource::DmaDomain {
                    segment: 2,
                    domain: 4,
                },
            )
            .unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger_c, lease_c, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // Owner binding, isolated: context/table state audits clean
        // for DEVICE under domain 4, but the lease is owned by
        // function 2, so validation refuses on ownership alone.
        let mut source_b = FixedFrames::new(&physical);
        let mut set_b = PinnedTableFrames::<4>::acquire(
            &mut source_b,
            pin(DEVICE, 4, UNIT_BASE, IommuFamily::IntelVtd),
        )
        .unwrap();
        frame_map.add_set(&set_b);
        let mut pinned_b = set_b.pages_mut();
        let mut tables_b =
            DmaPageTables::pinned(DmaTableFormat::VtdSecondLevel, DEVICE, &mut pinned_b, 48).unwrap();
        tables_b
            .map_page(DEVICE, 0x20_000, 0x8_0000, READ_WRITE)
            .unwrap();
        let mut context_page_b = IommuTablePage::zeroed();
        frame_map.add(&context_page_b, 0x3000);
        let mut context_b = VtdContextTable::new(&mut context_page_b, 0x3000, 2, 48).unwrap();
        context_b
            .install_second_level(DEVICE, 4, tables_b.root_address())
            .unwrap();
        let mut root_page_b = IommuTablePage::zeroed();
        frame_map.add(&root_page_b, 0x1000);
        let mut root_b = VtdRootTable::new(&mut root_page_b, 0x1000, 2, 48).unwrap();
        root_b.install_context_table(DEVICE.bus, &context_b).unwrap();
        let mut ledger_b = ResourceLedger::<4>::new();
        let lease_b = ledger_b
            .claim(
                PciLocation {
                    function: 2,
                    ..LOCATION
                },
                HardwareResource::DmaDomain {
                    segment: 2,
                    domain: 4,
                },
            )
            .unwrap();
        assert!(validate_vtd(
            &root_b, &context_b, &tables_b, DEVICE, &mappings, &ledger_b, lease_b, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
        // Removing the mapping makes the audit — and validation — refuse.
        tables
            .unmap_page(DEVICE, 0x20_000, 0x8_0000, READ_WRITE)
            .unwrap();
        assert!(validate_vtd(
            &root, &context, &tables, DEVICE, &mappings, &ledger, lease, &vtd_units(), &vtd_group(), &config(), &vtd_remap(), &frame_map,
        )
        .is_err());
    }

    #[test]
    fn amdvi_validator_mints_from_audited_dte_and_refuses_drift() {
        use super::super::iommu_backend::{AmdViDeviceTable, DmaPageTables, DmaTableFormat};

        let amd_device = PciFunction {
            segment: 2,
            bus: 0,
            device: 3,
            function: 1,
        };
        let location = PciLocation {
            segment: 2,
            bus: 0,
            device: 3,
            function: 1,
        };

        let physical = [0x10_000, 0x11_000, 0x12_000, 0x13_000];
        let mut source = FixedFrames::new(&physical);
        let mut set = PinnedTableFrames::<4>::acquire(
            &mut source,
            pin(amd_device, 5, UNIT_BASE, IommuFamily::AmdVi),
        )
        .unwrap();
        let mut frame_map = PageMap::default();
        frame_map.add_set(&set);
        let mut pinned = set.pages_mut();
        let mut tables =
            DmaPageTables::pinned(DmaTableFormat::AmdViMode4, amd_device, &mut pinned, 48).unwrap();
        tables
            .map_page(amd_device, 0x20_000, 0x8_0000, READ_WRITE)
            .unwrap();

        let mut dte_page = IommuTablePage::zeroed();
        frame_map.add(&dte_page, 0x20_000);
        let mut device_table =
            AmdViDeviceTable::new(core::slice::from_mut(&mut dte_page), &[0x20_000], 2, 48)
                .unwrap();
        device_table
            .install_translation(amd_device, 5, tables.root_address(), READ_WRITE)
            .unwrap();

        let mut ledger = ResourceLedger::<4>::new();
        let lease = ledger
            .claim(
                location,
                HardwareResource::DmaDomain {
                    segment: 2,
                    domain: 5,
                },
            )
            .unwrap();
        hold_peer(&mut ledger, location, 0);
        let mappings = [(0x20_000, 0x8_0000, READ_WRITE)];

        let bundle = validate_amdvi(
            &device_table,
            &tables,
            amd_device,
            READ_WRITE,
            &mappings,
            &ledger,
            lease,
            &amd_units(),
            &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .unwrap();
        // Frame identity (ADR-0169): the device table and every
        // page-table page must be the frame its address names.
        for physical in [0x20_000, 0x10_000, 0x12_000] {
            assert!(validate_amdvi(
                &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease, &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &frame_map.without(physical),
            )
            .is_err());
        }
        // Pinned frames (ADR-0171): pinned for another domain, or not
        // pinned, refuses; pinned for this one mints.
        for (target, mints) in [
            (pin(amd_device, 5, UNIT_BASE, IommuFamily::AmdVi), true),
            (pin(amd_device, 6, UNIT_BASE, IommuFamily::AmdVi), false),
            (pin(amd_device, 5, UNIT_BASE, IommuFamily::IntelVtd), false),
        ] {
            let mut alt_source = FixedFrames::new(&physical);
            let mut alt_set = PinnedTableFrames::<4>::acquire(&mut alt_source, target).unwrap();
            let mut alt_map = frame_map.clone();
            alt_map.add_set(&alt_set);
            let mut alt_pinned = alt_set.pages_mut();
            let mut alt =
                DmaPageTables::pinned(DmaTableFormat::AmdViMode4, amd_device, &mut alt_pinned, 48)
                    .unwrap();
            alt.map_page(amd_device, 0x20_000, 0x8_0000, READ_WRITE).unwrap();
            assert_eq!(
                validate_amdvi(
                    &device_table, &alt, amd_device, READ_WRITE, &mappings, &ledger, lease, &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &alt_map,
                )
                .is_ok(),
                mints
            );
        }
        let mut loose_pages = [const { IommuTablePage::zeroed() }; 4];
        let mut loose_map = frame_map.clone();
        loose_map.add_all(&loose_pages, &physical);
        let mut loose_frames = loose_pages.each_mut();
        let mut loose = DmaPageTables::with_format(
            DmaTableFormat::AmdViMode4,
            amd_device,
            &mut loose_frames,
            &physical,
            48,
        )
        .unwrap();
        loose.map_page(amd_device, 0x20_000, 0x8_0000, READ_WRITE).unwrap();
        assert!(validate_amdvi(
            &device_table, &loose, amd_device, READ_WRITE, &mappings, &ledger, lease, &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &loose_map,
        )
        .is_err());
        // Default deny (ADR-0175): another covered device left at V=0
        // (untranslated), or any entry this OS did not write, refuses.
        let bystander = PciFunction { segment: 2, bus: 0, device: 5, function: 0 };
        for words in [[0u64; 4], [1, 0, 0, 0], [3, 1, 0, 0], [3, 0, 1, 0], [3, 0, 0, 1 << 56]] {
            device_table.overwrite_entry_for_test(bystander, words);
            assert!(
                validate_amdvi(
                    &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease, &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &frame_map,
                )
                .is_err(),
                "{words:x?}"
            );
        }
        device_table.overwrite_entry_for_test(bystander, [3, 0, 0, 0]);
        assert!(validate_amdvi(
            &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease, &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_ok());
        assert_eq!(bundle.location(), location);
        assert_eq!(bundle.domain(), 5);
        assert_eq!(bundle.ledger_id(), lease.ledger_id());
        assert_eq!(bundle.domain_generation(), lease.generation());
        assert!(bundle.counts_complete());
        assert!(DmaIsolationEvidence::from_validated_runtime(&bundle)
            .unwrap()
            .permits_dma());
        // Another published device table, or none recorded, refuses
        // (ADR-0168).
        for units in [
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], false)
                .with_translation_roots(&[AMD_DEVICE_TABLE + 0x1000]),
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], false),
        ] {
            assert!(validate_amdvi(
                &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease,
                &units, &amd_group(), &amd_config(), &amd_remap(), &frame_map,
            )
            .is_err());
        }
        // A leaf nobody claimed refuses here too (ADR-0167).
        tables.map_page(amd_device, 0x21_000, 0x9_0000, READ_WRITE).unwrap();
        assert!(validate_amdvi(
            &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease,
            &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_err());
        tables.unmap_page(amd_device, 0x21_000, 0x9_0000, READ_WRITE).unwrap();
        assert!(validate_amdvi(
            &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease,
            &amd_units(), &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_ok());
        // VT-d interrupt-remapping evidence never satisfies AMD-Vi,
        // and only host-test fixtures carry an AMD-Vi family: no
        // AMD-Vi IR producer exists, so AMD-Vi DMA stays denied.
        let vtd_evidence = OsRemappedInterrupts::test_fixture(
            FirmwareIommuBackend::IntelVtd, 1, 1, &[(2, UNIT_BASE)], false,
        );
        assert!(validate_amdvi(
            &device_table, &tables, amd_device, READ_WRITE, &mappings, &ledger, lease,
            &amd_units(), &amd_group(), &amd_config(), &vtd_evidence, &frame_map,
        )
        .is_err());

        // Permissions the DTE was not installed with refuse.
        assert!(validate_amdvi(
            &device_table,
            &tables,
            amd_device,
            DmaPermissions {
                device_read: true,
                device_write: false,
            },
            &mappings,
            &ledger,
            lease,
            &amd_units(),
            &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_err());
        // Owner binding, isolated: the DTE audits clean for
        // amd_device under domain 5, but the lease is owned by
        // function 2, so validation refuses on ownership alone.
        let mut ledger_b = ResourceLedger::<4>::new();
        let lease_b = ledger_b
            .claim(
                PciLocation {
                    function: 2,
                    ..location
                },
                HardwareResource::DmaDomain {
                    segment: 2,
                    domain: 5,
                },
            )
            .unwrap();
        assert!(validate_amdvi(
            &device_table,
            &tables,
            amd_device,
            READ_WRITE,
            &mappings,
            &ledger_b,
            lease_b,
            &amd_units(),
            &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_err());
        // A stale AMD-Vi units token (owner epoch never minted, so
        // the enable it attests is not in force) refuses, as do a
        // VT-d token and one covering only another segment.
        let stale = OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(2, UNIT_BASE)], true);
        let other_segment =
            OsEnabledUnits::test_fixture(FirmwareIommuBackend::AmdVi, 1, 1, &[(1, UNIT_BASE)], false);
        for units in [stale, vtd_units(), other_segment] {
            assert!(validate_amdvi(
                &device_table,
                &tables,
                amd_device,
                READ_WRITE,
                &mappings,
                &ledger,
                lease,
                &units,
                &amd_group(), &amd_config(), &amd_remap(), &frame_map,
            )
            .is_err());
        }
        // A mastering sibling or a VT-d claim refuses the AMD gate.
        for (group, config) in [(amd_group(), config_on(0, 0x4)), (vtd_group(), amd_config())] {
            assert!(validate_amdvi(
                &device_table,
                &tables,
                amd_device,
                READ_WRITE,
                &mappings,
                &ledger,
                lease,
                &amd_units(),
                &group, &config, &amd_remap(), &frame_map,
            )
            .is_err());
        }
        assert!(validate_amdvi(
            &device_table,
            &tables,
            amd_device,
            READ_WRITE,
            &mappings,
            &ledger,
            lease,
            &amd_units(),
            &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_ok());
        // Removing the mapping makes the audit — and validation — refuse.
        tables
            .unmap_page(amd_device, 0x20_000, 0x8_0000, READ_WRITE)
            .unwrap();
        assert!(validate_amdvi(
            &device_table,
            &tables,
            amd_device,
            READ_WRITE,
            &mappings,
            &ledger,
            lease,
            &amd_units(),
            &amd_group(), &amd_config(), &amd_remap(), &frame_map,
        )
        .is_err());
    }
}
