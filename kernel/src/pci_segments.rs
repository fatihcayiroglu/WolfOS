//! Segment-aware PCI enumeration (ADR-0321).
//!
//! Legacy configuration mechanism #1 (ports 0xcf8/0xcfc) reaches segment 0
//! only. A platform with more than one PCI segment declares each in MCFG,
//! and its functions are reachable only through ECAM. This module walks
//! every bus of every declared region, function by function, through a
//! reader the caller supplies, and reports what answers.
//!
//! Pure and read-only: the reader returns a function's identity dwords
//! and nothing here writes configuration space. The kernel's reader maps
//! one function's ECAM page at a time (`ecam_window`); the host tests use
//! a table.
//!
//! The walk fails closed on firmware it cannot read unambiguously:
//!
//! - A region whose start bus is above its end bus, or two regions that
//!   cover the same bus of the same segment, refuse the whole scan: which
//!   window answers for that bus would be a guess.
//! - More segments than [`MAX_SEGMENTS`] refuse the scan rather than
//!   leaving some unreported.
//!
//! Header encodings are those of Linux 6.12's `include/uapi/linux/pci_regs.h`
//! (`wolfos/refs/linux-v6.12`): the vendor and device ids at 0x00, class
//! and revision at 0x08, the header type in bits 23..16 of 0x0c with bit 7
//! marking a multi-function device and type 1 a PCI-to-PCI bridge, a type
//! 1 header's primary, secondary and subordinate bus numbers in bits 7..0,
//! 15..8 and 23..16 of 0x18, and a type 0 header's subsystem ids at 0x2c.

/// Segments one scan reports.
pub const MAX_SEGMENTS: usize = 8;

/// Header type field values (`PCI_HEADER_TYPE_*`).
const HEADER_TYPE_MASK: u32 = 0x7f;
const HEADER_NORMAL: u32 = 0;
const HEADER_BRIDGE: u32 = 1;
const HEADER_MULTI_FUNCTION: u32 = 0x80;
/// Vendor id a function still completing its reset returns to a
/// configuration read with Configuration Request Retry Status enabled.
const VENDOR_RETRY: u32 = 0x0001;

/// One region of configuration space: a segment and a bus range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    pub segment: u16,
    pub start_bus: u8,
    pub end_bus: u8,
}

/// A function's identity dwords: 0x00, 0x08, 0x0c, 0x18 and 0x2c.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Words {
    pub id: u32,
    pub class_rev: u32,
    pub header: u32,
    pub buses: u32,
    pub subsystem: u32,
}

impl Words {
    /// What an absent function reads as.
    #[cfg(test)]
    pub const ABSENT: Self = Self { id: u32::MAX, class_rev: u32::MAX, header: u32::MAX, buses: u32::MAX, subsystem: u32::MAX };
}

/// Why a reader could not return a function's dwords.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    /// This function's window could not be opened; the scan goes on.
    Unreadable,
    /// The reader could not restore its own state. The scan stops at once.
    Rollback,
}

/// Reads one function's identity dwords.
pub trait FunctionWords {
    fn words(&mut self, segment: u16, bus: u8, device: u8, function: u8) -> Result<Words, Fault>;
}

/// One function that answered.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Function {
    pub segment: u16,
    pub bus: u8,
    pub device: u8,
    pub function: u8,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_rev: u32,
    pub subsystem: u32,
    pub header_type: u8,
    /// For a type 1 header: its secondary and subordinate bus numbers.
    pub bridge: Option<(u8, u8)>,
}

/// What one segment's walk found.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SegmentTally {
    pub segment: u16,
    /// Buses walked, across every region of the segment.
    pub buses: u16,
    pub functions: u32,
    pub bridges: u32,
    /// Endpoints: type 0 headers.
    pub endpoints: u32,
    /// Bridges whose secondary or subordinate bus lies outside every
    /// region of the segment, or below the bridge's own bus. Their
    /// buses are not reachable through this segment's ECAM.
    pub bridges_outside: u32,
    /// Functions still returning Configuration Request Retry Status.
    pub retrying: u32,
    /// Functions whose window the reader could not open.
    pub unreadable: u32,
    /// Headers of a type the walk does not classify (neither 0 nor 1).
    pub other_headers: u32,
}

