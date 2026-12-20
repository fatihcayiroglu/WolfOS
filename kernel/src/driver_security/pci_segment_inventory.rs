//! Conventional PCI function enumeration for nonzero MCFG segments.
//! Inventory only: no authority to bind, assign resources or enable DMA.
use super::PciLocation;
use crate::acpi_tables::EcamRegion;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ConfigWords {
    pub id: u32,
    pub id_after: u32,
    pub class_revision: u32,
    pub header: u32,
    pub command_status: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Record {
    pub location: PciLocation,
    pub words: ConfigWords,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct ScanStats {
    pub regions_completed: usize,
    pub probes: usize,
    pub functions: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Stop<E> {
    Budget(PciLocation),
    Read(PciLocation, E),
    InvalidSnapshot(PciLocation),
}

fn probe<E>(
    location: PciLocation,
    budget: usize,
    stats: &mut ScanStats,
    read: &mut impl FnMut(PciLocation) -> Result<Option<ConfigWords>, E>,
    observe: &mut impl FnMut(Record),
) -> Result<Option<ConfigWords>, Stop<E>> {
    if stats.probes >= budget {
        return Err(Stop::Budget(location));
    }
    stats.probes += 1;
    let Some(words) = read(location).map_err(|error| Stop::Read(location, error))? else {
        return Ok(None);
    };
    // A disappearing or unreadable function must not silently count as
    // successfully inventoried. The reader uses None only for absent ID.
    if words.id as u16 == u16::MAX || words.id != words.id_after || words.header == u32::MAX
        || words.class_revision == u32::MAX || words.command_status == u32::MAX
    {
        return Err(Stop::InvalidSnapshot(location));
    }
    stats.functions += 1;
    observe(Record { location, words });
    Ok(Some(words))
}

/// Scan validated MCFG allocations, preserving the full segment/BDF.
/// Segment zero remains owned by the legacy enumeration path. Function
/// zero's multifunction bit controls the conventional function scan.
/// ARI, hot-plug, and driver binding are deliberately outside this scope.
/// On the first refusal the caller receives an incomplete scan, not an
/// empty or successfully enumerated segment. No read exceeds the budget.
pub(crate) fn scan<E>(
    regions: &[EcamRegion],
    budget: usize,
    stats: &mut ScanStats,
    mut read: impl FnMut(PciLocation) -> Result<Option<ConfigWords>, E>,
    mut observe: impl FnMut(Record),
) -> Result<(), Stop<E>> {
    *stats = ScanStats::default();
    for region in regions.iter().filter(|region| region.segment != 0) {
        for bus in region.start_bus..=region.end_bus {
            for device in 0..32 {
                let first = PciLocation { segment: region.segment, bus, device, function: 0 };
                let Some(words) = probe(first, budget, stats, &mut read, &mut observe)? else {
                    continue;
                };
                if words.header & (0x80 << 16) != 0 {
                    for function in 1..8 {
                        let _ = probe(PciLocation { function, ..first }, budget, stats, &mut read, &mut observe)?;
                    }
                }
            }
        }
        stats.regions_completed += 1;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(segment: u16, start_bus: u8, end_bus: u8) -> EcamRegion {
        EcamRegion { base: 0x8000_0000, segment, start_bus, end_bus }
    }

    fn words(multi: bool) -> ConfigWords {
        ConfigWords {
            id: 0x1234_8086,
            id_after: 0x1234_8086,
            class_revision: 0x0200_0001,
            header: if multi { 0x0080_0000 } else { 0 },
            command_status: 0,
        }
    }

    #[test]
    fn preserves_distinct_segments_and_disjoint_bus_ranges() {
        let mut stats = ScanStats::default();
        let mut locations = Vec::new();
        let result = scan(
            &[region(0, 0, 255), region(1, 2, 2), region(7, 2, 2), region(7, 255, 255)],
            96, &mut stats,
            |location| {
                assert_ne!(location.segment, 0);
                assert!(location.bus == 2 || location.bus == 255);
                Ok::<_, ()>((location.device == 0).then(|| words(false)))
            },
            |record| {
                assert_eq!(record.words.id, 0x1234_8086);
                locations.push(record.location);
            },
        );
        assert_eq!(result, Ok(()));
        assert_eq!(stats, ScanStats { regions_completed: 3, probes: 96, functions: 3 });
        assert_eq!(locations.iter().map(|loc| (loc.segment, loc.bus)).collect::<Vec<_>>(),
            vec![(1, 2), (7, 2), (7, 255)]);
    }

    #[test]
    fn multifunction_scans_sparse_functions_without_scanning_single_function_slots() {
        let mut stats = ScanStats::default();
        let mut locations = Vec::new();
        let result = scan(&[region(2, 10, 10)], 39, &mut stats,
            |loc| {
                assert!(loc.device == 0 || loc.function == 0);
                Ok::<_, ()>(match (loc.device, loc.function) {
                    (0, 0) => Some(words(true)),
                    (0, 3) | (0, 7) | (1, 0) => Some(words(false)),
                    _ => None,
                })
            }, |record| locations.push((record.location.device, record.location.function)));
        assert_eq!(result, Ok(()));
        assert_eq!(locations, vec![(0, 0), (0, 3), (0, 7), (1, 0)]);
        assert_eq!(stats, ScanStats { regions_completed: 1, probes: 39, functions: 4 });
    }

    #[test]
    fn segment_zero_only_does_not_read_any_ecam_pages() {
        let mut stats = ScanStats::default();
        assert_eq!(scan(&[region(0, 0, 255)], 0, &mut stats,
            |_| -> Result<Option<ConfigWords>, ()> { panic!("legacy segment") },
            |_| panic!("unexpected record")), Ok(()));
        assert_eq!(stats, ScanStats::default());
    }

    #[test]
    fn read_error_is_not_absence_and_stops_before_next_region() {
        let mut stats = ScanStats::default();
        let result = scan(&[region(4, 0, 0), region(5, 0, 0)], 64, &mut stats,
            |loc| {
                assert_eq!(loc.segment, 4);
                if loc.device == 1 { Err("mapping refused") } else { Ok(None) }
            }, |_| panic!("unexpected record"));
        assert_eq!(result, Err(Stop::Read(
            PciLocation { segment: 4, bus: 0, device: 1, function: 0 }, "mapping refused")));
        assert_eq!(stats, ScanStats { regions_completed: 0, probes: 2, functions: 0 });
    }

    #[test]
    fn budget_refuses_partial_multifunction_scan_without_extra_reads() {
        let mut stats = ScanStats::default();
        let mut calls = 0;
        let result = scan(&[region(6, 0, 0)], 2, &mut stats,
            |loc| {
                calls += 1;
                Ok::<_, ()>((loc.function == 0).then(|| words(true)))
            }, |_| {});
        assert_eq!(calls, 2);
        assert_eq!(result, Err(Stop::Budget(
            PciLocation { segment: 6, bus: 0, device: 0, function: 2 })));
        assert_eq!(stats, ScanStats { regions_completed: 0, probes: 2, functions: 1 });
    }

    #[test]
    fn malformed_header_is_reported_as_incomplete() {
        let mut stats = ScanStats::default();
        let result = scan(&[region(1, 0, 0)], 32, &mut stats,
            |_| Ok::<_, ()>(Some(ConfigWords { header: u32::MAX, ..words(false) })),
            |_| panic!("invalid record"));
        assert_eq!(result, Err(Stop::InvalidSnapshot(
            PciLocation { segment: 1, bus: 0, device: 0, function: 0 })));
        assert_eq!(stats.functions, 0);
    }
    #[test]
    fn identity_change_is_not_a_confirmed_record() {
        let mut stats = ScanStats::default();
        let result = scan(&[region(1, 0, 0)], 32, &mut stats,
            |_| Ok::<_, ()>(Some(ConfigWords { id_after: u32::MAX, ..words(false) })),
            |_| panic!("identity changed"));
        assert!(matches!(result, Err(Stop::InvalidSnapshot(_))));
        assert_eq!(stats.functions, 0);
    }
}
