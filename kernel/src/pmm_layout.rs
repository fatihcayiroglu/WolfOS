//! Pure layout math for scalable physical-frame metadata.
//! Compiled both into the no_std kernel and as host-side Rust unit tests.

pub const PAGE_SIZE: usize = 4096;
pub const MAX_REGIONS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegion {
    pub start: u64,
    pub pages: usize,
    pub first_bit: usize,
}

impl MemoryRegion {
    pub const EMPTY: Self = Self { start: 0, pages: 0, first_bit: 0 };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryRegionInput {
    pub base: u64,
    pub length: u64,
    pub usable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryMapError {
    TooManyRegions,
    CapacityExceeded,
    InvalidMemoryMap,
    OverlappingRegions,
    NoUsableMemory,
}

#[derive(Clone, Copy)]
pub struct MemoryMapPlan<const N: usize> {
    regions: [MemoryRegion; N],
    count: usize,
    total_frames: usize,
}

impl<const N: usize> MemoryMapPlan<N> {
    pub fn regions(&self) -> &[MemoryRegion] {
        &self.regions[..self.count]
    }

    pub const fn total_frames(&self) -> usize {
        self.total_frames
    }

    pub fn physical_address(&self, index: usize) -> Option<u64> {
        physical_address(self.regions(), index)
    }
}

pub fn plan_memory_map<const N: usize>(
    entries: impl IntoIterator<Item = MemoryRegionInput>,
) -> Result<MemoryMapPlan<N>, MemoryMapError> {
    let mut regions = [MemoryRegion::EMPTY; N];
    let mut count = 0usize;
    let mut total_frames = 0usize;

    for entry in entries {
        if !entry.usable {
            continue;
        }
        let end = entry.base.checked_add(entry.length)
            .ok_or(MemoryMapError::InvalidMemoryMap)?;
        let start = entry.base.checked_add(PAGE_SIZE as u64 - 1)
            .ok_or(MemoryMapError::InvalidMemoryMap)?
            & !(PAGE_SIZE as u64 - 1);
        let end_aligned = end & !(PAGE_SIZE as u64 - 1);
        if end_aligned <= start {
            continue;
        }
        if count >= N {
            return Err(MemoryMapError::TooManyRegions);
        }

        let pages = usize::try_from((end_aligned - start) / PAGE_SIZE as u64)
            .map_err(|_| MemoryMapError::CapacityExceeded)?;
        let new_total = total_frames.checked_add(pages)
            .ok_or(MemoryMapError::CapacityExceeded)?;
        for existing in &regions[..count] {
            let old_length = u64::try_from(existing.pages)
                .ok()
                .and_then(|pages| pages.checked_mul(PAGE_SIZE as u64))
                .ok_or(MemoryMapError::InvalidMemoryMap)?;
            let old_end = existing.start.checked_add(old_length)
                .ok_or(MemoryMapError::InvalidMemoryMap)?;
            if start < old_end && existing.start < end_aligned {
                return Err(MemoryMapError::OverlappingRegions);
            }
        }
        regions[count] = MemoryRegion { start, pages, first_bit: total_frames };
        count += 1;
        total_frames = new_total;
    }

    if total_frames == 0 {
        return Err(MemoryMapError::NoUsableMemory);
    }

    Ok(MemoryMapPlan { regions, count, total_frames })
}

pub fn physical_address(regions: &[MemoryRegion], index: usize) -> Option<u64> {
    for region in regions {
        if index < region.first_bit || index - region.first_bit >= region.pages {
            continue;
        }
        let offset = u64::try_from(index - region.first_bit).ok()?
            .checked_mul(PAGE_SIZE as u64)?;
        return region.start.checked_add(offset);
    }
    None
}

/// Exactly one bit per managed 4-KiB frame, rounded up to a full byte.
pub const fn bitmap_bytes_for_frames(frames: usize) -> Option<usize> {
    if frames == 0 { return None; }
    match frames.checked_add(7) {
        Some(n) => Some(n / 8),
        None => None,
    }
}

/// Metadata occupies whole physical frames so the backing memory stays reserved.
pub const fn metadata_pages_for_frames(frames: usize) -> Option<usize> {
    let bytes = match bitmap_bytes_for_frames(frames) {
        Some(bytes) => bytes,
        None => return None,
    };
    match bytes.checked_add(PAGE_SIZE - 1) {
        Some(n) => Some(n / PAGE_SIZE),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GIB: usize = 1024 * 1024 * 1024;
    const PAGE: u64 = PAGE_SIZE as u64;

    #[test]
    fn bitmap_scales_to_terabytes_without_a_64_gib_cap() {
        for (gib, expected_mib) in [(64, 2), (128, 4), (256, 8), (1024, 32), (4096, 128)] {
            let frames = gib * GIB / PAGE_SIZE;
            assert_eq!(bitmap_bytes_for_frames(frames), Some(expected_mib * 1024 * 1024));
            assert_eq!(metadata_pages_for_frames(frames), Some(expected_mib * 256));
        }
    }

    #[test]
    fn handles_small_inputs_and_overflows() {
        assert_eq!(bitmap_bytes_for_frames(0), None);
        assert_eq!(metadata_pages_for_frames(0), None);
        assert_eq!(bitmap_bytes_for_frames(1), Some(1));
        assert_eq!(metadata_pages_for_frames(1), Some(1));
        assert_eq!(bitmap_bytes_for_frames(9), Some(2));
        assert_eq!(bitmap_bytes_for_frames(usize::MAX), None);
        assert_eq!(metadata_pages_for_frames(usize::MAX), None);
    }

    #[test]
    fn plans_contiguous_memory_through_and_above_64_gib() {
        for extra_pages in [0u64, 1, 2] {
            let boundary = 64 * GIB as u64;
            let plan = plan_memory_map::<MAX_REGIONS>([MemoryRegionInput {
                base: 0,
                length: boundary + extra_pages * PAGE,
                usable: true,
            }]).expect("valid high-memory map");
            let expected_frames = usize::try_from(boundary / PAGE + extra_pages).unwrap();
            assert_eq!(plan.total_frames(), expected_frames);
            let last_address = if extra_pages == 0 {
                boundary - PAGE
            } else {
                boundary + (extra_pages - 1) * PAGE
            };
            assert_eq!(plan.physical_address(expected_frames - 1), Some(last_address));
            let expected_bitmap_bytes = if extra_pages == 0 { 2 * 1024 * 1024 } else { 2 * 1024 * 1024 + 1 };
            let expected_metadata_pages = if extra_pages == 0 { 512 } else { 513 };
            assert_eq!(bitmap_bytes_for_frames(plan.total_frames()), Some(expected_bitmap_bytes));
            assert_eq!(metadata_pages_for_frames(plan.total_frames()), Some(expected_metadata_pages));
        }
    }

    #[test]
    fn preserves_high_physical_addresses_across_discontiguous_regions() {
        let high = 64 * GIB as u64 + 0x20_0000;
        let plan = plan_memory_map::<MAX_REGIONS>([
            MemoryRegionInput { base: 0x1003, length: 4 * PAGE, usable: true },
            MemoryRegionInput { base: high, length: 5 * PAGE, usable: true },
            MemoryRegionInput { base: u64::MAX, length: u64::MAX, usable: false },
        ]).expect("valid discontiguous map");

        assert_eq!(plan.total_frames(), 8);
        assert_eq!(plan.regions(), &[
            MemoryRegion { start: 0x2000, pages: 3, first_bit: 0 },
            MemoryRegion { start: high, pages: 5, first_bit: 3 },
        ]);
        assert_eq!(plan.physical_address(0), Some(0x2000));
        assert_eq!(plan.physical_address(2), Some(0x4000));
        assert_eq!(plan.physical_address(3), Some(high));
        assert_eq!(plan.physical_address(7), Some(high + 4 * PAGE));
        assert_eq!(plan.physical_address(8), None);
    }

    #[test]
    fn rejects_overflowing_overlapping_and_over_capacity_maps() {
        assert_eq!(
            plan_memory_map::<MAX_REGIONS>([MemoryRegionInput {
                base: u64::MAX - PAGE + 1,
                length: PAGE,
                usable: true,
            }]).err(),
            Some(MemoryMapError::InvalidMemoryMap),
        );
        assert_eq!(
            plan_memory_map::<MAX_REGIONS>([
                MemoryRegionInput { base: 0x1000, length: 3 * PAGE, usable: true },
                MemoryRegionInput { base: 0x3000, length: 2 * PAGE, usable: true },
            ]).err(),
            Some(MemoryMapError::OverlappingRegions),
        );
        assert_eq!(
            plan_memory_map::<1>([
                MemoryRegionInput { base: 0x1000, length: PAGE, usable: true },
                MemoryRegionInput { base: 0x3000, length: PAGE, usable: true },
            ]).err(),
            Some(MemoryMapError::TooManyRegions),
        );
        assert_eq!(
            plan_memory_map::<MAX_REGIONS>([
                MemoryRegionInput { base: 0x1000, length: PAGE - 1, usable: true },
                MemoryRegionInput { base: 0, length: 0, usable: true },
            ]).err(),
            Some(MemoryMapError::NoUsableMemory),
        );
    }
}
