//! Pure, allocation-free first-free-frame bitmap scanner.
//!
//! Scan one 64-bit bitmap word at a time, including misaligned start/end
//! bounds and a short final word. This is *selection only*: the caller still
//! holds the exclusive allocator lock and marks the selected bit before
//! returning the physical frame. A clear bit does not establish PMM ownership.

/// Lowest clear bit in the half-open range `[start, end)`, if any.
///
/// Returns `None` on an empty/invalid range or an impossible bitmap capacity.
/// All tail bits outside `end` are masked, never returned as real frames.
pub fn first_clear_bit(bitmap: &[u8], start: usize, end: usize) -> Option<usize> {
    let capacity = bitmap.len().checked_mul(8)?;
    if start >= end || end > capacity {
        return None;
    }
    let mut at = start;
    while at < end {
        let word_base = at & !63usize;
        let byte_base = word_base / 8;
        // The last word can contain fewer than eight physical bitmap bytes.
        // Absent bytes are all used (0xff), never free phantom frames.
        let available = (bitmap.len() - byte_base).min(8);
        let mut bytes = [0xffu8; 8];
        bytes[..available].copy_from_slice(&bitmap[byte_base..byte_base + available]);
        let word = u64::from_le_bytes(bytes);
        let first = at - word_base; // 0..=63
        let beyond = (end - word_base).min(64); // 1..=64
        let allowed = (u64::MAX << first) & (u64::MAX >> (64 - beyond));
        let candidates = !word & allowed;
        if candidates != 0 {
            return Some(word_base + candidates.trailing_zeros() as usize);
        }
        // All of this word is allocated or masked. The checked advance
        // also handles a theoretical near-usize::MAX upper bound.
        at = word_base.checked_add(64).unwrap_or(end);
    }
    None
}

/// The lowest of `count` clear bits in a row in `[start, end)`.
#[cfg(any(test, wolfos_desktop))]
pub fn first_clear_run(bitmap: &[u8], start: usize, end: usize, count: usize) -> Option<usize> {
    let mut from = first_clear_bit(bitmap, start, end).filter(|_| count != 0)?;
    loop {
        let set = |at: usize| bitmap[at / 8] & 1 << (at % 8) != 0;
        let past = from.checked_add(count).filter(|&past| past <= end)?;
        // The last bit that is set decides where a run can begin.
        match (from..past).rev().find(|&at| set(at)) {
            None => return Some(from),
            Some(at) => from = first_clear_bit(bitmap, at + 1, end)?,
        }
    }
}

/// A read-only reconciliation of the allocator's actual bitmap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitmapAudit {
    pub marked_frames: usize,
    pub free_frames: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuditError {
    InvalidLayout,
    MetadataClear,
    TailSet,
    CountMismatch,
}

/// Validate bitmap extent, metadata reservations, zero padding bits and
/// the number of allocated frames. Does not read or change any RAM frame
/// represented by the bitmap. The caller must hold the allocator lock
/// throughout the scan so counters and bits belong to one snapshot.
pub fn audit_bitmap(
    bitmap: &[u8],
    total: usize,
    metadata_first: usize,
    metadata_frames: usize,
    allocated: usize,
) -> Result<BitmapAudit, AuditError> {
    let bytes = total.checked_add(7).ok_or(AuditError::InvalidLayout)? / 8;
    let metadata_end = metadata_first.checked_add(metadata_frames)
        .ok_or(AuditError::InvalidLayout)?;
    let expected = metadata_frames.checked_add(allocated)
        .ok_or(AuditError::InvalidLayout)?;
    if total == 0 || metadata_frames == 0 || metadata_end > total
        || expected > total || bitmap.len() != bytes
        || bitmap.len().checked_mul(8).is_none()
    {
        return Err(AuditError::InvalidLayout);
    }
    // Initialization zeroes every bitmap byte. No allocator operation is
    // allowed to set non-frame bits in the last partial byte.
    let tail = total % 8;
    if tail != 0 && bitmap[bytes - 1] & (u8::MAX << tail) != 0 {
        return Err(AuditError::TailSet);
    }
    // Bounds were validated above, so None really means no clear metadata
    // bit (not an invalid scan range).
    if first_clear_bit(bitmap, metadata_first, metadata_end).is_some() {
        return Err(AuditError::MetadataClear);
    }
    let marked_frames = bitmap.iter().map(|byte| byte.count_ones() as usize).sum::<usize>();
    if marked_frames != expected {
        return Err(AuditError::CountMismatch);
    }
    Ok(BitmapAudit { marked_frames, free_frames: total - marked_frames })
}

