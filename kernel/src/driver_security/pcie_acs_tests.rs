//! Host tests for the PCIe capability walk and ACS path policy.

use super::*;

struct Fake {
    dwords: [u32; 1024],
}

impl ExtConfigRead for Fake {
    fn read_u32(&self, offset: u16) -> u32 {
        assert_eq!(offset & 3, 0, "unaligned read");
        self.dwords.get(usize::from(offset / 4)).copied().unwrap_or(u32::MAX)
    }
}

impl Fake {
    /// A PCIe function of `kind` with an MSI capability at 0x40, the
    /// PCI Express capability at 0x50, and (if `acs`) an AER header
    /// at 0x100 followed by ACS at 0x148.
    fn port(kind: u8, acs: Option<(u16, u16)>) -> Self {
        let mut dwords = [0u32; 1024];
        dwords[0] = 0x1234_8086;
        dwords[1] = STATUS_CAP_LIST;
        dwords[0x34 / 4] = 0x40;
        dwords[0x40 / 4] = 0x05 | (0x50 << 8);
        dwords[0x50 / 4] = u32::from(CAP_ID_EXP) | (u32::from(kind) << 20) | (0x2 << 16);
        if let Some((capability, control)) = acs {
            dwords[0x100 / 4] = 0x0001 | (1 << 16) | (0x148 << 20);
            dwords[0x148 / 4] = u32::from(EXT_CAP_ID_ACS) | (1 << 16);
            dwords[0x14c / 4] = u32::from(capability) | (u32::from(control) << 16);
        }
        Self { dwords }
    }

    fn root(acs: Option<(u16, u16)>) -> Self {
        Self::port(0x4, acs)
    }
    fn up() -> Self {
        Self::port(0x5, None)
    }
    fn down(acs: Option<(u16, u16)>) -> Self {
        Self::port(0x6, acs)
    }
}

const FULL: Option<(u16, u16)> = Some((0x7f, ACS_REQUIRED));

#[test]
fn roles_come_from_the_express_capability() {
    for (kind, role) in [
        (0x0, PcieRole::Endpoint),
        (0x1, PcieRole::LegacyEndpoint),
        (0x4, PcieRole::RootPort),
        (0x5, PcieRole::UpstreamPort),
        (0x6, PcieRole::DownstreamPort),
        (0x7, PcieRole::PcieToPciBridge),
        (0x8, PcieRole::PciToPcieBridge),
        (0x9, PcieRole::RootComplexEndpoint),
        (0xa, PcieRole::RootComplexEventCollector),
        (0x3, PcieRole::Reserved(0x3)),
    ] {
        assert_eq!(pcie_role(&Fake::port(kind, None)), Ok(role));
    }
}

#[test]
fn role_walk_refuses_absent_conventional_and_malformed_lists() {
    let mut absent = Fake::root(FULL);
    absent.dwords[0] = u32::MAX;
    assert_eq!(pcie_role(&absent), Err(AcsRefusal::Absent));

    let mut no_list = Fake::root(FULL);
    no_list.dwords[1] = 0;
    assert_eq!(pcie_role(&no_list), Err(AcsRefusal::NotPcie));

    // A conventional function: MSI only, list ends.
    let mut conventional = Fake::root(FULL);
    conventional.dwords[0x40 / 4] = 0x05;
    assert_eq!(pcie_role(&conventional), Err(AcsRefusal::NotPcie));

    for bad_pointer in [0x3c, 0x42, 0x04, 0xfe] {
        let mut bad = Fake::root(FULL);
        bad.dwords[0x40 / 4] = 0x05 | (bad_pointer << 8);
        assert_eq!(pcie_role(&bad), Err(AcsRefusal::MalformedCapabilityList), "{bad_pointer:#x}");
    }
    // A loop: MSI points to itself.
    let mut looped = Fake::root(FULL);
    looped.dwords[0x40 / 4] = 0x05 | (0x40 << 8);
    assert_eq!(pcie_role(&looped), Err(AcsRefusal::MalformedCapabilityList));
}

#[test]
fn extended_walk_finds_acs_after_another_capability() {
    let port = Fake::root(FULL);
    assert_eq!(find_ext_capability(&port, EXT_CAP_ID_ACS), Ok(Some(0x148)));
    assert_eq!(find_ext_capability(&port, 0x0e), Ok(None));
    assert_eq!(acs_state(&port), Ok(AcsState { capability: 0x7f, control: ACS_REQUIRED }));
    assert_eq!(find_ext_capability(&Fake::root(None), EXT_CAP_ID_ACS), Ok(None));
}

