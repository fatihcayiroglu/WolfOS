//! Address space for a function that firmware never configured
//! (ADR-0311): size its BARs, read the windows its bridge forwards, and
//! place each BAR inside them, naturally aligned and clear of every
//! range already in use.
//!
//! Pure: the caller reads and writes configuration space. Encodings are
//! those of Linux 6.12's `include/uapi/linux/pci_regs.h`
//! (`wolfos/refs/linux-v6.12`):
//!
//! - BAR bit 0 is I/O space. A memory BAR's bits 2..1 give its type
//!   (0b10 is 64-bit) and bit 3 marks it prefetchable.
//! - A bridge forwards memory from the 16-bit base at 0x20 to the limit at
//!   0x22, address bits 31..20 in bits 15..4. The limit's low 20 bits are
//!   all ones.
//! - It forwards prefetchable memory the same way at 0x24/0x26. Type 1 in
//!   the low nibble means a 64-bit window, with upper halves at 0x28 and
//!   0x2c.
//! - It forwards I/O at 0x1c/0x1d, address bits 15..12 in bits 7..4. Type
//!   1 means 32-bit, with upper halves at 0x30/0x32.
//! - A window whose base is above its limit is closed.

/// Standard BARs of a header type 0 function.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) const BARS: usize = 6;

#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const SPACE_IO: u32 = 0x1;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const MEM_TYPE_MASK: u32 = 0x6;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const MEM_TYPE_64: u32 = 0x4;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const MEM_TYPE_1M: u32 = 0x2;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const MEM_PREFETCH: u32 = 0x8;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const MEM_MASK: u32 = !0xf;
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
const IO_MASK: u32 = !0x3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) enum BarKind {
    Io,
    Mem32 { prefetch: bool },
    /// Takes this BAR and the next.
    Mem64 { prefetch: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) struct Bar {
    pub index: u8,
    pub kind: BarKind,
    /// A power of two.
    pub size: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) enum SizeError {
    /// A BAR reads all ones before sizing: the function is not there.
    Absent,
    /// A size that is not a power of two, a below-1M type, or a 64-bit
    /// BAR in the last slot.
    Malformed(u8),
}

/// The BARs a function has, from each BAR's value before sizing
/// (`original`) and after all ones were written to it (`probed`). Unused
/// BARs, which read back zero, are left out.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) fn size_bars(original: [u32; BARS], probed: [u32; BARS]) -> Result<[Option<Bar>; BARS], SizeError> {
    let mut bars = [None; BARS];
    let mut index = 0;
    while index < BARS {
        let at = index as u8;
        if original[index] == u32::MAX {
            return Err(SizeError::Absent);
        }
        let value = probed[index];
        if value == 0 {
            index += 1;
            continue;
        }
        if value & SPACE_IO != 0 {
            // A 16-bit decoder returns zeros in the upper half.
            let mask = value & IO_MASK;
            let mask = if mask >> 16 == 0 { mask | 0xffff_0000 } else { mask };
            bars[index] = Some(Bar { index: at, kind: BarKind::Io, size: power_of_two(u64::from(!mask) + 1, at)? });
            index += 1;
            continue;
        }
        let prefetch = value & MEM_PREFETCH != 0;
        match value & MEM_TYPE_MASK {
            MEM_TYPE_64 => {
                if index + 1 >= BARS {
                    return Err(SizeError::Malformed(at));
                }
                let mask = (u64::from(probed[index + 1]) << 32) | u64::from(value & MEM_MASK);
                bars[index] = Some(Bar { index: at, kind: BarKind::Mem64 { prefetch }, size: power_of_two((!mask).wrapping_add(1), at)? });
                index += 2;
            }
            MEM_TYPE_1M => return Err(SizeError::Malformed(at)),
            _ => {
                let mask = value & MEM_MASK;
                bars[index] = Some(Bar {
                    index: at,
                    kind: BarKind::Mem32 { prefetch },
                    size: power_of_two(u64::from(!mask) + 1, at)?,
                });
                index += 1;
            }
        }
    }
    Ok(bars)
}

