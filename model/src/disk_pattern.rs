//! The page patterns the storage proofs exchange with their host
//! validators: a 16-byte tag, the 8-byte seed (the page's first LBA), then
//! an xorshift32 stream seeded from it. The validators write and check the
//! same stream (`scripts/nvme_driver_smoke.py`), so a page read back proves
//! which page of the disk it came from.

/// Fill `out` with `tag`'s pattern for `seed`. `out` holds at least 24 bytes.
pub fn fill(tag: &[u8; 16], seed: u64, out: &mut [u8]) {
    out[..16].copy_from_slice(tag);
    out[16..24].copy_from_slice(&seed.to_le_bytes());
    let mut state = (seed as u32).wrapping_mul(0x9e37_79b9) ^ 0x7f4a_7c15;
    if state == 0 {
        state = 1;
    }
    for byte in &mut out[24..] {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tag_and_seed_lead_and_the_stream_follows_from_the_seed() {
        let mut page = [0u8; 4096];
        fill(b"WOLFOS-AHCI-HEAD", 8, &mut page);
        assert_eq!(&page[..16], b"WOLFOS-AHCI-HEAD");
        assert_eq!(&page[16..24], &8u64.to_le_bytes());
        let mut state = 8u32.wrapping_mul(0x9e37_79b9) ^ 0x7f4a_7c15;
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        assert_eq!(page[24], state as u8);
        let mut other = [0u8; 4096];
        fill(b"WOLFOS-AHCI-HEAD", 16, &mut other);
        assert_ne!(page[24..], other[24..]);
    }

    #[test]
    fn a_seed_whose_state_would_be_zero_still_makes_a_stream() {
        // 0x7f4a7c15 * inverse(0x9e3779b9) makes the first state 0.
        let seed = (1..=u32::MAX).find(|s| s.wrapping_mul(0x9e37_79b9) == 0x7f4a_7c15).unwrap();
        let mut page = [0u8; 64];
        fill(&[0; 16], u64::from(seed), &mut page);
        assert!(page[24..].iter().any(|&b| b != 0));
    }
}
