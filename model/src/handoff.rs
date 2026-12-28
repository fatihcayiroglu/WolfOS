//! What WolfStart works out before it hands the machine to a kernel
//! (ADR-0459): where the kernel's parts go, and the memory map it is told.
//!
//! The image is a file from a disk. It was checked against its digest, but
//! without a trusted key that says nothing of who made it, so every field is
//! checked before it is used.

pub const PAGE: u64 = 4096;
/// Where kernels are linked, and where WolfStart itself begins.
pub const KERNEL_BASE: u64 = 0xffff_ffff_8000_0000;
pub const START_BASE: u64 = 0xffff_ffff_c000_0000;

/// Limine's memory map types.
pub const USABLE: u64 = 0;
pub const RECLAIMABLE: u64 = 5;
pub const EXECUTABLE: u64 = 6;

/// One loadable part of a kernel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Part {
    pub address: u64,
    /// Bytes in memory; those past `filled` are zero.
    pub size: u64,
    pub offset: usize,
    pub filled: usize,
    pub write: bool,
    pub execute: bool,
}

impl Part {
    /// The pages it lies in.
    pub fn pages(&self) -> (u64, u64) {
        (self.address / PAGE * PAGE, (self.address + self.size).next_multiple_of(PAGE))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageError {
    /// Not a static x86-64 executable of one the kernel's kind.
    Header,
    /// More parts than `PARTS`, or none.
    Parts,
    /// A part outside the file, the kernel's addresses or its order.
    Place,
    /// A part both writable and executable.
    Rights,
    /// The entry point is in no executable part.
    Entry,
}

pub const PARTS: usize = 8;

/// A kernel's parts, in order of address, no two in one page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    parts: [Part; PARTS],
    count: usize,
    pub entry: u64,
}

impl Image {
    pub fn parse(file: &[u8]) -> Result<Self, ImageError> {
        let word = |at: usize, bytes: usize| -> Option<u64> {
            let field = file.get(at..at.checked_add(bytes)?)?;
            Some(field.iter().rev().fold(0, |value, byte| value << 8 | u64::from(*byte)))
        };
        let head = |at, bytes| word(at, bytes).ok_or(ImageError::Header);
        // 64-bit, little endian, version 1; ET_EXEC; x86-64.
        if !file.starts_with(b"\x7fELF\x02\x01\x01") || head(16, 2)? != 2 || head(18, 2)? != 62 || head(54, 2)? != 56 {
            return Err(ImageError::Header);
        }
        let (entry, table, entries) = (head(24, 8)?, head(32, 8)?, head(56, 2)?);
        let table = usize::try_from(table).map_err(|_| ImageError::Header)?;
        let mut image = Self { parts: [Part::default(); PARTS], count: 0, entry };
        let mut end = KERNEL_BASE;
        for index in 0..entries as usize {
            let at = table.checked_add(index * 56).ok_or(ImageError::Header)?;
            // Only PT_LOAD has bytes to place.
            if head(at, 4)? != 1 || head(at + 40, 8)? == 0 {
                continue;
            }
            let (rights, offset, address) = (head(at + 4, 4)?, head(at + 8, 8)?, head(at + 16, 8)?);
            let (filled, size) = (head(at + 32, 8)?, head(at + 40, 8)?);
            let last = address.checked_add(size).ok_or(ImageError::Place)?;
            let stop = offset.checked_add(filled).ok_or(ImageError::Place)?;
            if address / PAGE * PAGE < end || last > START_BASE || filled > size || stop > file.len() as u64 {
                return Err(ImageError::Place);
            }
            let part = Part {
                address,
                size,
                offset: offset as usize,
                filled: filled as usize,
                write: rights & 2 != 0,
                execute: rights & 1 != 0,
            };
            if part.write && part.execute {
                return Err(ImageError::Rights);
            }
            *image.parts.get_mut(image.count).ok_or(ImageError::Parts)? = part;
            image.count += 1;
            end = part.pages().1;
        }
        if image.count == 0 {
            return Err(ImageError::Parts);
        }
        let inside = |part: &Part| part.execute && (part.address..part.address + part.size).contains(&entry);
        if !image.parts().iter().any(inside) {
            return Err(ImageError::Entry);
        }
        Ok(image)
    }