#[cfg(test)]
mod tests {
    use super::{first_clear_bit, first_clear_run, audit_bitmap, AuditError, BitmapAudit};

    fn clear(bitmap: &mut [u8], frame: usize) {
        bitmap[frame / 8] &= !(1 << (frame % 8));
    }

    #[test]
    fn a_run_is_the_first_that_is_long_enough() {
        // Every map of 14 bits, against looking at each place.
        for map in 0u16..1 << 14 {
            let bits = map.to_le_bytes();
            for (start, end) in [(0, 14), (3, 14), (1, 9), (5, 5)] {
                for count in [1, 2, 3, 5, 14] {
                    let clear = |from: usize| (from..from + count).all(|at| map & 1 << at == 0);
                    let expected = (start..end).find(|&from| from + count <= end && clear(from));
                    assert_eq!(first_clear_run(&bits, start, end, count), expected, "{map:014b} {start}..{end} {count}");
                }
            }
        }
        assert_eq!(first_clear_run(&[0], 0, 8, 0), None);
        assert_eq!(first_clear_run(&[0], 0, 8, usize::MAX), None);
        assert_eq!(first_clear_run(&[0], 0, 9, 1), None);
    }

    #[test]
    fn reconciles_real_bits_and_nonzero_metadata_offset() {
        // Frames 3..6 are metadata; 0 and 9 are allocated.
        let bits = [0b0011_1001, 0b0000_0010];
        assert_eq!(audit_bitmap(&bits, 10, 3, 3, 2),
                   Ok(BitmapAudit { marked_frames: 5, free_frames: 5 }));
        // Same number of bits, but one is a free metadata frame.
        assert_eq!(audit_bitmap(&[0b0011_0101, 2], 10, 3, 3, 2),
                   Err(AuditError::MetadataClear));
        assert_eq!(audit_bitmap(&bits, 10, 3, 3, 1), Err(AuditError::CountMismatch));
        assert_eq!(audit_bitmap(&bits, 10, 3, 3, 3), Err(AuditError::CountMismatch));
        assert_eq!(audit_bitmap(&[bits[0], bits[1] | 4], 10, 3, 3, 2),
                   Err(AuditError::TailSet));
        assert_eq!(audit_bitmap(&[0xff], 8, 0, 1, 7),
                   Ok(BitmapAudit { marked_frames: 8, free_frames: 0 }));
    }

    #[test]
    fn rejects_layout_and_counter_overflows_before_access() {
        for (total, first, meta, allocated) in [
            (0, 0, 1, 0), (9, 0, 0, 0), (8, 8, 1, 0),
            (8, usize::MAX, 1, 0), (8, 0, 1, usize::MAX),
            (8, 0, 2, 7), (usize::MAX, 0, 1, 0),
        ] {
            assert_eq!(audit_bitmap(&[0xff], total, first, meta, allocated),
                       Err(AuditError::InvalidLayout));
        }
        assert_eq!(audit_bitmap(&[0xff, 0], 8, 0, 1, 0), Err(AuditError::InvalidLayout));
        assert_eq!(audit_bitmap(&[], 8, 0, 1, 0), Err(AuditError::InvalidLayout));
    }

    #[test]
    fn reconciles_sixty_five_gib_bitmap_without_touching_managed_ram() {
        const FRAMES: usize = 65 * 1024 * 1024 * 1024 / 4096 + 1;
        const META: usize = ((FRAMES + 7) / 8 + 4095) / 4096;
        let mut bits = vec![0u8; (FRAMES + 7) / 8];
        for index in 7..7 + META {
            bits[index / 8] |= 1 << (index % 8);
        }
        let last = FRAMES - 1;
        bits[last / 8] |= 1 << (last % 8);
        assert_eq!(audit_bitmap(&bits, FRAMES, 7, META, 1),
                   Ok(BitmapAudit { marked_frames: META + 1, free_frames: FRAMES - META - 1 }));
        clear(&mut bits, 7);
        assert_eq!(audit_bitmap(&bits, FRAMES, 7, META, 1), Err(AuditError::MetadataClear));
    }