#[test]
fn extended_walk_refuses_backward_misaligned_or_unreadable_pointers() {
    // Below the extended space, misaligned, or a loop to itself.
    for next in [0x0fc, 0x100, 0x14a] {
        let mut bad = Fake::root(FULL);
        bad.dwords[0x100 / 4] = 0x0001 | (1 << 16) | (next << 20);
        assert_eq!(
            find_ext_capability(&bad, EXT_CAP_ID_ACS),
            Err(AcsRefusal::MalformedCapabilityList),
            "{next:#x}"
        );
    }
    // Order is not architectural: a backward but valid chain
    // (0x100 -> 0x200 -> 0x148) still finds ACS.
    let mut backward = Fake::root(FULL);
    backward.dwords[0x100 / 4] = 0x0001 | (1 << 16) | (0x200 << 20);
    backward.dwords[0x200 / 4] = 0x0002 | (1 << 16) | (0x148 << 20);
    assert_eq!(find_ext_capability(&backward, EXT_CAP_ID_ACS), Ok(Some(0x148)));
    // A two-entry loop that never names ACS ends at the bound.
    let mut looped = Fake::root(FULL);
    looped.dwords[0x148 / 4] = 0x0002 | (1 << 16) | (0x100 << 20);
    assert_eq!(find_ext_capability(&looped, EXT_CAP_ID_ACS), Err(AcsRefusal::MalformedCapabilityList));
    let mut unreadable = Fake::root(FULL);
    unreadable.dwords[0x148 / 4] = u32::MAX;
    assert_eq!(find_ext_capability(&unreadable, EXT_CAP_ID_ACS), Err(AcsRefusal::Absent));
}

#[test]
fn a_port_needs_every_required_control_supported_and_enabled() {
    assert_eq!(audit_hop(&Fake::root(FULL)), Ok(PcieRole::RootPort));
    assert_eq!(audit_hop(&Fake::down(FULL)), Ok(PcieRole::DownstreamPort));
    assert_eq!(audit_hop(&Fake::up()), Ok(PcieRole::UpstreamPort));
    assert_eq!(audit_hop(&Fake::down(None)), Err(AcsRefusal::NoAcs));
    for bit in [ACS_SV, ACS_RR, ACS_CR, ACS_UF] {
        // Supported but not enabled.
        assert_eq!(
            audit_hop(&Fake::down(Some((0x7f, ACS_REQUIRED & !bit)))),
            Err(AcsRefusal::AcsControlsMissing { missing: bit })
        );
        // Enabled bit reads set but the capability does not offer it.
        assert_eq!(
            audit_hop(&Fake::root(Some((0x7f & !bit, ACS_REQUIRED)))),
            Err(AcsRefusal::AcsControlsMissing { missing: bit })
        );
    }
    // The optional controls are not required.
    assert_eq!(audit_hop(&Fake::down(Some((ACS_REQUIRED, ACS_REQUIRED)))), Ok(PcieRole::DownstreamPort));
    let _ = (ACS_TB, ACS_EC, ACS_DT);
}

#[test]
fn bridges_alias_and_other_roles_are_not_hops() {
    assert_eq!(audit_hop(&Fake::port(0x7, FULL)), Err(AcsRefusal::RequesterIdAlias));
    assert_eq!(audit_hop(&Fake::port(0x8, FULL)), Err(AcsRefusal::RequesterIdAlias));
    for kind in [0x0, 0x1, 0x9, 0xa, 0x3] {
        assert_eq!(
            audit_hop(&Fake::port(kind, FULL)),
            Err(AcsRefusal::UnexpectedRole(PcieRole::from_type(kind)))
        );
    }
}

