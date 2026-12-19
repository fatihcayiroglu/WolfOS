//! PCI host bridges from the DSDT and the PCI `_OSC` query (ADR-0300).
//!
//! [`host_bridges`] finds every device whose `_HID` or `_CID` Name is a
//! PCI Express or PCI host bridge (`PNP0A08`, `PNP0A03`), with its
//! segment (`_SEG`, 0 when absent) and the bus range its `_CRS` resource
//! template declares. A bridge whose `_SEG` or `_CRS` is a method, or
//! whose `_CRS` names no single bus range, is reported as unusable: its
//! values would need evaluation this kernel does not do.
//!
//! [`query_osc`] evaluates that bridge's `_OSC` method with the PCI host
//! bridge UUID, revision 1 and three capability dwords, with the query
//! flag set, through the fail-closed evaluator in [`crate::aml`]. In
//! query mode the firmware reports what it would grant and changes
//! nothing. Nothing is committed here: no non-query `_OSC` is run.
//!
//! The dword layout and bit values are Linux 6.12's (`include/linux/acpi.h`
//! `OSC_*`, `drivers/acpi/pci_root.c`), saved under `refs/linux-v6.12/`.

// Host tests build this file alone; they take the AML reader from beside it.
#[cfg(test)]
#[path = "aml.rs"]
mod aml;

use crate::aml::{
    bus_range, evaluate, for_each_object, name_buffer, name_integer, names_id, AmlError, Frame, Object, Path, Value,
    Walk,
};

/// `33DB4D5B-1FF7-401C-9657-7441C03DD766`, the PCI host bridge `_OSC`
/// UUID (`pci_root.c`), in the byte order of ASL's `ToUUID`.
pub const PCI_HOST_BRIDGE_UUID: [u8; 16] =
    [0x5b, 0x4d, 0xdb, 0x33, 0xf7, 0x1f, 0x1c, 0x40, 0x96, 0x57, 0x74, 0x41, 0xc0, 0x3d, 0xd7, 0x66];

/// First capability dword, input: `OSC_QUERY_ENABLE`.
pub const OSC_QUERY_ENABLE: u32 = 0x0000_0001;
/// First capability dword, output: `OSC_CAPABILITIES_MASK_ERROR`, some
/// requested control was not granted.
pub const OSC_CAPABILITIES_MASKED: u32 = 0x0000_0010;
/// Support dword: `OSC_PCI_EXT_CONFIG_SUPPORT` (this kernel reads
/// extended configuration through ECAM) and `OSC_PCI_MSI_SUPPORT` (it
/// programs MSI and MSI-X). Nothing it does not do is claimed.
pub const OSC_SUPPORT: u32 = 0x0000_0001 | 0x0000_0010;
/// Control dword: `OSC_PCI_EXPRESS_NATIVE_HP_CONTROL`.
pub const OSC_NATIVE_HOTPLUG: u32 = 0x0000_0001;
/// Control dword: `OSC_PCI_EXPRESS_CAPABILITY_CONTROL`, which native
/// hot-plug needs, as Linux requests the two together.
pub const OSC_PCIE_CAPABILITY: u32 = 0x0000_0010;
/// What this kernel asks for.
pub const OSC_REQUESTED: u32 = OSC_NATIVE_HOTPLUG | OSC_PCIE_CAPABILITY;

/// Most host bridges reported from one table.
pub const MAX_HOST_BRIDGES: usize = 8;

const PNP0A08: &[u8; 7] = b"PNP0A08";
const PNP0A03: &[u8; 7] = b"PNP0A03";

/// Why a host bridge cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BridgeRefusal {
    /// `_SEG` is not a constant integer under 0x10000.
    Segment,
    /// `_CRS` is absent, a method, or declares no single bus range.
    BusRange,
    /// The bridge has no `_OSC` method, or one with other than four
    /// arguments.
    NoOsc,
    /// `_SEG`, `_CRS` or `_OSC` is declared more than once under it.
    Duplicate,
}