    pub fn parts(&self) -> &[Part] {
        &self.parts[..self.count]
    }

    /// The first page and the end of the last.
    pub fn pages(&self) -> (u64, u64) {
        (self.parts[0].pages().0, self.parts[self.count - 1].pages().1)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub first: u64,
    pub end: u64,
    pub kind: u64,
}

/// A memory map being changed: spans in order, none overlapping.
pub struct Map<'a> {
    spans: &'a mut [Span],
    count: usize,
}

impl<'a> Map<'a> {
    pub fn new(spans: &'a mut [Span]) -> Self {
        Self { spans, count: 0 }
    }

    /// Add the next span of the firmware's map. `None`: no room, or it is not
    /// after the one before.
    pub fn push(&mut self, span: Span) -> Option<()> {
        let after = self.spans().last().is_none_or(|last| last.end <= span.first);
        if span.first >= span.end {
            return (span.first == span.end).then_some(());
        }
        if !after {
            return None;
        }
        *self.spans.get_mut(self.count)? = span;
        self.count += 1;
        Some(())
    }

    pub fn spans(&self) -> &[Span] {
        &self.spans[..self.count]
    }

    /// Take `bytes`, in whole pages, from the end of the largest usable span,
    /// and count them as `kind`: where they begin.
    pub fn take(&mut self, bytes: u64, kind: u64) -> Option<u64> {
        let bytes = bytes.checked_next_multiple_of(PAGE)?;
        let room = |span: &Span| (span.end / PAGE * PAGE).saturating_sub(span.first.next_multiple_of(PAGE));
        // A page stays, so the span does not vanish while the map is read.
        let span = *self.spans().iter().filter(|span| span.kind == USABLE && room(span) > bytes).max_by_key(|span| room(span))?;
        let end = span.end / PAGE * PAGE;
        self.turn(end - bytes, end, USABLE, kind)?;
        Some(end - bytes)
    }

