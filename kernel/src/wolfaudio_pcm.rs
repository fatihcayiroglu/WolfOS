//! Checked PCM16 stereo buffer and two-entry HDA cyclic DMA descriptor plan.
//! Only kernel-owned frames in the isolated playback proof consume this.

pub const PAGE_BYTES: usize = 4096;
pub const BDL_ENTRIES: usize = 2;
pub const STREAM_BYTES: u32 = (PAGE_BYTES * BDL_ENTRIES) as u32;
pub const FORMAT: u16 = 0x0011; // 48 kHz base, 16-bit, 2 channels.

/// A short, non-musical electrical test pattern. Distinct channel values
/// expose byte-order and channel swaps; a 64-frame period fits each page.
#[cfg(any(test, feature = "wolfaudio-hda-playback-smoke", wolfaudio_translated))]
pub fn sample(frame: usize) -> (i16, i16) {
    let i = (frame % 64) as i16;
    ((i - 32) * 192, ((i * 13) % 64 - 32) * 128)
}

#[cfg(test)]
pub fn fill(page: &mut [u8; PAGE_BYTES]) {
    for (i, frame) in page.chunks_exact_mut(4).enumerate() {
        let (left, right) = sample(i);
        frame[..2].copy_from_slice(&left.to_le_bytes());
        frame[2..].copy_from_slice(&right.to_le_bytes());
    }
}

/// The guest test accepts either a complete silent capture or the original
/// non-musical host fixture, never unchanged marker bytes or a partial page.
/// The host validator requires the expected source for each separate boot.
#[cfg(any(test, wolfaudio_translated))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Capture { Silence, Signal(usize) }

#[cfg(any(test, wolfaudio_translated))]
pub fn classify_capture(page: &[u8; PAGE_BYTES]) -> Option<Capture> {
    if page.iter().all(|&byte| byte == 0) {
        return Some(Capture::Silence);
    }
    let pair = |bytes: &[u8]| (
        i16::from_le_bytes([bytes[0], bytes[1]]),
        i16::from_le_bytes([bytes[2], bytes[3]]),
    );
    let phase = (0..64).find(|&i| pair(&page[..4]) == sample(i))?;
    page.chunks_exact(4).enumerate()
        .all(|(index, bytes)| pair(bytes) == sample(index + phase))
        .then_some(Capture::Signal(phase))
}

/// Only full, distinct, aligned pages may enter the DMA list. The table
/// frame is separate from every audio page. No partial output on refusal.
pub fn encode_bdl(table: u64, data: [u64; BDL_ENTRIES], wide: bool, out: &mut [u8; PAGE_BYTES]) -> bool {
    out.fill(0);
    let valid = |address: u64| address != 0
        && address.is_multiple_of(PAGE_BYTES as u64)
        && address.checked_add(PAGE_BYTES as u64).is_some()
        && (wide || address <= (1u64 << 32) - PAGE_BYTES as u64);
    if !valid(table) || data.iter().any(|&address| !valid(address) || address == table)
        || data[0] == data[1] {
        return false;
    }
    for (index, address) in data.into_iter().enumerate() {
        let at = index * 16;
        out[at..at+8].copy_from_slice(&address.to_le_bytes());
        out[at+8..at+12].copy_from_slice(&(PAGE_BYTES as u32).to_le_bytes());
        // No interrupts; stream position is polled.
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pcm_layout_is_signed_interleaved_and_periodic() {
        let mut page = [0u8; PAGE_BYTES];
        fill(&mut page);
        for (i, bytes) in page.chunks_exact(4).enumerate() {
            let (l,r) = sample(i);
            assert_eq!((i16::from_le_bytes([bytes[0],bytes[1]]), i16::from_le_bytes([bytes[2],bytes[3]])), (l,r));
        }
        assert_ne!(sample(1).0,sample(1).1);
        assert_eq!(sample(0),sample(64));
        assert_eq!(FORMAT,0x11);
    }
    #[test]
    fn capture_rejects_partial_marker_and_corruption() {
        let mut page = [0xee; PAGE_BYTES];
        assert_eq!(classify_capture(&page), None);
        page[..PAGE_BYTES / 2].fill(0);
        assert_eq!(classify_capture(&page), None);
        page.fill(0);
        assert_eq!(classify_capture(&page), Some(Capture::Silence));
        fill(&mut page);
        assert_eq!(classify_capture(&page), Some(Capture::Signal(0)));
        page.rotate_left(7 * 4);
        assert_eq!(classify_capture(&page), Some(Capture::Signal(7)));
        page[200] ^= 1;
        assert_eq!(classify_capture(&page), None);
    }
    #[test]
    fn bdl_validates_complete_range_aliases_and_width() {
        let mut out = [0xff; PAGE_BYTES];
        assert!(encode_bdl(0x1000,[0x2000,0x3000],false,&mut out));
        assert_eq!(&out[..16], &[0,0x20,0,0,0,0,0,0,0,0x10,0,0,0,0,0,0]);
        assert_eq!(&out[16..32], &[0,0x30,0,0,0,0,0,0,0,0x10,0,0,0,0,0,0]);
        assert!(out[32..].iter().all(|&v| v==0));
        for (table, data) in [(0,[0x2000,0x3000]),(0x1001,[0x2000,0x3000]),
            (0x1000,[0x1000,0x2000]),(0x1000,[0x2000,0x2000]),
            (0x1000,[0x2000,0x1_0000_0000]),(0x1000,[0x2000,u64::MAX & !0xfff])] {
            out.fill(0xff);
            assert!(!encode_bdl(table,data,false,&mut out));
            assert!(out.iter().all(|&v| v==0));
        }
        assert!(encode_bdl(0x1_0000_0000,[0x1_0000_1000,0x1_0000_2000],true,&mut out));
        assert_eq!(STREAM_BYTES,8192);
    }
}