/// One host bridge the DSDT declares.
#[derive(Clone, Copy, Debug)]
pub struct HostBridge<'a> {
    pub path: Path,
    /// Segment, first and last bus, and the `_OSC` body, or why not.
    pub usable: Result<(u16, (u8, u8), &'a [u8]), BridgeRefusal>,
}

/// The host bridges in one definition block. A table this reader cannot
/// walk whole is an error, and then no bridge is usable.
pub fn host_bridges(aml: &[u8]) -> Result<([Option<HostBridge<'_>>; MAX_HOST_BRIDGES], usize), AmlError> {
    let mut paths = [None::<Path>; MAX_HOST_BRIDGES];
    let mut count = 0;
    let mut overflow = false;
    for_each_object(aml, &mut |path, object| {
        if let (Some(id), Object::Name(data)) = (path.last(), object) {
            if (id == *b"_HID" || id == *b"_CID") && (names_id(data, PNP0A08) || names_id(data, PNP0A03)) {
                let device = path.parent().unwrap_or(Path::ROOT);
                if !paths[..count].iter().any(|p| *p == Some(device)) {
                    match paths.get_mut(count) {
                        Some(slot) => {
                            *slot = Some(device);
                            count += 1;
                        }
                        None => overflow = true,
                    }
                }
            }
        }
        Walk::Continue
    })?;
    if overflow {
        return Err(AmlError::Limit);
    }
    let mut bridges = [None; MAX_HOST_BRIDGES];
    for (slot, path) in bridges.iter_mut().zip(paths.iter().flatten()) {
        let mut segment: Option<Result<u16, BridgeRefusal>> = None;
        let mut crs: Option<Option<(u8, u8)>> = None;
        let mut osc: Option<Option<&[u8]>> = None;
        let mut seen = [0usize; 3];
        for_each_object(aml, &mut |object_path, object| {
            if object_path.parent() != Some(*path) {
                return Walk::Continue;
            }
            let id = object_path.last().unwrap_or([0; 4]);
            for (n, name) in [*b"_SEG", *b"_CRS", *b"_OSC"].iter().enumerate() {
                seen[n] += usize::from(id == *name);
            }
            match (id, object) {
                (id, Object::Name(data)) if id == *b"_SEG" => {
                    segment = Some(
                        name_integer(data)
                            .and_then(|value| u16::try_from(value).ok())
                            .ok_or(BridgeRefusal::Segment),
                    );
                }
                (id, Object::Method { .. }) if id == *b"_SEG" => segment = Some(Err(BridgeRefusal::Segment)),
                (id, Object::Name(data)) if id == *b"_CRS" => crs = Some(name_buffer(data).and_then(bus_range)),
                (id, Object::Method { .. }) if id == *b"_CRS" => crs = Some(None),
                (id, Object::Method { args, body, .. }) if id == *b"_OSC" => {
                    osc = Some((args == 4).then_some(body));
                }
                _ => {}
            }
            Walk::Continue
        })?;
        let usable = (|| {
            // A later declaration would replace an earlier one, or be an
            // error; either way the value is not certain.
            if seen.iter().any(|&count| count > 1) {
                return Err(BridgeRefusal::Duplicate);
            }
            let segment = segment.unwrap_or(Ok(0))?;
            let buses = crs.flatten().ok_or(BridgeRefusal::BusRange)?;
            let osc = osc.flatten().ok_or(BridgeRefusal::NoOsc)?;
            Ok((segment, buses, osc))
        })();
        *slot = Some(HostBridge { path: *path, usable });
    }
    Ok((bridges, count))
}

/// What the firmware answered to the `_OSC` query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OscAnswer {
    /// The first capability dword as returned.
    pub status: u32,
    /// The control dword as returned: what the firmware would grant.
    pub granted: u32,
}

impl OscAnswer {
    /// Whether the firmware would hand this kernel native PCI Express
    /// hot-plug and the PCI Express capability: both control bits granted,
    /// and no status bit set but the query flag and the capabilities-masked
    /// bit, which a query may return (Linux 6.12 `acpi_run_osc` treats every
    /// other bit as an error). An unknown bit is an error here too.
    pub fn native_hotplug(&self) -> bool {
        self.status & !(OSC_QUERY_ENABLE | OSC_CAPABILITIES_MASKED) == 0
            && self.granted & OSC_REQUESTED == OSC_REQUESTED
    }
}