    /// Count `first..end`, which lies in one span of `from`, as `to`.
    pub fn turn(&mut self, first: u64, end: u64, from: u64, to: u64) -> Option<()> {
        if first >= end {
            return None;
        }
        let at = self.spans().iter().position(|span| span.kind == from && span.first <= first && end <= span.end)?;
        let whole = self.spans[at];
        let pieces = [
            Span { end: first, ..whole },
            Span { first, end, kind: to },
            Span { first: end, ..whole },
        ];
        let kept = pieces.iter().filter(|piece| piece.first < piece.end).count();
        if self.count + kept - 1 > self.spans.len() {
            return None;
        }
        self.spans.copy_within(at + 1..self.count, at + kept);
        for (place, piece) in (at..).zip(pieces.into_iter().filter(|piece| piece.first < piece.end)) {
            self.spans[place] = piece;
        }
        self.count += kept - 1;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An executable with these parts: address, file bytes, size, rights.
    fn elf(entry: u64, parts: &[(u64, usize, u64, u32)]) -> Vec<u8> {
        let mut file = vec![0; 64 + 56 * parts.len()];
        file[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        file[16..18].copy_from_slice(&2u16.to_le_bytes());
        file[18..20].copy_from_slice(&62u16.to_le_bytes());
        file[24..32].copy_from_slice(&entry.to_le_bytes());
        file[32..40].copy_from_slice(&64u64.to_le_bytes());
        file[54..56].copy_from_slice(&56u16.to_le_bytes());
        file[56..58].copy_from_slice(&(parts.len() as u16).to_le_bytes());
        for (index, (address, bytes, size, rights)) in parts.iter().enumerate() {
            let (at, offset) = (64 + 56 * index, file.len() as u64);
            file[at..at + 4].copy_from_slice(&1u32.to_le_bytes());
            file[at + 4..at + 8].copy_from_slice(&rights.to_le_bytes());
            for (field, value) in [(8, offset), (16, *address), (32, *bytes as u64), (40, *size)] {
                file[at + field..at + field + 8].copy_from_slice(&value.to_le_bytes());
            }
            file.extend(std::iter::repeat_n(index as u8 + 1, *bytes));
        }
        file
    }

    const K: u64 = KERNEL_BASE;

    #[test]
    fn a_kernel_is_taken_apart() {
        let file = elf(K + 0x1010, &[(K, 100, 100, 6), (K + 0x1000, 50, 0x1800, 5), (K + 0x3000, 10, 0x5000, 6)]);
        let image = Image::parse(&file).unwrap();
        assert_eq!((image.pages(), image.entry), ((K, K + 0x8000), K + 0x1010));
        let part = image.parts()[1];
        assert_eq!((part.pages(), part.write, part.execute), ((K + 0x1000, K + 0x3000), false, true));
        assert_eq!(file[part.offset..part.offset + part.filled], [2; 50]);
    }

    #[test]
    fn a_kernel_that_does_not_fit_the_rules_is_refused() {
        let refused = |entry, parts: &[_]| Image::parse(&elf(entry, parts)).unwrap_err();
        let good = (K, 10, 10, 5);
        assert_eq!(refused(K, &[]), ImageError::Parts);
        assert_eq!(refused(K, &[(K, 10, 10, 7)]), ImageError::Rights);
        assert_eq!(refused(K + 10, &[good]), ImageError::Entry);
        assert_eq!(refused(K, &[(K, 10, 10, 6)]), ImageError::Entry);
        for bad in [
            (K - 0x1000, 10, 10, 4),
            (START_BASE - 5, 10, 10, 4),
            (K + 0x800, 10, 10, 4),
            (K + 0x1000, 10, 9, 4),
            (K + 0x1000, 10, u64::MAX, 4),
        ] {
            assert_eq!(refused(K, &[good, bad]), ImageError::Place, "{bad:x?}");
        }
        let many: Vec<_> = (0..9).map(|i| (K + i * 0x1000, 1, 1, 5)).collect();
        assert_eq!(refused(K, &many), ImageError::Parts);
        // Every byte changed, and every length: an error, or parts that lie
        // where they may.
        let whole = elf(K, &[good, (K + 0x1000, 9, 5000, 6)]);
        for at in 0..whole.len() {
            let _ = Image::parse(&whole[..at]);
            for bit in 0..8 {
                let mut file = whole.clone();
                file[at] ^= 1 << bit;
                if let Ok(image) = Image::parse(&file) {
                    for part in image.parts() {
                        assert!(part.address >= K && part.address + part.size <= START_BASE);
                        assert!(part.offset + part.filled <= file.len() && part.filled as u64 <= part.size);
                    }
                }
            }
        }
    }

    #[test]
    fn memory_is_taken_and_given_back() {
        let mut spans = [Span::default(); 7];
        let mut map = Map::new(&mut spans);
        let span = |first, end, kind| Span { first, end, kind };
        for next in [span(0x1000, 0x9000, USABLE), span(0x9000, 0x9000, 9), span(0x9000, 0xc000, EXECUTABLE), span(0x10_0000, 0x18_0010, USABLE)] {
            map.push(next).unwrap();
        }
        assert_eq!(map.push(span(0x17_0000, 0x20_0000, USABLE)), None, "it overlaps");
        // The end of the largest one, in whole pages.
        assert_eq!(map.take(0x1001, EXECUTABLE), Some(0x17_e000));
        assert_eq!(map.spans()[2..], [span(0x10_0000, 0x17_e000, USABLE), span(0x17_e000, 0x18_0000, EXECUTABLE), span(0x18_0000, 0x18_0010, USABLE)]);
        assert_eq!(map.take(0x7f_0000, RECLAIMABLE), None);
        assert_eq!(map.take(u64::MAX, RECLAIMABLE), None);
        // A module nobody needs.
        assert_eq!(map.turn(0xa000, 0xb000, EXECUTABLE, USABLE), Some(()));
        assert_eq!(map.spans()[1..4], [span(0x9000, 0xa000, EXECUTABLE), span(0xa000, 0xb000, USABLE), span(0xb000, 0xc000, EXECUTABLE)]);
        assert_eq!(map.turn(0x9000, 0xa001, EXECUTABLE, USABLE), None, "not one span");
        assert_eq!(map.turn(0x9000, 0x9000, EXECUTABLE, USABLE), None);
        // No room for another span: nothing changes.
        let before = map.spans().to_vec();
        assert_eq!(map.take(0x1000, RECLAIMABLE), None);
        assert_eq!(map.spans(), before);
        assert_eq!(map.turn(0x9000, 0xa000, EXECUTABLE, USABLE), Some(()), "a whole span needs none");
    }
}
