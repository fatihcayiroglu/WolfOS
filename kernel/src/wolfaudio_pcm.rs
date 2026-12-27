//! Checked PCM16 stereo buffers, HDA descriptors and guarded window progress.
//! Only kernel-owned frames in the isolated playback proof consume this.

pub const PAGE_BYTES: usize = 4096;
pub const BDL_ENTRIES: usize = 2;
pub const STREAM_BYTES: u32 = (PAGE_BYTES * BDL_ENTRIES) as u32;
pub const FORMAT: u16 = 0x0011; // 48 kHz base, 16-bit, 2 channels.

/// Finite, guarded PCM window cursor for the QEMU-only translated adapter.
/// Four data pages followed by two guard pages. The engine must stop in
/// the second guard before a wrap. A missed poll is a fault, never a
/// permission to assume a completion or to touch DMA memory.
#[cfg(any(test, all(wolfaudio_translated, not(protected_desktop))))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowStep { Pending, Guard, Fault }

#[cfg(any(test, all(wolfaudio_translated, not(protected_desktop))))]
#[derive(Clone, Copy)]
pub struct WindowProgress {
    start: u32,
    last_clock: u32,
    previous: usize,
}

#[cfg(any(test, all(wolfaudio_translated, not(protected_desktop))))]
impl WindowProgress {
    pub const ENTRIES: usize = 6;
    pub const DATA_BYTES: usize = PAGE_BYTES * 4;
    const STOP_AT: usize = Self::DATA_BYTES + PAGE_BYTES;
    const RING_BYTES: usize = PAGE_BYTES * Self::ENTRIES;
    const LIMIT: u32 = 4_800_000; // 200 ms at 24 MHz
    const POLL_LIMIT: u32 = 768_000; // 32 ms, less than the guard span

    pub fn new(clock: u32) -> Self { Self { start: clock, last_clock: clock, previous: 0 } }

    pub fn observe(&mut self, position: usize, clock: u32) -> WindowStep {
        if position >= Self::RING_BYTES || position % 4 != 0 || position < self.previous
            || clock.wrapping_sub(self.start) >= Self::LIMIT
            || clock.wrapping_sub(self.last_clock) >= Self::POLL_LIMIT
        { return WindowStep::Fault; }
        self.previous = position;
        self.last_clock = clock;
        if position >= Self::STOP_AT { WindowStep::Guard } else { WindowStep::Pending }
    }

    pub fn stopped_in_guard(&self, position: usize) -> bool {
        self.previous >= Self::STOP_AT && position >= self.previous
            && position < Self::RING_BYTES && position % 4 == 0
    }
}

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
pub fn encode_bdl<const N: usize>(table: u64, data: [u64; N], wide: bool, out: &mut [u8; PAGE_BYTES]) -> bool {
    out.fill(0);
    let valid = |address: u64| address != 0
        && address.is_multiple_of(PAGE_BYTES as u64)
        && address.checked_add(PAGE_BYTES as u64).is_some()
        && (wide || address <= (1u64 << 32) - PAGE_BYTES as u64);
    if !(2..=PAGE_BYTES / 16).contains(&N) || !valid(table)
        || data.iter().enumerate().any(|(i, &address)| !valid(address)
            || address == table || data[..i].contains(&address)) {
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
    fn guarded_cursor_refuses_wrap_skipped_poll_and_bad_stop() {
        use WindowStep::*;
        let start = u32::MAX - 100_000;
        let mut p = WindowProgress::new(start);
        // Ordinary WALCLK rollover is not a DMA cursor rollover.
        assert_eq!(p.observe(4096, start.wrapping_add(400_000)), Pending);
        assert_eq!(p.observe(8192, start.wrapping_add(800_000)), Pending);
        assert_eq!(p.observe(16384, start.wrapping_add(1_200_000)), Pending);
        assert!(!p.stopped_in_guard(16384));
        assert_eq!(p.observe(20480, start.wrapping_add(1_600_000)), Guard);
        assert!(p.stopped_in_guard(20484));
        assert!(!p.stopped_in_guard(0));
        assert!(!p.stopped_in_guard(24576));
        assert!(!p.stopped_in_guard(20481));
        assert_eq!(p.observe(0, start.wrapping_add(1_600_001)), Fault);
        let mut missed = WindowProgress::new(0);
        assert_eq!(missed.observe(20480, 768_000), Fault);
        let mut malformed = WindowProgress::new(0);
        assert_eq!(malformed.observe(3, 1), Fault);
        assert_eq!(malformed.observe(24576, 2), Fault);
        let mut stalled = WindowProgress::new(0);
        for clock in (400_000..4_800_000).step_by(400_000) {
            assert_eq!(stalled.observe(0, clock), Pending);
        }
        assert_eq!(stalled.observe(0, 4_800_000), Fault);
    }

    #[test]
    fn guarded_window_has_distinct_leased_pages() {
        let mut out = [0xff; PAGE_BYTES];
        let addresses = [0x2000, 0x3000, 0x4000, 0x5000, 0x6000, 0x7000];
        assert!(encode_bdl(0x1000, addresses, true, &mut out));
        for (i, address) in addresses.iter().enumerate() {
            assert_eq!(u64::from_le_bytes(out[i*16..i*16+8].try_into().unwrap()), *address);
            assert_eq!(u32::from_le_bytes(out[i*16+8..i*16+12].try_into().unwrap()), PAGE_BYTES as u32);
        }
        assert!(!encode_bdl(0x1000, [0x2000; 6], true, &mut out));
        assert!(out.iter().all(|&b| b == 0));
        assert!(!encode_bdl(0x1000, [], true, &mut out));
        assert!(!encode_bdl(0x1000, [0x2000], true, &mut out));
        assert!(!encode_bdl(0x1000, [0x2000; 257], true, &mut out));
    }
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