    #[test]
    fn rejects_empty_invalid_and_out_of_capacity_ranges() {
        assert_eq!(first_clear_bit(&[], 0, 0), None);
        assert_eq!(first_clear_bit(&[], 0, 1), None);
        let bitmap = [0u8; 2];
        for (start, end) in [(0, 0), (8, 8), (12, 11), (16, 17), (usize::MAX, usize::MAX)] {
            assert_eq!(first_clear_bit(&bitmap, start, end), None);
        }
    }

    #[test]
    fn honors_partial_byte_and_word_boundaries() {
        let mut bitmap = [0xffu8; 25];
        for frame in [4, 63, 64, 127, 128, 199] {
            clear(&mut bitmap, frame);
        }
        let before = bitmap;
        for (start, end, expected) in [
            (0, 4, None), (0, 5, Some(4)), (5, 64, Some(63)),
            (63, 64, Some(63)), (64, 65, Some(64)),
            (65, 128, Some(127)), (127, 128, Some(127)),
            (128, 129, Some(128)), (129, 199, None),
            (129, 200, Some(199)), (199, 200, Some(199)),
        ] {
            assert_eq!(first_clear_bit(&bitmap, start, end), expected);
        }
        assert_eq!(bitmap, before, "scanner must never modify PMM metadata");
    }

    #[test]
    fn final_short_word_never_leaks_nonexistent_frame_bits() {
        let mut bitmap = [0xffu8; 9]; // only 72 representable frame bits
        clear(&mut bitmap, 71);
        assert_eq!(first_clear_bit(&bitmap, 0, 71), None);
        assert_eq!(first_clear_bit(&bitmap, 64, 72), Some(71));
        assert_eq!(first_clear_bit(&bitmap, 72, 80), None);
        assert_eq!(first_clear_bit(&bitmap, 0, 73), None);
    }

    #[test]
    fn caller_can_wrap_without_skipping_early_freed_frames() {
        let mut bitmap = [0xffu8; 16];
        clear(&mut bitmap, 0);
        clear(&mut bitmap, 119);
        assert_eq!(first_clear_bit(&bitmap, 120, 128), None);
        assert_eq!(first_clear_bit(&bitmap, 0, 120), Some(0));
        assert_eq!(first_clear_bit(&bitmap, 1, 120), Some(119));
    }

    #[test]
    fn sixty_four_gib_bitmap_can_find_last_free_frame_without_real_ram() {
        // A 64-GiB PMM has 16,777,216 4-KiB frames but needs only 2 MiB
        // of metadata; this host test does NOT allocate 64 GiB of RAM.
        const FRAMES: usize = 64 * 1024 * 1024 * 1024 / 4096;
        let mut bitmap = vec![0xffu8; FRAMES / 8];
        clear(&mut bitmap, FRAMES - 1);
        assert_eq!(first_clear_bit(&bitmap, 0, FRAMES), Some(FRAMES - 1));
        assert_eq!(first_clear_bit(&bitmap, 0, FRAMES - 1), None);
        clear(&mut bitmap, 63);
        assert_eq!(first_clear_bit(&bitmap, 64, FRAMES), Some(FRAMES - 1));
        assert_eq!(first_clear_bit(&bitmap, 0, FRAMES), Some(63));
    }

    #[test]
    fn bounded_scanner_matches_a_bit_by_bit_reference() {
        let mut state = 0x9e37_79b9u32;
        for len in 1..=19 {
            let mut bitmap = vec![0u8; len];
            for _ in 0..24 {
                for byte in &mut bitmap {
                    state ^= state << 13;
                    state ^= state >> 17;
                    state ^= state << 5;
                    *byte = state as u8;
                }
                let capacity = len * 8;
                for start in 0..capacity {
                    for end in start + 1..=capacity {
                        let slow = (start..end)
                            .find(|&bit| bitmap[bit / 8] & (1 << (bit % 8)) == 0);
                        assert_eq!(first_clear_bit(&bitmap, start, end), slow,
                            "len={len} start={start} end={end}");
                    }
                }
            }
        }
    }
}