/// Why the query gave no answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OscError {
    /// The method could not be evaluated within the evaluator's subset.
    Aml(AmlError),
    /// It returned something other than a buffer of exactly the three
    /// dwords given (Linux refuses any other length).
    Shape,
}

/// Evaluate `osc_body` (a host bridge's `_OSC`) in query mode. `wide` is
/// whether the table's revision makes integers 64-bit. `lookup` reads an
/// integer Name the method refers to, if the caller allows it.
pub fn query_osc(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
) -> Result<OscAnswer, OscError> {
    run_osc(osc_body, wide, lookup, OSC_QUERY_ENABLE)
}

/// Proof that a host bridge's firmware handed this kernel native PCI
/// Express hot-plug and the PCI Express capability through a committed
/// (non-query) `_OSC` (ADR-0301): the bridge's segment and bus range.
/// Only [`commit_osc`] makes one, so holding one means that call ran and
/// the firmware granted both controls with no status bit set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommittedOsc {
    segment: u16,
    first_bus: u8,
    last_bus: u8,
}

impl CommittedOsc {
    pub fn segment(&self) -> u16 {
        self.segment
    }

    pub fn buses(&self) -> (u8, u8) {
        (self.first_bus, self.last_bus)
    }
}

/// Commit the request after a query that offered native hot-plug: run
/// `_OSC` again without the query flag, as the PCI Firmware
/// Specification's sequence and Linux's `acpi_pci_osc_control_set` do.
/// This hands hot-plug of the bridge's slots from firmware to this
/// kernel. Nothing runs when `query` did not offer it. The commit's
/// answer must grant both controls and set no status bit at all: in a
/// committed call the capabilities-masked bit means something requested
/// was refused, so it is not accepted either.
pub fn commit_osc(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
    segment: u16,
    (first_bus, last_bus): (u8, u8),
    query: OscAnswer,
) -> Option<(Result<OscAnswer, OscError>, Option<CommittedOsc>)> {
    if !query.native_hotplug() {
        return None;
    }
    let answer = run_osc(osc_body, wide, lookup, 0);
    let committed = match answer {
        Ok(answer) if answer.status == 0 && answer.granted & OSC_REQUESTED == OSC_REQUESTED => {
            Some(CommittedOsc { segment, first_bus, last_bus })
        }
        _ => None,
    };
    Some((answer, committed))
}

fn run_osc(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
    first_dword: u32,
) -> Result<OscAnswer, OscError> {
    let mut frame = Frame::new(wide);
    let mut capabilities = [0u8; 12];
    capabilities[0..4].copy_from_slice(&first_dword.to_le_bytes());
    capabilities[4..8].copy_from_slice(&OSC_SUPPORT.to_le_bytes());
    capabilities[8..12].copy_from_slice(&OSC_REQUESTED.to_le_bytes());
    let uuid = frame.new_buffer(16, &PCI_HOST_BRIDGE_UUID).map_err(OscError::Aml)?;
    let buffer = frame.new_buffer(12, &capabilities).map_err(OscError::Aml)?;
    frame.set_arg(0, uuid);
    frame.set_arg(1, Value::Integer(1));
    frame.set_arg(2, Value::Integer(3));
    frame.set_arg(3, buffer);
    let returned = evaluate(&mut frame, osc_body, lookup).map_err(OscError::Aml)?;
    let bytes = frame.buffer(returned).ok_or(OscError::Shape)?;
    if bytes.len() != 12 {
        return Err(OscError::Shape);
    }
    let dword = |n: usize| u32::from_le_bytes(bytes[4 * n..4 * n + 4].try_into().unwrap());
    Ok(OscAnswer { status: dword(0), granted: dword(2) })
}

#[cfg(test)]
mod tests {
    use crate::aml::eisa_id;
    use crate::aml::test_aml::*;
    use super::*;