/// Why a scan was refused before any function was read.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScanError {
    /// A region's start bus is above its end bus.
    InvertedRegion { segment: u16 },
    /// Two regions cover a bus of the same segment.
    OverlappingRegions { segment: u16 },
    /// More segments are declared than one scan reports.
    TooManySegments,
    /// The reader could not restore its own state.
    Rollback,
}

/// The tallies of every segment a scan walked, in the order the segments
/// were first declared.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Scan {
    pub segments: [Option<SegmentTally>; MAX_SEGMENTS],
}

impl Scan {
    pub fn tallies(&self) -> impl Iterator<Item = &SegmentTally> {
        self.segments.iter().flatten()
    }

    pub fn functions(&self) -> u32 {
        self.tallies().map(|tally| tally.functions).sum()
    }

    #[cfg(test)]
    pub fn segment(&self, segment: u16) -> Option<&SegmentTally> {
        self.tallies().find(|tally| tally.segment == segment)
    }
}

/// Check `regions` and return the distinct segments they declare.
pub fn check_regions(regions: &[Region]) -> Result<[Option<u16>; MAX_SEGMENTS], ScanError> {
    let mut segments = [None; MAX_SEGMENTS];
    for (index, region) in regions.iter().enumerate() {
        if region.start_bus > region.end_bus {
            return Err(ScanError::InvertedRegion { segment: region.segment });
        }
        if regions[..index].iter().any(|other| {
            other.segment == region.segment && other.start_bus <= region.end_bus && region.start_bus <= other.end_bus
        }) {
            return Err(ScanError::OverlappingRegions { segment: region.segment });
        }
        if !segments.iter().flatten().any(|segment| *segment == region.segment) {
            let slot = segments.iter_mut().find(|slot| slot.is_none()).ok_or(ScanError::TooManySegments)?;
            *slot = Some(region.segment);
        }
    }
    Ok(segments)
}

fn covered(regions: &[Region], segment: u16, bus: u8) -> bool {
    regions.iter().any(|region| region.segment == segment && (region.start_bus..=region.end_bus).contains(&bus))
}

/// Walk every bus of every region and call `visit` for each function
/// that answers, in segment, bus, device and function order within each
/// region. Function 0 is read first; the other seven are read only when
/// its header marks the device multi-function.
pub fn scan(
    reader: &mut impl FunctionWords,
    regions: &[Region],
    mut visit: impl FnMut(&Function),
) -> Result<Scan, ScanError> {
    let segments = check_regions(regions)?;
    let mut result = Scan::default();
    for (slot, segment) in result.segments.iter_mut().zip(segments) {
        let Some(segment) = segment else { continue };
        let mut tally = SegmentTally { segment, ..SegmentTally::default() };
        for region in regions.iter().filter(|region| region.segment == segment) {
            for bus in region.start_bus..=region.end_bus {
                tally.buses += 1;
                for device in 0..32u8 {
                    let Some(header) = read_function(reader, regions, &mut tally, &mut visit, (segment, bus, device, 0))? else {
                        continue;
                    };
                    if header & HEADER_MULTI_FUNCTION == 0 {
                        continue;
                    }
                    for function in 1..8u8 {
                        read_function(reader, regions, &mut tally, &mut visit, (segment, bus, device, function))?;
                    }
                }
            }
        }
        *slot = Some(tally);
    }
    Ok(result)
}