#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
fn power_of_two(size: u64, at: u8) -> Result<u64, SizeError> {
    if size == 0 || !size.is_power_of_two() {
        return Err(SizeError::Malformed(at));
    }
    Ok(size)
}

/// An inclusive address range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Window {
    pub base: u64,
    pub limit: u64,
}

impl Window {
    const fn new(base: u64, limit: u64) -> Option<Self> {
        if base > limit { None } else { Some(Self { base, limit }) }
    }

    #[cfg(any(test, feature = "pcie-hotplug-smoke"))]
    const fn overlaps(&self, other: &Window) -> bool {
        self.base <= other.limit && other.base <= self.limit
    }
}

/// What a bridge forwards to the buses below it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Windows {
    pub memory: Option<Window>,
    pub prefetch: Option<Window>,
    pub io: Option<Window>,
}

/// A bridge's windows from its dwords at 0x1c, 0x20, 0x24, 0x28, 0x2c
/// and 0x30. Any of them reading all ones reads as no window at all.
pub(crate) fn bridge_windows(io: u32, memory: u32, prefetch: u32, prefetch_base_upper: u32, prefetch_limit_upper: u32, io_upper: u32) -> Windows {
    if [io, memory, prefetch, prefetch_base_upper, prefetch_limit_upper, io_upper].contains(&u32::MAX) {
        return Windows::default();
    }
    let memory_window = Window::new(
        u64::from(memory & 0xfff0) << 16,
        (u64::from((memory >> 16) & 0xfff0) << 16) | 0xf_ffff,
    );
    let wide = prefetch & 0xf == 1;
    let (base_upper, limit_upper) =
        if wide { (u64::from(prefetch_base_upper), u64::from(prefetch_limit_upper)) } else { (0, 0) };
    let prefetch_window = Window::new(
        (base_upper << 32) | (u64::from(prefetch & 0xfff0) << 16),
        (limit_upper << 32) | (u64::from((prefetch >> 16) & 0xfff0) << 16) | 0xf_ffff,
    );
    let io_wide = io & 0xf == 1;
    let (io_base_upper, io_limit_upper) =
        if io_wide { (u64::from(io_upper & 0xffff), u64::from(io_upper >> 16)) } else { (0, 0) };
    let io_window = Window::new(
        (io_base_upper << 16) | (u64::from(io & 0xf0) << 8),
        (io_limit_upper << 16) | (u64::from((io >> 8) & 0xf0) << 8) | 0xfff,
    );
    Windows { memory: memory_window, prefetch: prefetch_window, io: io_window }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) enum PlaceError {
    /// This memory BAR fits no window the bridge forwards.
    DoesNotFit(u8),
}

/// Where each BAR goes. A memory BAR that fits nowhere refuses the whole
/// placement, so nothing is half placed. An I/O BAR with no I/O window,
/// or none with room, is left unplaced; I/O decode must then stay off.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) struct Placement {
    pub address: [Option<u64>; BARS],
    pub io_unplaced: bool,
}