#[test]
fn a_path_runs_root_then_whole_switches() {
    let (root, up, down) = (Fake::root(FULL), Fake::up(), Fake::down(FULL));
    let (up2, down2) = (Fake::up(), Fake::down(FULL));
    assert_eq!(audit_path::<Fake>(&[]), Ok(()));
    assert_eq!(audit_path(&[&root]), Ok(()));
    assert_eq!(audit_path(&[&root, &up, &down]), Ok(()));
    assert_eq!(audit_path(&[&root, &up, &down, &up2, &down2]), Ok(()));
    // Out of order or cut short.
    assert_eq!(audit_path(&[&down]), Err(AcsRefusal::UnexpectedRole(PcieRole::DownstreamPort)));
    assert_eq!(audit_path(&[&up]), Err(AcsRefusal::UnexpectedRole(PcieRole::UpstreamPort)));
    assert_eq!(audit_path(&[&root, &up]), Err(AcsRefusal::UnexpectedRole(PcieRole::UpstreamPort)));
    assert_eq!(audit_path(&[&root, &down]), Err(AcsRefusal::UnexpectedRole(PcieRole::DownstreamPort)));
    assert_eq!(audit_path(&[&root, &root]), Err(AcsRefusal::UnexpectedRole(PcieRole::RootPort)));
    assert_eq!(audit_path(&[&root, &up, &up2]), Err(AcsRefusal::UnexpectedRole(PcieRole::UpstreamPort)));
    assert_eq!(audit_path(&[&root, &up, &up2, &down]), Err(AcsRefusal::UnexpectedRole(PcieRole::UpstreamPort)));
    // One weak port anywhere refuses the whole path.
    let weak = Fake::down(Some((0x7f, ACS_REQUIRED & !ACS_UF)));
    assert_eq!(
        audit_path(&[&root, &up, &down, &up2, &weak]),
        Err(AcsRefusal::AcsControlsMissing { missing: ACS_UF })
    );
    let bridge = Fake::port(0x7, FULL);
    assert_eq!(audit_path(&[&root, &up, &bridge]), Err(AcsRefusal::RequesterIdAlias));
}

#[test]
fn phantom_functions_come_from_device_control_only() {
    let endpoint = |control: u32| {
        let mut fake = Fake::port(0x0, None);
        fake.dwords[(0x50 + 0x08) / 4] = control;
        fake
    };
    assert_eq!(phantom_functions(&endpoint(0)), Ok(PhantomFunctions::Disabled));
    // Every Device Control bit except Phantom Functions Enable, and
    // a busy Device Status: still disabled.
    assert_eq!(phantom_functions(&endpoint(0x003f_fdff)), Ok(PhantomFunctions::Disabled));
    assert_eq!(phantom_functions(&endpoint(EXP_DEVCTL_PHANTOM)), Ok(PhantomFunctions::Enabled));
    // Supported in Device Capabilities but not enabled is not an alias.
    let mut supported = endpoint(0);
    supported.dwords[(0x50 + 0x04) / 4] = 0x18;
    assert_eq!(phantom_functions(&supported), Ok(PhantomFunctions::Disabled));
    // Device Control reading all ones: the function went away.
    assert_eq!(phantom_functions(&endpoint(u32::MAX)), Err(AcsRefusal::Absent));
}

#[test]
fn phantom_walk_keeps_conventional_and_refuses_unreadable_lists() {
    let mut conventional = Fake::port(0x0, None);
    conventional.dwords[0x40 / 4] = 0x05;
    conventional.dwords[(0x50 + 0x08) / 4] = EXP_DEVCTL_PHANTOM;
    assert_eq!(phantom_functions(&conventional), Ok(PhantomFunctions::Conventional));
    let mut no_list = Fake::port(0x0, None);
    no_list.dwords[1] = 0;
    assert_eq!(phantom_functions(&no_list), Ok(PhantomFunctions::Conventional));

    let mut absent = Fake::port(0x0, None);
    absent.dwords[0] = u32::MAX;
    assert_eq!(phantom_functions(&absent), Err(AcsRefusal::Absent));
    let mut looped = Fake::port(0x0, None);
    looped.dwords[0x40 / 4] = 0x05 | (0x40 << 8);
    assert_eq!(phantom_functions(&looped), Err(AcsRefusal::MalformedCapabilityList));

    // The capability at the highest place Device Control still fits
    // below 0x100 is read; one dword higher is malformed.
    let at = |pointer: u32| {
        let mut fake = Fake::port(0x0, None);
        fake.dwords[0x40 / 4] = 0x05 | (pointer << 8);
        fake.dwords[pointer as usize / 4] = u32::from(CAP_ID_EXP) | (0x2 << 16);
        fake.dwords[(pointer as usize + 8) % 1024 / 4] = EXP_DEVCTL_PHANTOM;
        fake
    };
    assert_eq!(phantom_functions(&at(0xf4)), Ok(PhantomFunctions::Enabled));
    assert_eq!(phantom_functions(&at(0xf8)), Err(AcsRefusal::MalformedCapabilityList));
}

