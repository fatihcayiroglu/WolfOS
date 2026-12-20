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
//! nothing. [`osc_handshake`] queries and, only when native hot-plug is
//! offered, commits (ADR-0301); [`grant_covering`] says which committed
//! bridge, if exactly one known bridge, covers a port.
//!
//! The dword layout and bit values are Linux 6.12's (`include/linux/acpi.h`
//! `OSC_*`, `drivers/acpi/pci_root.c`), saved under `refs/linux-v6.12/`.

// Host tests build this file alone; they take the AML reader from beside it.
#[cfg(test)]
#[path = "aml.rs"]
mod aml;

use crate::aml::{
    apertures, bus_range, Aperture, MAX_APERTURES, MAX_BUFFER, MAX_NAMES, evaluate, for_each_object, name_buffer, name_integer, names_id, AmlError, Frame, Object, Path, Value,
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
    /// The bridge's segment and bus range when both are known, whether or
    /// not it is usable for `_OSC`.
    pub range: Option<(u16, (u8, u8))>,
    /// Segment, first and last bus, and the `_OSC` body, or why not.
    pub usable: Result<(u16, (u8, u8), &'a [u8]), BridgeRefusal>,
    /// The memory and I/O ranges its `_CRS` declares it forwards
    /// (ADR-0312), when `_CRS` is a single readable name.
    pub apertures: Option<[Option<Aperture>; MAX_APERTURES]>,
    /// Plain Names under the bridge that its `_OSC` may read or write
    /// (ADR-0313): each a constant integer or a short constant buffer
    /// whose name occurs in the `_OSC` body. Empty when `_OSC` is unusable.
    pub osc_names: OscNames<'a>,
    /// Whether integers are 64-bit in the table that defines `_OSC`
    /// (revision 2 or later), which may not be the DSDT (ADR-0316).
    pub osc_wide: bool,
}

/// One definition block given to [`host_bridges_in`]: its AML (the
/// bytes after the header) and whether its revision makes integers
/// 64-bit.
#[derive(Clone, Copy, Debug)]
pub struct Block<'a> {
    pub aml: &'a [u8],
    pub wide: bool,
}

/// Walk every block in turn, as one namespace; any block this reader
/// cannot walk is an error.
fn for_each_in<'a>(blocks: &[Block<'a>], visit: &mut dyn FnMut(&Path, Object<'a>, bool) -> Walk) -> Result<(), AmlError> {
    for block in blocks {
        for_each_object(block.aml, &mut |path, object| visit(path, object, block.wide))?;
    }
    Ok(())
}

/// A Name's constant value as the table declares it (ADR-0313).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NameData<'a> {
    Integer(u64),
    Buffer(&'a [u8]),
}

/// The Names copied into an `_OSC` evaluation (ADR-0313).
pub type OscNames<'a> = [Option<([u8; 4], NameData<'a>)>; MAX_NAMES];

/// No Names.
pub const NO_NAMES: OscNames<'static> = [None; MAX_NAMES];

/// The plain Names directly under `device` that `osc_body` may refer to
/// (ADR-0313). A Name whose segment does not occur anywhere in the body
/// cannot be referred to by it, so is left out; one whose value is not a
/// constant integer or a buffer of at most [`MAX_BUFFER`] bytes is left
/// out too. A left-out Name the method reads or writes fails the
/// evaluation, as it did before ADR-0313. Names beginning with `_` are
/// the ACPI-defined objects, read only by their own readers.
fn osc_names<'a>(blocks: &[Block<'a>], device: Path, osc_body: &[u8]) -> Result<OscNames<'a>, AmlError> {
    let mut names = NO_NAMES;
    let mut twice = [false; MAX_NAMES];
    let mut count = 0;
    for_each_in(blocks, &mut |path, object, _| {
        let (Some(id), Object::Name(data)) = (path.last(), object) else {
            return Walk::Continue;
        };
        if path.parent() != Some(device) || id[0] == b'_' || !osc_body.windows(4).any(|w| w == id) {
            return Walk::Continue;
        }
        let value = match (name_integer(data), name_buffer(data)) {
            (Some(value), _) => NameData::Integer(value),
            (None, Some(bytes)) if bytes.len() <= MAX_BUFFER => NameData::Buffer(bytes),
            _ => return Walk::Continue,
        };
        // A Name declared twice has no single value: it is dropped below.
        if let Some(n) = names[..count].iter().position(|slot| matches!(slot, Some((n, _)) if *n == id)) {
            twice[n] = true;
            return Walk::Continue;
        }
        if count < MAX_NAMES {
            names[count] = Some((id, value));
            count += 1;
        }
        Walk::Continue
    })?;
    for (slot, twice) in names.iter_mut().zip(twice) {
        if twice {
            *slot = None;
        }
    }
    Ok(names)
}