/// Place `bars` inside `windows`, clear of every range in `used` and of
/// each other, largest first, each at the lowest address its size
/// aligns to.
///
/// - A prefetchable BAR tries the prefetchable window first. A 64-bit
///   one may go there above 4 GiB; a 32-bit one only below.
/// - Any memory BAR may go in the memory window, which is below 4 GiB.
/// - A non-prefetchable BAR never goes in the prefetchable window.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) fn place(bars: &[Option<Bar>; BARS], windows: &Windows, used: &[Window]) -> Result<Placement, PlaceError> {
    let mut placement = Placement::default();
    let mut taken: [Option<Window>; BARS] = [None; BARS];
    let mut order: [Option<Bar>; BARS] = *bars;
    // Largest first; equal sizes keep BAR order.
    order.sort_unstable_by(|a, b| match (a, b) {
        (Some(a), Some(b)) => b.size.cmp(&a.size).then(a.index.cmp(&b.index)),
        (Some(_), None) => core::cmp::Ordering::Less,
        (None, Some(_)) => core::cmp::Ordering::Greater,
        (None, None) => core::cmp::Ordering::Equal,
    });
    for bar in order.iter().flatten() {
        let candidates: [Option<Window>; 2] = match bar.kind {
            BarKind::Io => [windows.io, None],
            BarKind::Mem32 { prefetch: true } => [windows.prefetch.and_then(below_4g), windows.memory],
            BarKind::Mem64 { prefetch: true } => [windows.prefetch, windows.memory],
            BarKind::Mem32 { prefetch: false } | BarKind::Mem64 { prefetch: false } => [windows.memory, None],
        };
        let found = candidates
            .iter()
            .flatten()
            .find_map(|window| lowest_fit(*window, bar.size, used, &taken));
        match (found, bar.kind) {
            (Some(range), _) => {
                taken[usize::from(bar.index)] = Some(range);
                placement.address[usize::from(bar.index)] = Some(range.base);
            }
            (None, BarKind::Io) => placement.io_unplaced = true,
            (None, _) => return Err(PlaceError::DoesNotFit(bar.index)),
        }
    }
    Ok(placement)
}

#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
fn below_4g(window: Window) -> Option<Window> {
    Window::new(window.base, window.limit.min(0xffff_ffff))
}

/// The lowest `size`-aligned range of `size` bytes inside `window` that
/// overlaps nothing in `used` or `taken`.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
fn lowest_fit(window: Window, size: u64, used: &[Window], taken: &[Option<Window>; BARS]) -> Option<Window> {
    let mut base = window.base.checked_add(size - 1)? & !(size - 1);
    loop {
        let limit = base.checked_add(size - 1)?;
        if limit > window.limit {
            return None;
        }
        let candidate = Window { base, limit };
        let blocker = used
            .iter()
            .chain(taken.iter().flatten())
            .filter(|other| other.overlaps(&candidate))
            .map(|other| other.limit)
            .max();
        match blocker {
            None => return Some(candidate),
            // Past the furthest blocker, at the next aligned address.
            Some(end) => base = end.checked_add(1)?.checked_add(size - 1)? & !(size - 1),
        }
    }
}