#[test]
fn transactions_pending_comes_from_device_status_only() {
    let endpoint = |control_status: u32| {
        let mut fake = Fake::port(0x0, None);
        fake.dwords[(0x50 + 0x08) / 4] = control_status;
        fake
    };
    assert_eq!(pending_transactions(&endpoint(0)), Ok(PendingTransactions::Clear));
    // Every Device Control bit and every other Device Status bit: clear.
    assert_eq!(pending_transactions(&endpoint(0xffdf_ffff)), Ok(PendingTransactions::Clear));
    assert_eq!(pending_transactions(&endpoint(EXP_DEVSTA_TRPND)), Ok(PendingTransactions::Pending));
    assert_eq!(pending_transactions(&endpoint(0x0020_0000)), Ok(PendingTransactions::Pending));
    assert_eq!(pending_transactions(&endpoint(u32::MAX)), Err(AcsRefusal::Absent));

    let mut conventional = Fake::port(0x0, None);
    conventional.dwords[0x40 / 4] = 0x05;
    conventional.dwords[(0x50 + 0x08) / 4] = EXP_DEVSTA_TRPND;
    assert_eq!(pending_transactions(&conventional), Ok(PendingTransactions::Conventional));
    let mut no_list = Fake::port(0x0, None);
    no_list.dwords[1] = 0;
    assert_eq!(pending_transactions(&no_list), Ok(PendingTransactions::Conventional));
    // An unreadable function or list is never taken for conventional.
    let mut absent = Fake::port(0x0, None);
    absent.dwords[0] = u32::MAX;
    assert_eq!(pending_transactions(&absent), Err(AcsRefusal::Absent));
    let mut looped = Fake::port(0x0, None);
    looped.dwords[0x40 / 4] = 0x05 | (0x40 << 8);
    assert_eq!(pending_transactions(&looped), Err(AcsRefusal::MalformedCapabilityList));

    // Device Status must lie below 0x100, even where a reader serves
    // higher offsets.
    let at = |pointer: u32| {
        let mut fake = Fake::port(0x0, None);
        fake.dwords[0x40 / 4] = 0x05 | (pointer << 8);
        fake.dwords[pointer as usize / 4] = u32::from(CAP_ID_EXP) | (0x2 << 16);
        fake.dwords[(pointer as usize + 8) % 1024 / 4] = 0;
        fake
    };
    assert_eq!(pending_transactions(&at(0xf4)), Ok(PendingTransactions::Clear));
    assert_eq!(pending_transactions(&at(0xf8)), Err(AcsRefusal::MalformedCapabilityList));
}

#[test]
fn slot_presence_is_read_only_from_a_downstream_port_with_a_slot() {
    let with_slot = |kind: u8, status: u16| {
        let mut port = Fake::port(kind, None);
        port.dwords[0x50 / 4] |= EXP_FLAGS_SLOT;
        port.dwords[(0x50 + 0x18) / 4] = u32::from(status) << 16 | 0x03c0;
        port
    };
    for kind in [0x4, 0x6, 0x8] {
        assert_eq!(slot_presence(&with_slot(kind, 0x0040)), Ok(SlotPresence::Occupied), "{kind}");
        assert_eq!(slot_presence(&with_slot(kind, 0x0000)), Ok(SlotPresence::Empty), "{kind}");
        // Other status bits (presence changed, link state changed, ...)
        // do not stand for presence.
        assert_eq!(slot_presence(&with_slot(kind, 0xffbf)), Ok(SlotPresence::Empty), "{kind}");
        // Slot Control bits in the low half are not presence either.
        let mut control = with_slot(kind, 0);
        control.dwords[(0x50 + 0x18) / 4] = 0x0040;
        assert_eq!(slot_presence(&control), Ok(SlotPresence::Empty), "{kind}");
    }
    // Upstream ports, endpoints and other roles have no slot registers,
    // even with the flag set.
    for kind in [0x0, 0x1, 0x5, 0x7, 0x9, 0xa] {
        assert_eq!(slot_presence(&with_slot(kind, 0x0000)), Ok(SlotPresence::NoSlot), "{kind}");
    }
    // A port without "Slot implemented" says nothing.
    let mut no_flag = Fake::port(0x4, None);
    no_flag.dwords[(0x50 + 0x18) / 4] = 0;
    assert_eq!(slot_presence(&no_flag), Ok(SlotPresence::NoSlot));
    // An all-ones slot dword is unreadable, not empty.
    let mut unreadable = with_slot(0x4, 0);
    unreadable.dwords[(0x50 + 0x18) / 4] = u32::MAX;
    assert_eq!(slot_presence(&unreadable), Err(AcsRefusal::Absent));
    // An absent port and a conventional function refuse.
    assert_eq!(slot_presence(&Fake { dwords: [u32::MAX; 1024] }), Err(AcsRefusal::Absent));
    let mut conventional = Fake::port(0x4, None);
    conventional.dwords[1] = 0;
    assert_eq!(slot_presence(&conventional), Err(AcsRefusal::NotPcie));
    // A capability placed so high its slot dword leaves the 256-byte
    // space is malformed.
    let mut high = Fake::port(0x4, None);
    high.dwords[0x40 / 4] = 0x05 | (0xec << 8);
    high.dwords[0xec / 4] = u32::from(CAP_ID_EXP) | (0x4 << 20) | (0x2 << 16) | EXP_FLAGS_SLOT;
    assert_eq!(slot_presence(&high), Err(AcsRefusal::MalformedCapabilityList));
    let mut edge = Fake::port(0x4, None);
    edge.dwords[0x40 / 4] = 0x05 | (0xe4 << 8);
    edge.dwords[0xe4 / 4] = u32::from(CAP_ID_EXP) | (0x4 << 20) | (0x2 << 16) | EXP_FLAGS_SLOT;
    edge.dwords[(0xe4 + 0x18) / 4] = 0x0040 << 16;
    assert_eq!(slot_presence(&edge), Ok(SlotPresence::Occupied));
}