/// The host bridges in one definition block. A table this reader cannot
/// walk whole is an error, and then no bridge is usable.
#[cfg(test)]
pub fn host_bridges(aml: &[u8]) -> Result<([Option<HostBridge<'_>>; MAX_HOST_BRIDGES], usize), AmlError> {
    host_bridges_in(&[Block { aml, wide: false }])
}

/// The host bridges the DSDT and every SSDT declare together (ADR-0316):
/// one namespace, so a bridge declared in one block may have its `_SEG`,
/// `_CRS`, `_OSC` or Names in another, and an object declared in two
/// blocks is a duplicate. Any block this reader cannot walk whole is an
/// error, and then no bridge is usable, since that block might declare
/// one.
pub fn host_bridges_in<'a>(blocks: &[Block<'a>]) -> Result<([Option<HostBridge<'a>>; MAX_HOST_BRIDGES], usize), AmlError> {
    let mut paths = [None::<Path>; MAX_HOST_BRIDGES];
    let mut count = 0;
    let mut overflow = false;
    for_each_in(blocks, &mut |path, object, _| {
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
        let mut windows: Option<Option<[Option<Aperture>; MAX_APERTURES]>> = None;
        let mut osc: Option<Option<&[u8]>> = None;
        let mut osc_wide = false;
        let mut seen = [0usize; 3];
        for_each_in(blocks, &mut |object_path, object, wide| {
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
                (id, Object::Name(data)) if id == *b"_CRS" => {
                    crs = Some(name_buffer(data).and_then(bus_range));
                    windows = Some(name_buffer(data).and_then(apertures).map(|(found, _)| found));
                }
                (id, Object::Method { .. }) if id == *b"_CRS" => crs = Some(None),
                (id, Object::Method { args, body, .. }) if id == *b"_OSC" => {
                    osc = Some((args == 4).then_some(body));
                    osc_wide = wide;
                }
                _ => {}
            }
            Walk::Continue
        })?;
        let duplicate = seen.iter().any(|&count| count > 1);
        let range = match (segment.unwrap_or(Ok(0)), crs.flatten()) {
            (Ok(segment), Some(buses)) if !duplicate => Some((segment, buses)),
            _ => None,
        };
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
        let apertures = if duplicate { None } else { windows.flatten() };
        let osc_names = match usable {
            Ok((_, _, body)) => osc_names(blocks, *path, body)?,
            Err(_) => NO_NAMES,
        };
        *slot = Some(HostBridge { path: *path, range, usable, apertures, osc_names, osc_wide });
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
#[cfg(test)]
pub fn query_osc(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
) -> Result<OscAnswer, OscError> {
    run_osc(osc_body, wide, lookup, &mut NO_NAMES.clone(), OSC_QUERY_ENABLE)
}

/// Proof that a host bridge's firmware handed this kernel native PCI
/// Express hot-plug and the PCI Express capability through a committed
/// (non-query) `_OSC` (ADR-0301): the bridge's segment and bus range.
/// Only [`osc_handshake`] makes one, so holding one means its query and commit ran and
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

/// Query a bridge's `_OSC`, then commit the request (run it again
/// without the query flag) only when the query offered native hot-plug, as
/// the PCI Firmware Specification's sequence and Linux's
/// `acpi_pci_osc_control_set` do (ADR-0301). The commit asks for the same
/// support and controls as the query. It is accepted only when it grants
/// both controls and sets no status bit at all: in a committed call the
/// capabilities-masked bit means something requested was refused. Query
/// and commit run here together, with the bridge's own segment and bus
/// range, so a proof can come from nothing else.
#[cfg(test)]
pub fn osc_handshake(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
    segment: u16,
    buses: (u8, u8),
) -> (Result<OscAnswer, OscError>, Option<(Result<OscAnswer, OscError>, Option<CommittedOsc>)>) {
    osc_handshake_with_names(osc_body, wide, lookup, &NO_NAMES, segment, buses)
}

/// [`osc_handshake`] for a bridge whose `_OSC` reads or writes Names of
/// its own scope (ADR-0313). The query starts from the table's values;
/// the commit starts from what the query left in them, as one namespace
/// would. Nothing is written back to the firmware's namespace.
pub fn osc_handshake_with_names(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
    names: &OscNames<'_>,
    segment: u16,
    (first_bus, last_bus): (u8, u8),
) -> (Result<OscAnswer, OscError>, Option<(Result<OscAnswer, OscError>, Option<CommittedOsc>)>) {
    let mut names = *names;
    let query = run_osc(osc_body, wide, lookup, &mut names, OSC_QUERY_ENABLE);
    if !matches!(query, Ok(answer) if answer.native_hotplug()) {
        return (query, None);
    }
    let answer = run_osc(osc_body, wide, lookup, &mut names, 0);
    let committed = match answer {
        Ok(answer) if answer.status == 0 && answer.granted & OSC_REQUESTED == OSC_REQUESTED => {
            Some(CommittedOsc { segment, first_bus, last_bus })
        }
        _ => None,
    };
    (query, Some((answer, committed)))
}

/// One host bridge as the boot walk left it: its known range, and the
/// proof of its committed `_OSC`, if any.
#[derive(Clone, Copy, Debug, Default)]
pub struct BridgeOutcome {
    pub range: Option<(u16, (u8, u8))>,
    pub committed: Option<CommittedOsc>,
    /// What the bridge's `_CRS` declares it forwards (ADR-0312).
    pub apertures: Option<[Option<Aperture>; MAX_APERTURES]>,
}

/// The apertures of the one known host bridge whose range holds `bus` of
/// `segment` (ADR-0312), under the same rule as [`grant_covering`]: an
/// unknown range anywhere, or two bridges claiming the bus, gives none.
pub fn apertures_covering(
    bridges: &[BridgeOutcome],
    all_known: bool,
    segment: u16,
    bus: u8,
) -> Option<[Option<Aperture>; MAX_APERTURES]> {
    if !all_known {
        return None;
    }
    let mut claiming = bridges.iter().filter(|bridge| {
        matches!(bridge.range, Some((s, (first, last))) if s == segment && (first..=last).contains(&bus))
    });
    match (claiming.next(), claiming.next()) {
        (Some(bridge), None) => bridge.apertures,
        _ => None,
    }
}

/// The committed `_OSC` that covers a port at `bus` of `segment`, if
/// exactly one known host bridge's range holds that bus and its `_OSC` was
/// committed. When any bridge's range is unknown (`all_known` false), or
/// two bridges, committed or not, claim the bus, there is no grant: the
/// port's host bridge is not certain.
pub fn grant_covering(bridges: &[BridgeOutcome], all_known: bool, segment: u16, bus: u8) -> Option<CommittedOsc> {
    if !all_known {
        return None;
    }
    let mut claiming = bridges.iter().filter(|bridge| {
        matches!(bridge.range, Some((s, (first, last))) if s == segment && (first..=last).contains(&bus))
    });
    match (claiming.next(), claiming.next()) {
        (Some(bridge), None) => bridge.committed.filter(|c| c.segment == segment && (c.first_bus..=c.last_bus).contains(&bus)),
        _ => None,
    }
}

fn run_osc(
    osc_body: &[u8],
    wide: bool,
    lookup: &mut dyn FnMut(&[[u8; 4]]) -> Option<u64>,
    names: &mut OscNames<'_>,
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
    for (name, data) in names.iter().flatten() {
        let value = match *data {
            NameData::Integer(value) => Value::Integer(value),
            NameData::Buffer(bytes) => frame.new_buffer(bytes.len(), bytes).map_err(OscError::Aml)?,
        };
        frame.add_name(*name, value).map_err(OscError::Aml)?;
    }
    let returned = evaluate(&mut frame, osc_body, lookup).map_err(OscError::Aml)?;
    // What the method stored to an integer Name is what the next call
    // would read; buffers cannot be stored to.
    for (name, data) in names.iter_mut().flatten() {
        if let (NameData::Integer(value), Some(Value::Integer(now))) = (data, frame.name_value(*name)) {
            *value = now;
        }
    }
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

    /// An `_OSC` that answers the query as `query` and the commit as
    /// `commit` (first dword, control dword).
    fn scripted_osc(query: (u32, u32), commit: (u32, u32)) -> Vec<u8> {
        let set = |dword: &str, value: u32| cat(&[vec![0x70], dword_const(value), seg(dword)]);
        cat(&[
            vec![0x8a, 0x6b, 0x00],
            seg("CDW1"),
            vec![0x8a, 0x6b, 0x0a, 0x08],
            seg("CDW3"),
            if_(seg("CDW1"), cat(&[set("CDW1", query.0), set("CDW3", query.1)])),
            else_(cat(&[set("CDW1", commit.0), set("CDW3", commit.1)])),
            vec![0xa4, 0x6b],
        ])
    }

    fn dword_const(value: u32) -> Vec<u8> {
        dword(value)
    }

    #[test]
    fn a_commit_follows_only_a_query_that_offered_native_hotplug() {
        let osc = |native| {
            let aml = q35_dsdt(native);
            let (bridges, _) = host_bridges(&aml).unwrap();
            let (_, _, body) = bridges[0].unwrap().usable.unwrap();
            body.to_vec()
        };
        // Withheld: the query answers and nothing is committed or run.
        let (query, commit) = osc_handshake(&osc(false), false, &mut |_| None, 0, (0, 0xff));
        assert!(!query.unwrap().native_hotplug());
        assert!(commit.is_none());
        // Offered: the commit runs without the query flag, and the
        // firmware's answer (no status bit, both controls) is the proof,
        // carrying the bridge's own segment and range.
        let (query, commit) = osc_handshake(&osc(true), false, &mut |_| None, 3, (0x40, 0x7f));
        assert!(query.unwrap().native_hotplug());
        let (answer, committed) = commit.unwrap();
        assert_eq!(answer, Ok(OscAnswer { status: 0, granted: OSC_REQUESTED }));
        let committed = committed.unwrap();
        assert_eq!((committed.segment(), committed.buses()), (3, (0x40, 0x7f)));
    }

    #[test]
    fn a_commit_that_is_not_a_full_clean_grant_gives_no_proof() {
        let offered = (OSC_QUERY_ENABLE, OSC_REQUESTED);
        for commit in [
            (0x10, OSC_REQUESTED),
            (0x01, OSC_REQUESTED),
            (0x02, OSC_REQUESTED),
            (0, OSC_NATIVE_HOTPLUG),
            (0, OSC_PCIE_CAPABILITY),
            (0, 0),
        ] {
            let (_, outcome) = osc_handshake(&scripted_osc(offered, commit), false, &mut |_| None, 0, (0, 0xff));
            let (answer, committed) = outcome.unwrap();
            assert_eq!(answer, Ok(OscAnswer { status: commit.0, granted: commit.1 }), "{commit:x?}");
            assert_eq!(committed, None, "{commit:x?}");
        }
        // The same script with a clean commit is a proof, so the cases
        // above fail on the commit's answer alone.
        let (_, outcome) = osc_handshake(&scripted_osc(offered, (0, OSC_REQUESTED | 0x0c)), false, &mut |_| None, 0, (0, 0xff));
        assert!(outcome.unwrap().1.is_some());
        // A query that does not offer both controls commits nothing.
        for query in [(OSC_QUERY_ENABLE, OSC_NATIVE_HOTPLUG), (OSC_QUERY_ENABLE | 0x02, OSC_REQUESTED)] {
            let (_, outcome) = osc_handshake(&scripted_osc(query, (0, OSC_REQUESTED)), false, &mut |_| None, 0, (0, 0xff));
            assert!(outcome.is_none(), "{query:x?}");
        }
        // A commit whose evaluation needs more than the subset (here a
        // name only read when the query flag is clear) gives no proof.
        let fails = cat(&[
            vec![0x8a, 0x6b, 0x00],
            seg("CDW1"),
            if_(cat(&[vec![0x92], seg("CDW1")]), cat(&[vec![0xa4], seg("FOO_")])),
            vec![0xa4, 0x6b],
        ]);
        let (query, outcome) = osc_handshake(&fails, false, &mut |_| None, 0, (0, 0xff));
        assert!(query.unwrap().native_hotplug());
        let (answer, committed) = outcome.unwrap();
        assert_eq!(answer, Err(OscError::Aml(AmlError::Unsupported)));
        assert_eq!(committed, None);
    }

    #[test]
    fn a_grant_covers_a_bus_only_under_one_known_committed_bridge() {
        let committed = |segment, first, last| {
            let (_, outcome) =
                osc_handshake(&scripted_osc((1, OSC_REQUESTED), (0, OSC_REQUESTED)), false, &mut |_| None, segment, (first, last));
            outcome.unwrap().1.unwrap()
        };
        let bridge = |segment, first, last, done: bool| BridgeOutcome {
            range: Some((segment, (first, last))),
            committed: done.then(|| committed(segment, first, last)),
            apertures: None,
        };
        let pci0 = bridge(0, 0x00, 0x7f, true);
        let pci1 = bridge(0, 0x80, 0xff, false);
        let seg1 = bridge(1, 0x00, 0xff, true);
        let set = [pci0, pci1, seg1];
        assert_eq!(grant_covering(&set, true, 0, 0x00).map(|c| c.buses()), Some((0, 0x7f)));
        assert_eq!(grant_covering(&set, true, 0, 0x7f).map(|c| c.buses()), Some((0, 0x7f)));
        // Under the bridge that was not committed, or past every range.
        assert_eq!(grant_covering(&set, true, 0, 0x80), None);
        assert_eq!(grant_covering(&set, true, 2, 0x00), None);
        assert_eq!(grant_covering(&set, true, 1, 0x10).map(|c| c.segment()), Some(1));
        // A bridge with an unknown range anywhere: no grant at all.
        assert_eq!(grant_covering(&set, false, 0, 0x00), None);
        // Two bridges claim the bus, even if only one was committed.
        let overlapping = [pci0, bridge(0, 0x40, 0xff, false)];
        assert_eq!(grant_covering(&overlapping, true, 0, 0x50), None);
        assert_eq!(grant_covering(&overlapping, true, 0, 0x10).map(|c| c.buses()), Some((0, 0x7f)));
        // A proof for another range than the bridge's own is not used.
        let mismatched = [BridgeOutcome { range: Some((0, (0, 0xff))), committed: Some(committed(0, 0x80, 0xff)), apertures: None }];
        assert_eq!(grant_covering(&mismatched, true, 0, 0x10), None);
    }

    #[test]
    fn a_bridge_range_is_known_apart_from_its_osc() {
        let bridge = |body: Vec<u8>| scope(&["_SB"], true, device("PCI0", cat(&[name("_HID", dword(eisa_id(b"PNP0A08"))), body])));
        let crs_name = name("_CRS", buffer(&crs(0, 0x7f)));
        let only_crs = bridge(crs_name.clone());
        let found = host_bridges(&only_crs).unwrap().0[0].unwrap();
        assert_eq!(found.range, Some((0, (0, 0x7f))));
        assert_eq!(found.usable.map(|_| ()), Err(BridgeRefusal::NoOsc));
        let crs_method = bridge(method("_CRS", 0, vec![0xa4, 0x00]));
        assert_eq!(host_bridges(&crs_method).unwrap().0[0].unwrap().range, None);
        let twice = bridge(cat(&[crs_name.clone(), crs_name]));
        assert_eq!(host_bridges(&twice).unwrap().0[0].unwrap().range, None);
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

    #[test]
    fn apertures_follow_the_one_bridge_that_owns_the_bus() {
        let window = |min: u64, max: u64| {
            let mut list = [None; MAX_APERTURES];
            list[0] = Some(Aperture { kind: crate::aml::ApertureKind::Memory, min, max });
            Some(list)
        };
        let pci0 = BridgeOutcome { range: Some((0, (0, 0x7f))), committed: None, apertures: window(0x8000_0000, 0x8fff_ffff) };
        let pci1 = BridgeOutcome { range: Some((0, (0x80, 0xff))), committed: None, apertures: window(0x9000_0000, 0x9fff_ffff) };
        let set = [pci0, pci1];
        assert_eq!(apertures_covering(&set, true, 0, 0x10), pci0.apertures);
        assert_eq!(apertures_covering(&set, true, 0, 0x90), pci1.apertures);
        assert_eq!(apertures_covering(&set, false, 0, 0x10), None, "an unknown range anywhere");
        assert_eq!(apertures_covering(&set, true, 1, 0x10), None, "another segment");
        let overlapping = [pci0, BridgeOutcome { range: Some((0, (0x00, 0xff))), ..pci1 }];
        assert_eq!(apertures_covering(&overlapping, true, 0, 0x10), None, "two bridges claim the bus");
    }


    /// The `_OSC` of EDK2's SbsaQemu DSDT (edk2-platforms b57becab,
    /// `Silicon/Qemu/SbsaQemu/AcpiTables/Dsdt.asl`, saved under
    /// `refs/edk2-platforms-b57becab/`), encoded as iASL encodes its ASL:
    /// it keeps the support and control dwords in `SUPP` and `CTRL`, Names
    /// of the bridge's own scope (ADR-0313). `needs` is the support bits
    /// it wants before it offers native hot-plug: 0x16 (ASPM, clock power
    /// management, MSI) in the original.
    fn sbsa_qemu_osc(needs: u8) -> Vec<u8> {
        let cdw = |n: &str, offset: u8| {
            let index = if offset == 0 { vec![0x00] } else { vec![0x0a, offset] };
            cat(&[vec![0x8a, 0x6b], index, seg(n)])
        };
        let and = |name: &str, mask: u8| cat(&[vec![0x7b], seg(name), vec![0x0a, mask], seg(name)]);
        let or = |name: &str, bits: u8| cat(&[vec![0x7d], seg(name), vec![0x0a, bits], seg(name)]);
        let uuid = cat(&[vec![0x11], pkg(cat(&[vec![0x0a, 0x10], PCI_HOST_BRIDGE_UUID.to_vec()]))]);
        let inner = cat(&[
            cdw("CDW1", 0),
            cdw("CDW2", 4),
            cdw("CDW3", 8),
            cat(&[vec![0x70], seg("CDW2"), seg("SUPP")]),
            cat(&[vec![0x70], seg("CDW3"), seg("CTRL")]),
            if_(cat(&[vec![0x92, 0x93, 0x7b], seg("SUPP"), vec![0x0a, needs, 0x00, 0x0a, needs]]), and("CTRL", 0x1e)),
            and("CTRL", 0x1d),
            if_(vec![0x92, 0x93, 0x69, 0x01], or("CDW1", 0x08)),
            if_(cat(&[vec![0x92, 0x93], seg("CDW3"), seg("CTRL")]), or("CDW1", 0x10)),
            cat(&[vec![0x70], seg("CTRL"), seg("CDW3")]),
            vec![0xa4, 0x6b],
        ]);
        cat(&[
            if_(cat(&[vec![0x93, 0x68], uuid]), inner),
            else_(cat(&[or("CDW1", 0x04), vec![0xa4, 0x6b]])),
        ])
    }

    /// SbsaQemu's PCI0 around its `_OSC`, with `extra` added in its scope.
    fn sbsa_qemu_dsdt(needs: u8, extra: Vec<u8>) -> Vec<u8> {
        scope(&["_SB"], true, device("PCI0", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CID", dword(eisa_id(b"PNP0A03"))),
            name("_SEG", vec![0x00]),
            name("_CRS", buffer(&crs(0, 0xff))),
            name("SUPP", vec![0x00]),
            name("CTRL", vec![0x00]),
            extra,
            method("_OSC", 4, sbsa_qemu_osc(needs)),
        ])))
    }

    fn handshake(aml: &[u8]) -> (Result<OscAnswer, OscError>, Option<(Result<OscAnswer, OscError>, Option<CommittedOsc>)>) {
        let (bridges, count) = host_bridges(aml).unwrap();
        assert_eq!(count, 1);
        let bridge = bridges[0].unwrap();
        let (segment, buses, osc) = bridge.usable.unwrap();
        osc_handshake_with_names(osc, true, &mut |_| None, &bridge.osc_names, segment, buses)
    }

    #[test]
    fn firmware_that_keeps_its_dwords_in_names_is_evaluated() {
        let aml = sbsa_qemu_dsdt(0x16, vec![]);
        let bridge = host_bridges(&aml).unwrap().0[0].unwrap();
        let names: Vec<_> = bridge.osc_names.iter().flatten().copied().collect();
        assert_eq!(names, [(*b"SUPP", NameData::Integer(0)), (*b"CTRL", NameData::Integer(0))]);
        // Before ADR-0313 this firmware gave no answer at all.
        let (_, _, osc) = bridge.usable.unwrap();
        assert_eq!(query_osc(osc, true, &mut |_| None), Err(OscError::Aml(AmlError::Unsupported)));
        // This kernel claims neither ASPM nor clock power management, so the
        // firmware keeps native hot-plug and grants the PCI Express
        // capability, saying a requested control was masked; nothing is
        // committed.
        let (query, commit) = handshake(&aml);
        assert_eq!(query, Ok(OscAnswer { status: OSC_QUERY_ENABLE | OSC_CAPABILITIES_MASKED, granted: OSC_PCIE_CAPABILITY }));
        assert!(commit.is_none());
        // The bridge's own copy is untouched: the stores changed the
        // evaluation's copy only.
        assert_eq!(bridge.osc_names, host_bridges(&aml).unwrap().0[0].unwrap().osc_names);
    }

    #[test]
    fn named_firmware_that_offers_native_hotplug_is_committed() {
        // The same method, wanting only what this kernel claims (MSI).
        let (query, commit) = handshake(&sbsa_qemu_dsdt(0x10, vec![]));
        assert_eq!(query, Ok(OscAnswer { status: OSC_QUERY_ENABLE, granted: OSC_REQUESTED }));
        let (answer, proof) = commit.unwrap();
        assert_eq!(answer, Ok(OscAnswer { status: 0, granted: OSC_REQUESTED }));
        let proof = proof.unwrap();
        assert_eq!((proof.segment(), proof.buses()), (0, (0, 0xff)));
    }

    #[test]
    fn the_commit_reads_what_the_query_stored() {
        // Firmware that remembers the query's control dword in OSCQ and, on
        // the commit, refuses a request that differs from it.
        let osc = cat(&[
            vec![0x8a, 0x6b, 0x00], seg("CDW1"),
            vec![0x8a, 0x6b, 0x0a, 0x08], seg("CDW3"),
            if_(cat(&[vec![0x7b], seg("CDW1"), vec![0x01, 0x00]]), cat(&[vec![0x70], seg("CDW3"), seg("OSCQ")])),
            else_(if_(cat(&[vec![0x92, 0x93], seg("CDW3"), seg("OSCQ")]), cat(&[vec![0x70, 0x0a, 0x10], seg("CDW1")]))),
            vec![0xa4, 0x6b],
        ]);
        let dsdt = |initial: u8| scope(&["_SB"], true, device("PCI0", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CRS", buffer(&crs(0, 0xff))),
            name("OSCQ", vec![0x0a, initial]),
            method("_OSC", 4, osc.clone()),
        ])));
        // The table's value differs from the request; the query's store is
        // what the commit sees, so the commit is clean.
        let (query, commit) = handshake(&dsdt(0x55));
        assert_eq!(query, Ok(OscAnswer { status: OSC_QUERY_ENABLE, granted: OSC_REQUESTED }));
        let (answer, proof) = commit.unwrap();
        assert_eq!(answer, Ok(OscAnswer { status: 0, granted: OSC_REQUESTED }));
        assert!(proof.is_some());
    }

    #[test]
    fn names_the_firmware_does_not_pin_down_are_not_copied() {
        let names = |extra: Vec<u8>| {
            let aml = sbsa_qemu_dsdt(0x10, extra);
            let bridge = host_bridges(&aml).unwrap().0[0].unwrap();
            bridge.osc_names.iter().flatten().map(|(n, _)| *n).collect::<Vec<_>>()
        };
        // A Name the method never mentions, a package, and a buffer longer
        // than an evaluation holds are left out.
        assert_eq!(names(name("UNUS", vec![0x01])), [*b"SUPP", *b"CTRL"]);
        assert_eq!(names(name("SUPP", vec![0x01])), [*b"CTRL"], "a Name declared twice is dropped");
        // A Name declared twice has no single value: the method then
        // cannot read it, and gives no answer.
        assert_eq!(handshake(&sbsa_qemu_dsdt(0x10, name("SUPP", vec![0x01]))).0, Err(OscError::Aml(AmlError::Unsupported)));
        // Names in a parent scope are not the bridge's.
        let parent = cat(&[
            scope(&["_SB"], true, cat(&[name("SUPP", vec![0x00]), name("CTRL", vec![0x00]), device("PCI0", cat(&[
                name("_HID", dword(eisa_id(b"PNP0A08"))),
                name("_CRS", buffer(&crs(0, 0xff))),
                method("_OSC", 4, sbsa_qemu_osc(0x10)),
            ]))])),
        ]);
        let bridge = host_bridges(&parent).unwrap().0[0].unwrap();
        assert_eq!(bridge.osc_names, NO_NAMES);
        assert_eq!(handshake(&parent).0, Err(OscError::Aml(AmlError::Unsupported)));
        // A package or a long buffer under the bridge is not copied, so a
        // method that reads it fails.
        let osc_reading = |data: Vec<u8>| scope(&["_SB"], true, device("PCI0", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CRS", buffer(&crs(0, 0xff))),
            name("BLOB", data),
            method("_OSC", 4, cat(&[vec![0x70], seg("BLOB"), vec![0x60, 0xa4, 0x6b]])),
        ])));
        for data in [vec![0x12, 0x03, 0x01, 0x01], buffer(&[0; 65])] {
            let aml = osc_reading(data);
            assert_eq!(host_bridges(&aml).unwrap().0[0].unwrap().osc_names, NO_NAMES);
            assert_eq!(handshake(&aml).0, Err(OscError::Aml(AmlError::Unsupported)));
        }
        let aml = osc_reading(buffer(&[0; 64]));
        assert!(matches!(host_bridges(&aml).unwrap().0[0].unwrap().osc_names[0], Some((n, NameData::Buffer(b))) if n == *b"BLOB" && b.len() == 64));
    }

    #[test]
    fn a_copied_name_takes_only_what_it_held() {
        let bridge_with = |data: Vec<u8>, body: Vec<u8>| scope(&["_SB"], true, device("PCI0", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CRS", buffer(&crs(0, 0xff))),
            name("KEEP", data),
            method("_OSC", 4, cat(&[vec![0x8a, 0x6b, 0x00], seg("CDW1"), body, vec![0xa4, 0x6b]])),
        ])));
        // A buffer stored into an integer Name, and anything stored into a
        // buffer Name, is refused.
        let into_integer = bridge_with(vec![0x00], cat(&[vec![0x70, 0x6b], seg("KEEP")]));
        assert_eq!(handshake(&into_integer).0, Err(OscError::Aml(AmlError::Unsupported)));
        let into_buffer = bridge_with(buffer(&[1, 2, 3, 4]), cat(&[vec![0x70, 0x01], seg("KEEP")]));
        assert_eq!(handshake(&into_buffer).0, Err(OscError::Aml(AmlError::Unsupported)));
        // A buffer Name can be read and compared: the method reports the
        // UUID it was given equals the one it keeps.
        let uuid = buffer(&PCI_HOST_BRIDGE_UUID);
        let compare = bridge_with(uuid, if_(cat(&[vec![0x93, 0x68], seg("KEEP")]), cat(&[
            vec![0x8a, 0x6b, 0x0a, 0x08], seg("CDW3"),
            vec![0x70, 0x0a, 0x00], seg("CDW1"),
        ])));
        assert_eq!(handshake(&compare).0, Ok(OscAnswer { status: 0, granted: OSC_REQUESTED }));
    }

    #[test]
    fn a_bridge_may_be_completed_in_an_ssdt_and_ssdts_may_add_bridges() {
        let dsdt = scope(&["_SB"], true, device("PCI0", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("SUPP", vec![0x00]),
        ])));
        // The bridge's _CRS, its _OSC and a Name its _OSC reads come from an SSDT.
        let ssdt = scope(&["_SB", "PCI0"], true, cat(&[
            name("_CRS", buffer(&crs(0, 0x7f))),
            name("CTRL", vec![0x00]),
            method("_OSC", 4, sbsa_qemu_osc(0x10)),
        ]));
        let blocks = [Block { aml: &dsdt, wide: false }, Block { aml: &ssdt, wide: true }];
        let (bridges, count) = host_bridges_in(&blocks).unwrap();
        assert_eq!(count, 1);
        let bridge = bridges[0].unwrap();
        let (segment, buses, osc) = bridge.usable.unwrap();
        assert_eq!((segment, buses), (0, (0, 0x7f)));
        assert!(bridge.osc_wide, "the width of the table that defines _OSC");
        let names: Vec<_> = bridge.osc_names.iter().flatten().map(|(n, _)| *n).collect();
        assert_eq!(names, [*b"SUPP", *b"CTRL"]);
        let (query, commit) = osc_handshake_with_names(osc, bridge.osc_wide, &mut |_| None, &bridge.osc_names, segment, buses);
        assert_eq!(query, Ok(OscAnswer { status: OSC_QUERY_ENABLE, granted: OSC_REQUESTED }));
        assert!(commit.unwrap().1.is_some());
        // A second host bridge declared only in an SSDT is found.
        let second = scope(&["_SB"], true, device("PCI1", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CRS", buffer(&crs(0x80, 0xff))),
        ])));
        let blocks = [Block { aml: &dsdt, wide: false }, Block { aml: &ssdt, wide: true }, Block { aml: &second, wide: true }];
        let (bridges, count) = host_bridges_in(&blocks).unwrap();
        assert_eq!(count, 2);
        assert_eq!(bridges[1].unwrap().range, Some((0, (0x80, 0xff))));
        assert_eq!(bridges[1].unwrap().usable.map(|_| ()), Err(BridgeRefusal::NoOsc));
    }

    #[test]
    fn what_two_blocks_both_declare_or_one_block_hides_is_not_trusted() {
        let dsdt = sbsa_qemu_dsdt(0x10, vec![]);
        // An SSDT declaring _OSC again under the same bridge: a duplicate.
        let again = scope(&["_SB", "PCI0"], true, method("_OSC", 4, qemu_q35_osc(true)));
        let bridge = host_bridges_in(&[Block { aml: &dsdt, wide: true }, Block { aml: &again, wide: true }]).unwrap().0[0].unwrap();
        assert_eq!(bridge.usable.map(|_| ()), Err(BridgeRefusal::Duplicate));
        assert_eq!(bridge.range, None);
        // An SSDT this reader cannot walk might declare a bridge: nothing
        // is usable.
        assert!(host_bridges_in(&[Block { aml: &dsdt, wide: true }, Block { aml: &[0x70, 0x00], wide: true }]).is_err());
        // An SSDT bridge claiming the DSDT bridge's buses makes the bus
        // unowned for any grant.
        let overlap = scope(&["_SB"], true, device("PCI1", cat(&[
            name("_HID", dword(eisa_id(b"PNP0A08"))),
            name("_CRS", buffer(&crs(0x80, 0xff))),
        ])));
        let (bridges, count) = host_bridges_in(&[Block { aml: &dsdt, wide: true }, Block { aml: &overlap, wide: true }]).unwrap();
        let outcomes: Vec<BridgeOutcome> = bridges[..count].iter().flatten().map(|bridge| {
            let (segment, buses, osc) = bridge.usable.unwrap_or((0, (0, 0), &[]));
            let committed = if osc.is_empty() {
                None
            } else {
                osc_handshake_with_names(osc, true, &mut |_| None, &bridge.osc_names, segment, buses).1.and_then(|(_, c)| c)
            };
            BridgeOutcome { range: bridge.range, committed, apertures: None }
        }).collect();
        assert!(outcomes[0].committed.is_some());
        assert!(grant_covering(&outcomes, true, 0, 0x10).is_some());
        assert_eq!(grant_covering(&outcomes, true, 0, 0x90), None, "two bridges claim the bus");
    }


    #[test]
    fn the_qemu_proofs_ssdt_declares_an_unusable_second_bridge() {
        // The body of the SSDT `scripts/pcie_hotplug_smoke.py` adds with
        // QEMU's -acpitable (ADR-0316): \_SB.PCI1, buses 0xf0-0xff, no _OSC.
        let ssdt: &[u8] = &[0x10, 0x45, 0x03, 0x5c, 0x5f, 0x53, 0x42, 0x5f, 0x5b, 0x82, 0x4c, 0x02, 0x50, 0x43, 0x49, 0x31, 0x08, 0x5f, 0x48, 0x49, 0x44, 0x0c, 0x41, 0xd0, 0x0a, 0x08, 0x08, 0x5f, 0x43, 0x52, 0x53, 0x11, 0x46, 0x01, 0x0a, 0x12, 0x88, 0x0d, 0x00, 0x02, 0x0c, 0x00, 0x00, 0x00, 0xf0, 0x00, 0xff, 0x00, 0x00, 0x00, 0x10, 0x00, 0x79, 0x00];
        let dsdt = sbsa_qemu_dsdt(0x10, vec![]);
        let (bridges, count) = host_bridges_in(&[Block { aml: &dsdt, wide: true }, Block { aml: ssdt, wide: true }]).unwrap();
        assert_eq!(count, 2);
        let pci1 = bridges[1].unwrap();
        assert_eq!(format!("{:?}", pci1.path), "\\_SB_.PCI1");
        assert_eq!(pci1.range, Some((0, (0xf0, 0xff))));
        assert_eq!(pci1.usable.map(|_| ()), Err(BridgeRefusal::NoOsc));
    }
}