/// Read one function, count it and visit it. The header type byte of an
/// answering function, `None` for one that does not answer.
fn read_function(
    reader: &mut impl FunctionWords,
    regions: &[Region],
    tally: &mut SegmentTally,
    visit: &mut impl FnMut(&Function),
    (segment, bus, device, function): (u16, u8, u8, u8),
) -> Result<Option<u32>, ScanError> {
    let words = match reader.words(segment, bus, device, function) {
        Ok(words) => words,
        Err(Fault::Unreadable) => {
            tally.unreadable += 1;
            return Ok(None);
        }
        Err(Fault::Rollback) => return Err(ScanError::Rollback),
    };
    let vendor = words.id & 0xffff;
    if words.id == u32::MAX || vendor == 0xffff || vendor == 0 {
        return Ok(None);
    }
    if vendor == VENDOR_RETRY {
        tally.retrying += 1;
        return Ok(None);
    }
    if words.header == u32::MAX {
        // It answered its id and then vanished: count it unreadable.
        tally.unreadable += 1;
        return Ok(None);
    }
    let header = (words.header >> 16) & 0xff;
    let bridge = match header & HEADER_TYPE_MASK {
        HEADER_NORMAL => {
            tally.endpoints += 1;
            None
        }
        HEADER_BRIDGE => {
            tally.bridges += 1;
            let secondary = ((words.buses >> 8) & 0xff) as u8;
            let subordinate = ((words.buses >> 16) & 0xff) as u8;
            if secondary <= bus
                || subordinate < secondary
                || !covered(regions, segment, secondary)
                || !covered(regions, segment, subordinate)
            {
                tally.bridges_outside += 1;
            }
            Some((secondary, subordinate))
        }
        _ => {
            tally.other_headers += 1;
            None
        }
    };
    tally.functions += 1;
    visit(&Function {
        segment,
        bus,
        device,
        function,
        vendor_id: vendor as u16,
        device_id: (words.id >> 16) as u16,
        class_rev: words.class_rev,
        subsystem: if header & HEADER_TYPE_MASK == HEADER_NORMAL { words.subsystem } else { 0 },
        header_type: header as u8,
        bridge,
    });
    Ok(Some(header))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configuration space as a list of answering functions.
    struct Table<'a> {
        functions: &'a [((u16, u8, u8, u8), Words)],
        unreadable: &'a [(u16, u8, u8, u8)],
        rollback_at: Option<(u16, u8, u8, u8)>,
        reads: u32,
    }

    impl<'a> Table<'a> {
        fn new(functions: &'a [((u16, u8, u8, u8), Words)]) -> Self {
            Self { functions, unreadable: &[], rollback_at: None, reads: 0 }
        }
    }

    impl FunctionWords for Table<'_> {
        fn words(&mut self, segment: u16, bus: u8, device: u8, function: u8) -> Result<Words, Fault> {
            self.reads += 1;
            let at = (segment, bus, device, function);
            if self.rollback_at == Some(at) {
                return Err(Fault::Rollback);
            }
            if self.unreadable.contains(&at) {
                return Err(Fault::Unreadable);
            }
            Ok(self.functions.iter().find(|(where_, _)| *where_ == at).map_or(Words::ABSENT, |(_, words)| *words))
        }
    }

    const fn endpoint(id: u32, class_rev: u32, multi: bool) -> Words {
        Words {
            id,
            class_rev,
            header: if multi { 0x0080_0000 } else { 0 },
            buses: 0,
            subsystem: 0x1100_1af4,
        }
    }

    const fn bridge(primary: u8, secondary: u8, subordinate: u8) -> Words {
        Words {
            id: 0x000c_1b36,
            class_rev: 0x0604_0000,
            header: 0x0001_0000,
            buses: (subordinate as u32) << 16 | (secondary as u32) << 8 | primary as u32,
            subsystem: 0xdead_beef,
        }
    }

    const ALL_SEG0: Region = Region { segment: 0, start_bus: 0, end_bus: 255 };

    fn collect(reader: &mut impl FunctionWords, regions: &[Region]) -> (Result<Scan, ScanError>, Vec<Function>) {
        let mut seen = Vec::new();
        let result = scan(reader, regions, |function| seen.push(*function));
        (result, seen)
    }

    #[test]
    fn a_single_segment_walk_finds_every_function_in_order() {
        let space = [
            ((0, 0, 0, 0), endpoint(0x29c0_8086, 0x0600_0000, false)),
            ((0, 0, 1, 0), bridge(0, 1, 1)),
            ((0, 0, 0x1f, 0), endpoint(0x2918_8086, 0x0601_0002, true)),
            ((0, 0, 0x1f, 2), endpoint(0x2922_8086, 0x0106_0102, false)),
            ((0, 0, 0x1f, 3), endpoint(0x2930_8086, 0x0c05_0002, false)),
            ((0, 1, 0, 0), endpoint(0x11e8_1234, 0x00ff_0010, false)),
        ];
        let mut table = Table::new(&space);
        let (result, seen) = collect(&mut table, &[ALL_SEG0]);
        let scan = result.unwrap();
        let places: Vec<_> = seen.iter().map(|f| (f.segment, f.bus, f.device, f.function)).collect();
        assert_eq!(places, [(0, 0, 0, 0), (0, 0, 1, 0), (0, 0, 0x1f, 0), (0, 0, 0x1f, 2), (0, 0, 0x1f, 3), (0, 1, 0, 0)]);
        let tally = scan.segment(0).unwrap();
        assert_eq!(
            *tally,
            SegmentTally { segment: 0, buses: 256, functions: 6, bridges: 1, endpoints: 5, ..SegmentTally::default() }
        );
        // Function 0 of every device on every bus, and 7 more for the one
        // multi-function device.
        assert_eq!(table.reads, 256 * 32 + 7);
        let edu = seen[5];
        assert_eq!((edu.vendor_id, edu.device_id, edu.class_rev), (0x1234, 0x11e8, 0x00ff_0010));
        assert_eq!(seen[1].bridge, Some((1, 1)));
        assert_eq!(seen[1].subsystem, 0, "a bridge has no subsystem ids at 0x2c");
        assert_eq!(seen[0].subsystem, 0x1100_1af4);
    }

    #[test]
    fn every_declared_segment_is_walked_and_counted_apart() {
        let space = [
            ((0, 0, 0, 0), endpoint(0x29c0_8086, 0x0600_0000, false)),
            ((1, 0x40, 0, 0), endpoint(0x0953_8086, 0x0108_0200, false)),
            ((1, 0x40, 2, 0), endpoint(0x0953_8086, 0x0108_0200, false)),
            ((3, 0, 0, 0), bridge(0, 1, 2)),
        ];
        let regions = [
            ALL_SEG0,
            Region { segment: 1, start_bus: 0x40, end_bus: 0x41 },
            Region { segment: 3, start_bus: 0, end_bus: 2 },
        ];
        let mut table = Table::new(&space);
        let (result, seen) = collect(&mut table, &regions);
        let scan = result.unwrap();
        assert_eq!(scan.functions(), 4);
        assert_eq!(scan.tallies().map(|t| t.segment).collect::<Vec<_>>(), [0, 1, 3]);
        assert_eq!((scan.segment(1).unwrap().functions, scan.segment(1).unwrap().buses), (2, 2));
        assert_eq!(scan.segment(3).unwrap().bridges_outside, 0);
        assert_eq!(seen.iter().filter(|f| f.segment == 1).count(), 2);
        assert!(scan.segment(2).is_none());
    }

    #[test]
    fn a_segment_split_over_two_regions_is_one_segment() {
        let space = [((2, 0x10, 0, 0), endpoint(0x1111_8086, 2, false)), ((2, 0x80, 0, 0), endpoint(0x2222_8086, 4, false))];
        let regions = [
            Region { segment: 2, start_bus: 0x80, end_bus: 0x80 },
            Region { segment: 2, start_bus: 0x10, end_bus: 0x11 },
        ];
        let (result, _) = collect(&mut Table::new(&space), &regions);
        let scan = result.unwrap();
        assert_eq!(scan.tallies().count(), 1);
        assert_eq!(*scan.segment(2).unwrap(), SegmentTally { segment: 2, buses: 3, functions: 2, endpoints: 2, ..SegmentTally::default() });
    }

    #[test]
    fn ambiguous_or_inverted_regions_refuse_the_whole_scan() {
        let space = [((0, 0, 0, 0), endpoint(0x1111_8086, 2, false))];
        for (regions, error) in [
            (
                [ALL_SEG0, Region { segment: 0, start_bus: 0x20, end_bus: 0x30 }],
                ScanError::OverlappingRegions { segment: 0 },
            ),
            (
                [Region { segment: 4, start_bus: 0, end_bus: 0x10 }, Region { segment: 4, start_bus: 0x10, end_bus: 0x10 }],
                ScanError::OverlappingRegions { segment: 4 },
            ),
            (
                [ALL_SEG0, Region { segment: 5, start_bus: 9, end_bus: 8 }],
                ScanError::InvertedRegion { segment: 5 },
            ),
        ] {
            let mut table = Table::new(&space);
            let (result, seen) = collect(&mut table, &regions);
            assert_eq!(result, Err(error));
            assert!(seen.is_empty());
            assert_eq!(table.reads, 0, "nothing is read before the regions are checked");
        }
        // The same bus range on two segments is not an overlap.
        let distinct = [ALL_SEG0, Region { segment: 1, start_bus: 0, end_bus: 255 }];
        assert!(collect(&mut Table::new(&space), &distinct).0.is_ok());
    }

    #[test]
    fn more_segments_than_reported_refuse() {
        let regions: Vec<_> = (0..=MAX_SEGMENTS as u16).map(|segment| Region { segment, start_bus: 0, end_bus: 0 }).collect();
        assert_eq!(collect(&mut Table::new(&[]), &regions).0, Err(ScanError::TooManySegments));
        assert!(collect(&mut Table::new(&[]), &regions[..MAX_SEGMENTS]).0.is_ok());
    }

    #[test]
    fn absent_retrying_and_unreadable_functions_are_not_visited() {
        let space = [
            ((0, 0, 1, 0), Words { id: 0x0000_0001, ..endpoint(0, 0, false) }),
            ((0, 0, 2, 0), Words { id: 0xffff_0000, ..endpoint(0, 0, false) }),
            ((0, 0, 3, 0), Words { header: u32::MAX, ..endpoint(0x1111_8086, 0, false) }),
            ((0, 0, 4, 0), endpoint(0x2222_8086, 0, false)),
            ((0, 0, 6, 0), Words { header: 0x0002_0000, ..endpoint(0x3333_8086, 0, false) }),
        ];
        let mut table = Table::new(&space);
        table.unreadable = &[(0, 0, 5, 0)];
        let region = [Region { segment: 0, start_bus: 0, end_bus: 0 }];
        let (result, seen) = collect(&mut table, &region);
        let tally = *result.unwrap().segment(0).unwrap();
        assert_eq!(seen.iter().map(|f| f.device).collect::<Vec<_>>(), [4, 6]);
        assert_eq!(
            tally,
            SegmentTally {
                segment: 0,
                buses: 1,
                functions: 2,
                endpoints: 1,
                retrying: 1,
                unreadable: 2,
                other_headers: 1,
                ..SegmentTally::default()
            }
        );
    }

    #[test]
    fn functions_beyond_zero_are_read_only_for_multi_function_devices() {
        // Function 3 answers on a single-function device: never read.
        let space = [
            ((0, 0, 0, 0), endpoint(0x1111_8086, 0, false)),
            ((0, 0, 0, 3), endpoint(0x2222_8086, 0, false)),
        ];
        let mut table = Table::new(&space);
        let (_, seen) = collect(&mut table, &[Region { segment: 0, start_bus: 0, end_bus: 0 }]);
        assert_eq!(seen.len(), 1);
        assert_eq!(table.reads, 32);
    }

    #[test]
    fn a_bridge_whose_buses_the_segment_does_not_cover_is_counted() {
        let space = [
            ((1, 0, 1, 0), bridge(0, 1, 1)),
            ((1, 0, 2, 0), bridge(0, 4, 4)),
            ((1, 0, 3, 0), bridge(0, 2, 9)),
            ((1, 2, 0, 0), bridge(2, 2, 2)),
            ((1, 0, 5, 0), bridge(0, 3, 2)),
        ];
        let regions = [Region { segment: 1, start_bus: 0, end_bus: 3 }];
        let (result, _) = collect(&mut Table::new(&space), &regions);
        let tally = *result.unwrap().segment(1).unwrap();
        // Inside: 1..=1. Outside: secondary 4, subordinate 9, a bridge
        // whose secondary is its own bus, and an inverted range.
        assert_eq!((tally.bridges, tally.bridges_outside), (5, 4));
    }

    #[test]
    fn a_reader_rollback_stops_the_scan_at_once() {
        let space = [((0, 0, 0, 0), endpoint(0x1111_8086, 2, false)), ((0, 9, 0, 0), endpoint(0x2222_8086, 4, false))];
        let mut table = Table::new(&space);
        table.rollback_at = Some((0, 3, 7, 0));
        let (result, seen) = collect(&mut table, &[ALL_SEG0]);
        assert_eq!(result, Err(ScanError::Rollback));
        assert_eq!(seen.len(), 1);
        assert_eq!(table.reads, 3 * 32 + 8);
    }
}