#[test]
fn slot_evidence_reads_hot_plug_and_link_beside_presence() {
    // A downstream-facing port with a slot at 0x50: Link Capabilities at
    // 0x5c, Link Status the high half of 0x60, Slot Capabilities at 0x64.
    let port = |kind: u8, lnkcap: u32, lnksta: u16, sltcap: u32, status: u16| {
        let mut port = Fake::port(kind, None);
        port.dwords[0x50 / 4] |= EXP_FLAGS_SLOT;
        port.dwords[0x5c / 4] = lnkcap;
        port.dwords[0x60 / 4] = u32::from(lnksta) << 16 | 0x0040;
        port.dwords[0x64 / 4] = sltcap;
        port.dwords[0x68 / 4] = u32::from(status) << 16;
        port
    };
    let evidence = |presence, hot_plug_capable, link| SlotEvidence { presence, hot_plug_capable, link };
    for kind in [0x4, 0x6, 0x8] {
        assert_eq!(
            slot_evidence(&port(kind, 0x0010_0000, 0x0000, 0x40, 0x0000)),
            Ok(evidence(SlotPresence::Empty, true, LinkActivity::Inactive)),
            "{kind}",
        );
        assert_eq!(
            slot_evidence(&port(kind, 0x0010_0000, 0x2000, 0x40, 0x0040)),
            Ok(evidence(SlotPresence::Occupied, true, LinkActivity::Active)),
            "{kind}",
        );
        // Without DLLLARC the link bit says nothing, whatever it holds.
        assert_eq!(
            slot_evidence(&port(kind, 0, 0x2000, 0, 0x0000)),
            Ok(evidence(SlotPresence::Empty, false, LinkActivity::NotReported)),
            "{kind}",
        );
        // Bits beside the ones read do not count: other link
        // capabilities and status, Link Control, other slot capabilities.
        assert_eq!(
            slot_evidence(&port(kind, !0x0010_0000 & 0x7fff_ffff, 0xdfff, !0x40 & 0x7fff_ffff, 0x0000)),
            Ok(evidence(SlotPresence::Empty, false, LinkActivity::NotReported)),
            "{kind}",
        );
        // Any of the three dwords reading all ones is absent, not evidence.
        for at in [0x5c, 0x60, 0x64] {
            let mut gone = port(kind, 0x0010_0000, 0x0000, 0x40, 0x0000);
            gone.dwords[at / 4] = u32::MAX;
            assert_eq!(slot_evidence(&gone), Err(AcsRefusal::Absent), "{kind} {at:#x}");
        }
    }
    // A port with no slot reads nothing more.
    let no_slot = SlotEvidence {
        presence: SlotPresence::NoSlot,
        hot_plug_capable: false,
        link: LinkActivity::NotReported,
    };
    let mut upstream = port(0x5, 0x0010_0000, 0x2000, 0x40, 0x0040);
    upstream.dwords[0x5c / 4] = u32::MAX;
    assert_eq!(slot_evidence(&upstream), Ok(no_slot));
    // The capability as high as it can sit: every dword read is below 256.
    let mut edge = Fake::port(0x4, None);
    edge.dwords[0x40 / 4] = 0x05 | (0xe4 << 8);
    edge.dwords[0xe4 / 4] = u32::from(CAP_ID_EXP) | (0x4 << 20) | (0x2 << 16) | EXP_FLAGS_SLOT;
    edge.dwords[(0xe4 + 0x0c) / 4] = 0x0010_0000;
    edge.dwords[(0xe4 + 0x14) / 4] = 0x40;
    assert_eq!(slot_evidence(&edge), Ok(evidence(SlotPresence::Empty, true, LinkActivity::Inactive)));
    let mut high = edge;
    high.dwords[0x40 / 4] = 0x05 | (0xec << 8);
    high.dwords[0xec / 4] = high.dwords[0xe4 / 4];
    assert_eq!(slot_evidence(&high), Err(AcsRefusal::MalformedCapabilityList));
}