    /// QEMU 8.2.2's q35 `_OSC` (`build_q35_osc_method` in
    /// `hw/i386/acpi-build.c`), encoded as its AML builder does.
    fn qemu_q35_osc(native_hotplug: bool) -> Vec<u8> {
        // QEMU's `aml_int(0)` is ZeroOp; other offsets are BytePrefix.
        let cdw = |n: &str, offset: u8| {
            let index = if offset == 0 { vec![0x00] } else { vec![0x0a, offset] };
            cat(&[vec![0x8a, 0x6b], index, seg(n)])
        };
        let mask = 0x1e | u8::from(native_hotplug);
        let uuid = cat(&[vec![0x11], pkg(cat(&[vec![0x0a, 0x10], PCI_HOST_BRIDGE_UUID.to_vec()]))]);
        let inner = cat(&[
            cdw("CDW2", 4),
            cdw("CDW3", 8),
            cat(&[vec![0x70], seg("CDW3"), vec![0x60]]),
            vec![0x7b, 0x60, 0x0a, mask, 0x60],
            if_(vec![0x92, 0x93, 0x69, 0x01], cat(&[vec![0x7d], seg("CDW1"), vec![0x0a, 0x08], seg("CDW1")])),
            if_(cat(&[vec![0x92, 0x93], seg("CDW3"), vec![0x60]]), cat(&[vec![0x7d], seg("CDW1"), vec![0x0a, 0x10], seg("CDW1")])),
            cat(&[vec![0x70, 0x60], seg("CDW3")]),
        ]);
        cat(&[
            cdw("CDW1", 0),
            if_(cat(&[vec![0x93, 0x68], uuid]), inner),
            else_(cat(&[vec![0x7d], seg("CDW1"), vec![0x0a, 0x04], seg("CDW1")])),
            vec![0xa4, 0x6b],
        ])
    }

    fn crs(first: u16, last: u16) -> Vec<u8> {
        let mut d = vec![0x88, 0x0d, 0x00, 0x02, 0x0c, 0x00];
        for v in [0, first, last, 0, last - first + 1] {
            d.extend(v.to_le_bytes());
        }
        d.extend([0x47, 0x01, 0xf8, 0x0c, 0xf8, 0x0c, 0x01, 0x08, 0x79, 0x00]);
        d
    }

    /// The shape of QEMU's q35 DSDT around PCI0: the device with its
    /// `_HID`, `_CID`, `_UID` and `_OSC`, and `_CRS` added in a later
    /// `Scope (\_SB.PCI0)`.
    fn q35_dsdt(native_hotplug: bool) -> Vec<u8> {
        cat(&[
            scope(&["_SB"], true, device("PCI0", cat(&[
                name("_HID", dword(eisa_id(b"PNP0A08"))),
                name("_CID", dword(eisa_id(b"PNP0A03"))),
                name("_UID", vec![0x00]),
                method("_OSC", 4, qemu_q35_osc(native_hotplug)),
            ]))),
            scope(&["_SB", "PCI0"], true, name("_CRS", buffer(&crs(0, 0xff)))),
        ])
    }

    fn query(aml: &[u8]) -> Result<OscAnswer, OscError> {
        let (bridges, count) = host_bridges(aml).unwrap();
        assert_eq!(count, 1);
        let bridge = bridges[0].unwrap();
        assert_eq!(format!("{:?}", bridge.path), "\\_SB_.PCI0");
        let (segment, buses, osc) = bridge.usable.unwrap();
        assert_eq!((segment, buses), (0, (0, 0xff)));
        query_osc(osc, false, &mut |_| None)
    }

    #[test]
    fn qemu_with_acpi_bridge_hotplug_keeps_native_hotplug() {
        // Default q35: everything but native hot-plug is granted, and the
        // firmware says a requested capability was masked.
        let answer = query(&q35_dsdt(false)).unwrap();
        assert_eq!(answer, OscAnswer { status: OSC_QUERY_ENABLE | OSC_CAPABILITIES_MASKED, granted: OSC_PCIE_CAPABILITY });
        assert!(!answer.native_hotplug());
    }

    #[test]
    fn qemu_without_acpi_bridge_hotplug_grants_native_hotplug() {
        let answer = query(&q35_dsdt(true)).unwrap();
        assert_eq!(answer, OscAnswer { status: OSC_QUERY_ENABLE, granted: OSC_REQUESTED });
        assert!(answer.native_hotplug());
    }