/// The value to write to a BAR's low dword and, for a 64-bit BAR, the
/// next one: the address with the BAR's own type bits kept.
#[cfg(any(test, feature = "pcie-hotplug-smoke"))]
pub(crate) fn bar_values(bar: &Bar, address: u64, original_low: u32) -> (u32, Option<u32>) {
    match bar.kind {
        BarKind::Io => ((address as u32 & IO_MASK) | (original_low & !IO_MASK), None),
        BarKind::Mem32 { .. } => ((address as u32 & MEM_MASK) | (original_low & !MEM_MASK), None),
        BarKind::Mem64 { .. } => (((address as u32) & MEM_MASK) | (original_low & !MEM_MASK), Some((address >> 32) as u32)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EDU_ORIGINAL: [u32; BARS] = [0, 0, 0, 0, 0, 0];
    /// QEMU's EDU: one 1 MiB, 32-bit, non-prefetchable memory BAR.
    const EDU_PROBED: [u32; BARS] = [0xfff0_0000, 0, 0, 0, 0, 0];

    fn windows(memory: (u64, u64)) -> Windows {
        Windows { memory: Window::new(memory.0, memory.1), prefetch: None, io: None }
    }

    #[test]
    fn sizes_come_from_the_bits_that_stay_zero() {
        let bars = size_bars(EDU_ORIGINAL, EDU_PROBED).unwrap();
        assert_eq!(bars[0], Some(Bar { index: 0, kind: BarKind::Mem32 { prefetch: false }, size: 0x10_0000 }));
        assert!(bars[1..].iter().all(Option::is_none));
        // A 64-bit prefetchable 8 GiB BAR, an I/O BAR with a 16-bit decoder.
        let probed = [0x0000_000c, 0xffff_fffe, 0xffff_ffe1, 0, 0, 0];
        let bars = size_bars([0; BARS], probed).unwrap();
        assert_eq!(bars[0], Some(Bar { index: 0, kind: BarKind::Mem64 { prefetch: true }, size: 0x2_0000_0000 }));
        assert_eq!(bars[1], None);
        assert_eq!(bars[2], Some(Bar { index: 2, kind: BarKind::Io, size: 0x20 }));
        let probed = [0x0000_ffe1, 0, 0, 0, 0, 0];
        assert_eq!(size_bars([0; BARS], probed).unwrap()[0].unwrap().size, 0x20);
    }

    #[test]
    fn malformed_or_absent_bars_refuse() {
        assert_eq!(size_bars([u32::MAX; BARS], EDU_PROBED), Err(SizeError::Absent));
        // Not a power of two.
        assert_eq!(size_bars([0; BARS], [0xfff0_1000, 0, 0, 0, 0, 0]), Err(SizeError::Malformed(0)));
        // Below-1M type and a 64-bit BAR in the last slot.
        assert_eq!(size_bars([0; BARS], [0xfff0_0002, 0, 0, 0, 0, 0]), Err(SizeError::Malformed(0)));
        assert_eq!(size_bars([0; BARS], [0, 0, 0, 0, 0, 0xfff0_0004]), Err(SizeError::Malformed(5)));
        // A BAR whose every bit is writable decodes nothing sensible.
        assert_eq!(size_bars([0; BARS], [0xffff_fff0, 0, 0, 0, 0, 0]).unwrap()[0].unwrap().size, 0x10);
    }

    #[test]
    fn bridge_windows_decode_and_closed_windows_read_as_none() {
        // QEMU root port as SeaBIOS leaves it: memory 0xfe800000..0xfe9fffff,
        // prefetchable 64-bit closed (base above limit), I/O 0x1000..0x1fff.
        let w = bridge_windows(0x0000_1010, 0xfe90_fe80, 0x0001_fff1, 0, 0, 0);
        assert_eq!(w.memory, Some(Window { base: 0xfe80_0000, limit: 0xfe9f_ffff }));
        assert_eq!(w.prefetch, None);
        assert_eq!(w.io, Some(Window { base: 0x1000, limit: 0x1fff }));
        // A 64-bit prefetchable window above 4 GiB.
        let w = bridge_windows(0x00f0, 0x0000_fff0, 0x0001_0001, 0x8, 0x8, 0);
        assert_eq!(w.prefetch, Some(Window { base: 0x8_0000_0000, limit: 0x8_000f_ffff }));
        assert_eq!(w.memory, None);
        assert_eq!(w.io, None);
        // A 32-bit prefetchable window ignores the upper dwords.
        let w = bridge_windows(0, 0, 0x0010_0010, 0x8, 0x8, 0);
        assert_eq!(w.prefetch, Some(Window { base: 0x10_0000, limit: 0x1f_ffff }));
        // Unreadable bridge: no window.
        assert_eq!(bridge_windows(u32::MAX, 0xfe90_fe80, 0, 0, 0, 0), Windows::default());
    }

    #[test]
    fn a_bar_goes_at_the_lowest_aligned_free_address_in_its_window() {
        let bars = size_bars(EDU_ORIGINAL, EDU_PROBED).unwrap();
        let w = windows((0xfe80_0000, 0xfe9f_ffff));
        let placed = place(&bars, &w, &[]).unwrap();
        assert_eq!(placed.address[0], Some(0xfe80_0000));
        // A used range pushes it to the next aligned megabyte.
        let used = [Window { base: 0xfe80_0000, limit: 0xfe80_0fff }];
        assert_eq!(place(&bars, &w, &used).unwrap().address[0], Some(0xfe90_0000));
        // Nothing left: refused, nothing placed.
        let used = [Window { base: 0xfe80_0000, limit: 0xfe9f_0000 }];
        assert_eq!(place(&bars, &w, &used), Err(PlaceError::DoesNotFit(0)));
        // A window too small, or misaligned so that no aligned megabyte fits.
        assert_eq!(place(&bars, &windows((0xfe80_0000, 0xfe8f_fffe)), &[]), Err(PlaceError::DoesNotFit(0)));
        assert_eq!(place(&bars, &Windows::default(), &[]), Err(PlaceError::DoesNotFit(0)));
    }

    #[test]
    fn largest_first_and_never_overlapping_each_other() {
        let probed = [0xffff_f000, 0xfff0_0000, 0xffff_0000, 0, 0, 0];
        let bars = size_bars([0; BARS], probed).unwrap();
        let w = windows((0x1000_0000, 0x101f_ffff));
        let placed = place(&bars, &w, &[]).unwrap();
        assert_eq!(placed.address[1], Some(0x1000_0000));
        assert_eq!(placed.address[2], Some(0x1010_0000));
        assert_eq!(placed.address[0], Some(0x1011_0000));
        let ranges: Vec<Window> = bars
            .iter()
            .flatten()
            .map(|bar| {
                let base = placed.address[usize::from(bar.index)].unwrap();
                assert_eq!(base % bar.size, 0, "aligned");
                Window { base, limit: base + bar.size - 1 }
            })
            .collect();
        for (i, a) in ranges.iter().enumerate() {
            assert!(w.memory.unwrap().base <= a.base && a.limit <= w.memory.unwrap().limit);
            for b in &ranges[i + 1..] {
                assert!(!a.overlaps(b));
            }
        }
    }

    #[test]
    fn prefetchable_and_io_follow_their_windows() {
        // 64-bit prefetchable 1 MiB, 32-bit non-prefetchable 4 KiB, I/O 32 bytes.
        let probed = [0xfff0_000c, 0xffff_ffff, 0xffff_f000, 0xffff_ffe1, 0, 0];
        let bars = size_bars([0; BARS], probed).unwrap();
        let w = Windows {
            memory: Window::new(0xfe80_0000, 0xfe9f_ffff),
            prefetch: Window::new(0x8_0000_0000, 0x8_000f_ffff),
            io: Window::new(0x1000, 0x1fff),
        };
        let placed = place(&bars, &w, &[]).unwrap();
        assert_eq!(placed.address[0], Some(0x8_0000_0000));
        assert_eq!(placed.address[2], Some(0xfe80_0000));
        assert_eq!(placed.address[3], Some(0x1000));
        assert!(!placed.io_unplaced);
        // No prefetchable window: the 64-bit BAR may use the memory window.
        let low = Windows { prefetch: None, ..w };
        assert_eq!(place(&bars, &low, &[]).unwrap().address[0], Some(0xfe80_0000));
        // A non-prefetchable BAR never goes in the prefetchable window.
        let only_prefetch = Windows { memory: None, ..w };
        assert_eq!(place(&bars, &only_prefetch, &[]), Err(PlaceError::DoesNotFit(2)));
        // A 32-bit prefetchable BAR stays below 4 GiB.
        let bars32 = size_bars([0; BARS], [0xfff0_0008, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(place(&bars32, &Windows { memory: None, ..w }, &[]), Err(PlaceError::DoesNotFit(0)));
        // No I/O window: memory is still placed, I/O decode must stay off.
        let no_io = Windows { io: None, ..w };
        let placed = place(&bars, &no_io, &[]).unwrap();
        assert!(placed.io_unplaced && placed.address[3].is_none() && placed.address[2].is_some());
    }

    #[test]
    fn values_keep_the_type_bits() {
        let edu = size_bars(EDU_ORIGINAL, EDU_PROBED).unwrap()[0].unwrap();
        assert_eq!(bar_values(&edu, 0xfe80_0000, 0), (0xfe80_0000, None));
        let wide = Bar { index: 0, kind: BarKind::Mem64 { prefetch: true }, size: 0x10_0000 };
        assert_eq!(bar_values(&wide, 0x8_0010_0000, 0xc), (0x0010_000c, Some(0x8)));
        let io = Bar { index: 3, kind: BarKind::Io, size: 0x20 };
        assert_eq!(bar_values(&io, 0x1020, 0x1), (0x1021, None));
    }
}