#[test]
fn slot_capability_names_the_slot_registers_of_a_port_with_a_slot_only() {
    let mut port = Fake::port(0x4, None);
    port.dwords[0x50 / 4] |= EXP_FLAGS_SLOT;
    port.dwords[0x64 / 4] = 0x0000_005b;
    assert_eq!(slot_capability(&port), Ok(Some((0x50, 0x0000_005b))));
    // No slot: nothing to service, and Slot Capabilities is not read.
    let mut bare = Fake::port(0x4, None);
    bare.dwords[0x64 / 4] = u32::MAX;
    assert_eq!(slot_capability(&bare), Ok(None));
    let mut upstream = Fake::port(0x5, None);
    upstream.dwords[0x50 / 4] |= EXP_FLAGS_SLOT;
    assert_eq!(slot_capability(&upstream), Ok(None));
    // An unreadable Slot Capabilities is absent, not a slot.
    port.dwords[0x64 / 4] = u32::MAX;
    assert_eq!(slot_capability(&port), Err(AcsRefusal::Absent));
}

#[test]
fn acs_plan_sets_only_the_required_controls_on_a_root_port_that_offers_them() {
    // QEMU 8.2.2's root port: SV, TB, RR, CR, UF and DT offered, all off.
    let off = Fake::root(Some((0x5f, 0)));
    assert_eq!(
        acs_enable_plan(&off),
        Ok(AcsPlan { control_offset: 0x14e, now: AcsState { capability: 0x5f, control: 0 }, write: Some(ACS_REQUIRED) })
    );
    // Translation Blocking and Direct Translated, if on, stay as they are.
    let other = Fake::root(Some((0x5f, ACS_TB | ACS_DT)));
    assert_eq!(acs_enable_plan(&other).map(|plan| plan.write), Ok(Some(ACS_REQUIRED | ACS_TB | ACS_DT)));
    // Nothing to write when firmware already turned them on.
    let on = Fake::root(Some((0x1f, ACS_REQUIRED)));
    assert_eq!(acs_enable_plan(&on).map(|plan| plan.write), Ok(None));
}

#[test]
fn acs_plan_refuses_a_port_that_lacks_a_control_or_is_not_a_root_port() {
    // Upstream Forwarding not offered: nothing is written.
    let partial = Fake::root(Some((ACS_SV | ACS_RR | ACS_CR, 0)));
    assert_eq!(acs_enable_plan(&partial), Err(AcsRefusal::AcsControlsMissing { missing: ACS_UF }));
    assert_eq!(acs_enable_plan(&Fake::root(None)), Err(AcsRefusal::NoAcs));
    // A switch's downstream port is not changed, even with ACS.
    let downstream = Fake::port(0x6, Some((0x1f, 0)));
    assert_eq!(acs_enable_plan(&downstream), Err(AcsRefusal::UnexpectedRole(PcieRole::DownstreamPort)));
    let mut gone = Fake::root(Some((0x1f, 0)));
    gone.dwords[0x14c / 4] = u32::MAX;
    assert_eq!(acs_enable_plan(&gone), Err(AcsRefusal::Absent));
}