    #[test]
    fn a_commit_follows_only_a_query_that_offered_native_hotplug() {
        let osc = |native| {
            let aml = q35_dsdt(native);
            let (bridges, _) = host_bridges(&aml).unwrap();
            let (_, _, body) = bridges[0].unwrap().usable.unwrap();
            body.to_vec()
        };
        // Withheld: nothing is committed or even run.
        let withheld = osc(false);
        let query = query_osc(&withheld, false, &mut |_| None).unwrap();
        assert_eq!(commit_osc(&withheld, false, &mut |_| None, 0, (0, 0xff), query), None);
        // Offered: the commit runs without the query flag, and the
        // firmware's answer (no status bit, both controls) is the proof.
        let offered = osc(true);
        let query = query_osc(&offered, false, &mut |_| None).unwrap();
        let (answer, committed) = commit_osc(&offered, false, &mut |_| None, 0, (0, 0xff), query).unwrap();
        assert_eq!(answer, Ok(OscAnswer { status: 0, granted: OSC_REQUESTED }));
        let committed = committed.unwrap();
        assert_eq!((committed.segment(), committed.buses()), (0, (0, 0xff)));
        // A query that offered it, then a commit the firmware refuses or
        // narrows, gives no proof.
        let refuses = cat(&[
            vec![0x8a, 0x6b, 0x00],
            seg("CDW1"),
            vec![0x8a, 0x6b, 0x0a, 0x08],
            seg("CDW3"),
            // If the query flag is clear, mask the controls and say so.
            if_(cat(&[vec![0x92], seg("CDW1")]), cat(&[
                vec![0x70, 0x0a, 0x10],
                seg("CDW3"),
                vec![0x70, 0x0a, 0x10],
                seg("CDW1"),
            ])),
            vec![0xa4, 0x6b],
        ]);
        let query = query_osc(&refuses, false, &mut |_| None).unwrap();
        assert!(query.native_hotplug());
        let (answer, committed) = commit_osc(&refuses, false, &mut |_| None, 0, (0, 0xff), query).unwrap();
        assert_eq!(answer, Ok(OscAnswer { status: 0x10, granted: 0x10 }));
        assert_eq!(committed, None);
        // A commit whose evaluation needs more than the subset (here a
        // name only read when the query flag is clear) gives no proof.
        let fails = cat(&[
            vec![0x8a, 0x6b, 0x00],
            seg("CDW1"),
            if_(cat(&[vec![0x92], seg("CDW1")]), cat(&[vec![0xa4], seg("FOO_")])),
            vec![0xa4, 0x6b],
        ]);
        let query = query_osc(&fails, false, &mut |_| None).unwrap();
        assert!(query.native_hotplug());
        let (answer, committed) = commit_osc(&fails, false, &mut |_| None, 0, (0, 0xff), query).unwrap();
        assert_eq!(answer, Err(OscError::Aml(AmlError::Unsupported)));
        assert_eq!(committed, None);
    }

    #[test]
    fn a_firmware_error_or_a_partial_grant_is_no_native_hotplug() {
        for (status, granted) in [
            (0x0000_0002, OSC_REQUESTED),
            (0x0000_0004, OSC_REQUESTED),
            (0x0000_0008, OSC_REQUESTED),
            // An unknown status bit is an error, not ignored.
            (0x0000_0020, OSC_REQUESTED),
            (0x8000_0000, OSC_REQUESTED),
            (0, OSC_NATIVE_HOTPLUG),
            (0, OSC_PCIE_CAPABILITY),
            (0, 0),
        ] {
            assert!(!OscAnswer { status, granted }.native_hotplug(), "{status:#x} {granted:#x}");
        }
        assert!(OscAnswer { status: OSC_CAPABILITIES_MASKED, granted: OSC_REQUESTED | 0x0c }.native_hotplug());
    }

    #[test]
    fn a_method_outside_the_subset_gives_no_answer() {
        // An _OSC that stores the granted controls in a global Name, as
        // much firmware does: refused, so no answer.
        let osc = cat(&[
            vec![0x8a, 0x6b, 0x0a, 0x08],
            seg("CDW3"),
            cat(&[vec![0x70], seg("CDW3"), seg("CTRL")]),
            vec![0xa4, 0x6b],
        ]);
        assert_eq!(query_osc(&osc, false, &mut |_| None), Err(OscError::Aml(AmlError::Unsupported)));
        // One that returns an integer, or a short buffer.
        assert_eq!(query_osc(&[0xa4, 0x01], false, &mut |_| None), Err(OscError::Shape));
        let short = cat(&[vec![0xa4], buffer(&[0; 8])]);
        assert_eq!(query_osc(&short, false, &mut |_| None), Err(OscError::Shape));
        let long = cat(&[vec![0xa4], buffer(&[0; 16])]);
        assert_eq!(query_osc(&long, false, &mut |_| None), Err(OscError::Shape));
        // A wrong UUID compare leaves the else branch: invalid UUID set.
        let mut other = qemu_q35_osc(true);
        let at = other.windows(4).position(|w| w == [0x5b, 0x4d, 0xdb, 0x33]).unwrap();
        other[at] ^= 1;
        let answer = query_osc(&other, false, &mut |_| None).unwrap();
        assert_eq!(answer.status & 0x4, 0x4);
        assert!(!answer.native_hotplug());
    }

    #[test]
    fn bridges_that_need_evaluation_are_unusable() {
        let bridge = |body: Vec<u8>| scope(&["_SB"], true, device("PCI0", cat(&[name("_HID", dword(eisa_id(b"PNP0A08"))), body])));
        let osc = method("_OSC", 4, qemu_q35_osc(true));
        let crs_name = name("_CRS", buffer(&crs(0, 0x7f)));
        let usable = |aml: Vec<u8>| host_bridges(&aml).unwrap().0[0].unwrap().usable.map(|(s, b, _)| (s, b));
        assert_eq!(usable(bridge(cat(&[osc.clone(), crs_name.clone()]))), Ok((0, (0, 0x7f))));
        assert_eq!(usable(bridge(cat(&[osc.clone(), crs_name.clone(), name("_SEG", vec![0x0a, 2])]))), Ok((2, (0, 0x7f))));
        assert_eq!(usable(bridge(cat(&[osc.clone(), crs_name.clone(), method("_SEG", 0, vec![0xa4, 0x00])]))), Err(BridgeRefusal::Segment));
        assert_eq!(usable(bridge(cat(&[osc.clone(), crs_name.clone(), name("_SEG", dword(0x10000))]))), Err(BridgeRefusal::Segment));
        assert_eq!(usable(bridge(cat(&[osc.clone(), method("_CRS", 0, vec![0xa4, 0x00])]))), Err(BridgeRefusal::BusRange));
        assert_eq!(usable(bridge(osc.clone())), Err(BridgeRefusal::BusRange));
        assert_eq!(usable(bridge(crs_name.clone())), Err(BridgeRefusal::NoOsc));
        assert_eq!(usable(bridge(cat(&[method("_OSC", 3, vec![]), crs_name.clone()]))), Err(BridgeRefusal::NoOsc));
        // A second declaration of any of the three is not trusted.
        for extra in [crs_name.clone(), osc.clone(), name("_SEG", vec![0x00])] {
            let twice = cat(&[osc.clone(), crs_name.clone(), name("_SEG", vec![0x00]), extra]);
            assert_eq!(usable(bridge(twice)), Err(BridgeRefusal::Duplicate));
        }
        // A device that is not a host bridge is not reported; one named by
        // _CID only is; a table that cannot be walked is an error.
        let other = scope(&["_SB"], true, device("ISA0", name("_HID", dword(eisa_id(b"PNP0A05")))));
        assert_eq!(host_bridges(&other).unwrap().1, 0);
        let by_cid = scope(&["_SB"], true, device("PCI1", name("_CID", b"\x0dPNP0A03\x00".to_vec())));
        assert_eq!(host_bridges(&by_cid).unwrap().1, 1);
        assert!(host_bridges(&[0x70, 0x00]).is_err());
    }
}
