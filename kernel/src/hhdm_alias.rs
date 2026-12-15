//! Read-only HHDM aliases for kernel stack frames (ADR-0198).
//!
//! Limine maps all of physical memory writable at the HHDM, usually with
//! 2 MiB or 1 GiB leaves. A kernel stack's guard page catches an overflow
//! through the stack's own address, but the same frames stay writable
//! through their HHDM alias, so a stray pointer into the HHDM can still
//! corrupt a live stack. This module clears the writable bit on the 4 KiB
//! HHDM leaf of each listed frame, splitting a 1 GiB or 2 MiB leaf into
//! translation-equal smaller leaves first.
//!
//! Pure table logic only: the caller supplies table access and table
//! frames, and flushes the TLB afterwards. Entry layout (present 0,
//! writable 1, page size 7, address bits 12..51, large-page attribute
//! bit 12) is the one Linux 6.12 `pgtable_types.h` and QEMU 8.2.2
//! `target/i386/cpu.h` both use. A large leaf with its PAT bit or any
//! reserved low address bit set is refused, never translated, so no cache
//! attribute is guessed.

pub const PAGE: u64 = 4096;
const PRESENT: u64 = 1 << 0;
const WRITABLE: u64 = 1 << 1;
const USER: u64 = 1 << 2;
const ACCESSED: u64 = 1 << 5;
const PAGE_SIZE: u64 = 1 << 7;
/// Physical address bits 12..51 of any entry.
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
const SIZE_2M: u64 = 1 << 21;
const SIZE_1G: u64 = 1 << 30;
const ENTRIES: usize = 512;

/// Reads and writes one 64-bit entry of the page table in the frame at
/// physical address `table`.
pub trait TableMemory {
    fn read(&self, table: u64, index: usize) -> u64;
    fn write(&mut self, table: u64, index: usize, value: u64);
}

/// Supplies one 4 KiB frame for a new page table. Its old contents do
/// not matter: all 512 entries are written before it is linked.
pub trait TableFrames {
    fn table(&mut self) -> Option<u64>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AliasRefusal {
    /// A frame is unaligned or its HHDM address is not canonical.
    BadFrame,
    /// A level on the way to the alias is not present.
    NotMapped,
    /// The leaf at the frame's HHDM address does not map that frame.
    AliasMismatch,
    /// A 1 GiB or 2 MiB leaf has its PAT bit or a reserved address bit
    /// set; splitting it would need a cache-attribute translation.
    LargeLeafAttributes,
    /// No frame was available for a split table. Splits already made
    /// are translation-equal; no alias was made read-only.
    NoFrame,
    /// After the change, an alias is not a present, read-only 4 KiB leaf
    /// for its frame.
    Readback,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct AliasReport {
    /// Frames whose alias is now read-only.
    pub read_only: usize,
    pub split_1g: usize,
    pub split_2m: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Leaf {
    Huge1G,
    Huge2M,
    Page,
}

#[derive(Clone, Copy, Debug)]
struct Found {
    leaf: Leaf,
    table: u64,
    index: usize,
    entry: u64,
}

fn alias_of(hhdm: u64, frame: u64) -> Result<u64, AliasRefusal> {
    // Outside ADDRESS: unaligned, or beyond 52 physical address bits.
    if frame & !ADDRESS != 0 {
        return Err(AliasRefusal::BadFrame);
    }
    let virt = hhdm.checked_add(frame).ok_or(AliasRefusal::BadFrame)?;
    // Canonical upper half: bits 47..63 all set.
    if virt >> 47 != 0x1_ffff {
        return Err(AliasRefusal::BadFrame);
    }
    Ok(virt)
}

fn index(virt: u64, level: u32) -> usize {
    ((virt >> (12 + 9 * level)) & 0x1ff) as usize
}

fn walk(mem: &impl TableMemory, root: u64, virt: u64) -> Result<Found, AliasRefusal> {
    let pml4e = mem.read(root, index(virt, 3));
    if pml4e & PRESENT == 0 {
        return Err(AliasRefusal::NotMapped);
    }
    let pdpt = pml4e & ADDRESS;
    let pdpte = mem.read(pdpt, index(virt, 2));
    if pdpte & PRESENT == 0 {
        return Err(AliasRefusal::NotMapped);
    }
    if pdpte & PAGE_SIZE != 0 {
        return Ok(Found { leaf: Leaf::Huge1G, table: pdpt, index: index(virt, 2), entry: pdpte });
    }
    let pd = pdpte & ADDRESS;
    let pde = mem.read(pd, index(virt, 1));
    if pde & PRESENT == 0 {
        return Err(AliasRefusal::NotMapped);
    }
    if pde & PAGE_SIZE != 0 {
        return Ok(Found { leaf: Leaf::Huge2M, table: pd, index: index(virt, 1), entry: pde });
    }
    let pt = pde & ADDRESS;
    let pte = mem.read(pt, index(virt, 0));
    if pte & PRESENT == 0 {
        return Err(AliasRefusal::NotMapped);
    }
    Ok(Found { leaf: Leaf::Page, table: pt, index: index(virt, 0), entry: pte })
}

fn size(leaf: Leaf) -> u64 {
    match leaf {
        Leaf::Huge1G => SIZE_1G,
        Leaf::Huge2M => SIZE_2M,
        Leaf::Page => PAGE,
    }
}

/// The leaf maps `frame` at `virt`, and a large leaf has no attribute or
/// reserved bit between bit 12 and its own alignment.
fn check(found: Found, virt: u64, frame: u64) -> Result<(), AliasRefusal> {
    let size = size(found.leaf);
    // For a 4 KiB leaf, (size - 1) & ADDRESS is empty.
    if found.entry & (size - 1) & ADDRESS != 0 {
        return Err(AliasRefusal::LargeLeafAttributes);
    }
    let base = found.entry & ADDRESS & !(size - 1);
    if base + (virt & (size - 1)) != frame {
        return Err(AliasRefusal::AliasMismatch);
    }
    Ok(())
}

/// Replace one large leaf with a table of 512 leaves one level smaller
/// that map the same addresses with the same attributes.
fn split(
    mem: &mut impl TableMemory,
    frames: &mut impl TableFrames,
    found: Found,
) -> Result<(), AliasRefusal> {
    let (child_size, keep) = match found.leaf {
        // 2 MiB children keep the page-size bit.
        Leaf::Huge1G => (SIZE_2M, found.entry & !ADDRESS),
        // 4 KiB children: bit 7 becomes their PAT bit, which stays clear.
        Leaf::Huge2M => (PAGE, found.entry & !ADDRESS & !PAGE_SIZE),
        Leaf::Page => return Ok(()),
    };
    let base = found.entry & ADDRESS & !(size(found.leaf) - 1);
    let table = frames.table().ok_or(AliasRefusal::NoFrame)?;
    if table & !ADDRESS != 0 {
        return Err(AliasRefusal::NoFrame);
    }
    for child in 0..ENTRIES {
        mem.write(table, child, (base + child as u64 * child_size) | keep);
    }
    let parent = table | (found.entry & (PRESENT | WRITABLE | USER | ACCESSED));
    mem.write(found.table, found.index, parent);
    Ok(())
}

/// Make the HHDM alias of every frame in `frames_to_protect` a present,
/// read-only 4 KiB leaf. Checks every alias before changing anything,
/// splits every large leaf before clearing any writable bit, and reads
/// every alias back afterwards. The caller must flush each alias from
/// the TLB, and is the only CPU that walks or caches these tables.
pub fn write_protect(
    mem: &mut impl TableMemory,
    frames: &mut impl TableFrames,
    root: u64,
    hhdm: u64,
    frames_to_protect: &[u64],
) -> Result<AliasReport, AliasRefusal> {
    for &frame in frames_to_protect {
        let virt = alias_of(hhdm, frame)?;
        check(walk(mem, root, virt)?, virt, frame)?;
    }
    let mut report = AliasReport::default();
    for &frame in frames_to_protect {
        let virt = alias_of(hhdm, frame)?;
        loop {
            let found = walk(mem, root, virt)?;
            match found.leaf {
                Leaf::Huge1G => report.split_1g += 1,
                Leaf::Huge2M => report.split_2m += 1,
                Leaf::Page => break,
            }
            split(mem, frames, found)?;
        }
    }
    for &frame in frames_to_protect {
        let found = walk(mem, root, alias_of(hhdm, frame)?)?;
        mem.write(found.table, found.index, found.entry & !WRITABLE);
    }
    for &frame in frames_to_protect {
        let virt = alias_of(hhdm, frame)?;
        let found = walk(mem, root, virt).map_err(|_| AliasRefusal::Readback)?;
        if found.leaf != Leaf::Page || found.entry & WRITABLE != 0 || check(found, virt, frame).is_err() {
            return Err(AliasRefusal::Readback);
        }
        report.read_only += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const HHDM: u64 = 0xffff_8000_0000_0000;
    const ROOT: u64 = 0x10_0000;
    const PDPT: u64 = 0x10_1000;
    const NX: u64 = 1 << 63;
    const GLOBAL: u64 = 1 << 8;

    #[derive(Default)]
    struct Fake {
        tables: HashMap<u64, [u64; ENTRIES]>,
        next: u64,
        limit: usize,
        handed: usize,
    }

    impl TableMemory for Fake {
        fn read(&self, table: u64, index: usize) -> u64 {
            self.tables.get(&table).map_or(0, |t| t[index])
        }
        fn write(&mut self, table: u64, index: usize, value: u64) {
            self.tables.entry(table).or_insert([0; ENTRIES])[index] = value;
        }
    }

    struct Frames<'a>(&'a mut u64, &'a mut usize, usize);

    impl TableFrames for Frames<'_> {
        fn table(&mut self) -> Option<u64> {
            if *self.1 >= self.2 {
                return None;
            }
            *self.1 += 1;
            *self.0 += PAGE;
            Some(*self.0)
        }
    }

    /// HHDM's first 4 GiB as four 1 GiB leaves, writable, global, NX.
    fn one_gib_hhdm() -> Fake {
        let mut fake = Fake { next: 0x20_0000, limit: 16, ..Fake::default() };
        fake.write(ROOT, index(HHDM, 3), PDPT | PRESENT | WRITABLE);
        for gib in 0..4 {
            fake.write(PDPT, gib, (gib as u64) << 30 | PRESENT | WRITABLE | PAGE_SIZE | GLOBAL | ACCESSED | NX);
        }
        fake
    }

    fn protect(fake: &mut Fake, frames: &[u64]) -> Result<AliasReport, AliasRefusal> {
        let (mut next, mut handed, limit) = (fake.next, fake.handed, fake.limit);
        let result = write_protect(fake, &mut Frames(&mut next, &mut handed, limit), ROOT, HHDM, frames);
        fake.next = next;
        fake.handed = handed;
        result
    }

    /// The physical address and writability the tables give `virt`.
    fn translate(fake: &Fake, virt: u64) -> Option<(u64, bool)> {
        let found = walk(fake, ROOT, virt).ok()?;
        let size = size(found.leaf);
        let mut writable = found.entry & WRITABLE != 0;
        // A parent without the writable bit makes the whole range read-only.
        if found.leaf != Leaf::Huge1G {
            writable &= fake.read(PDPT, index(virt, 2)) & WRITABLE != 0;
        }
        Some(((found.entry & ADDRESS & !(size - 1)) + (virt & (size - 1)), writable))
    }

    #[test]
    fn a_frame_under_a_1g_leaf_is_split_to_a_read_only_4k_alias_and_nothing_else_changes() {
        let mut fake = one_gib_hhdm();
        let stack = [0x4020_3000, 0x4020_4000];
        let samples = [0, 0x4000_0000, 0x4020_2000, 0x4020_5000, 0x4060_0000, 0x7fff_f000, 0x8000_0000];
        let before: Vec<_> = samples.iter().map(|&p| translate(&fake, HHDM + p)).collect();
        assert_eq!(protect(&mut fake, &stack), Ok(AliasReport { read_only: 2, split_1g: 1, split_2m: 1 }));
        for &frame in &stack {
            assert_eq!(translate(&fake, HHDM + frame), Some((frame, false)));
        }
        let after: Vec<_> = samples.iter().map(|&p| translate(&fake, HHDM + p)).collect();
        assert_eq!(before, after, "every other alias maps the same frame, still writable");
        // The new 4 KiB leaves keep NX, global and accessed, and do not
        // carry the page-size bit (which would be their PAT bit).
        let found = walk(&fake, ROOT, HHDM + 0x4020_3000).unwrap();
        assert_eq!(found.entry & (NX | GLOBAL | ACCESSED | PAGE_SIZE), NX | GLOBAL | ACCESSED);
        let middle = walk(&fake, ROOT, HHDM + 0x4060_0000).unwrap();
        assert_eq!(middle.leaf, Leaf::Huge2M);
        assert_eq!(middle.entry & (NX | GLOBAL | PAGE_SIZE), NX | GLOBAL | PAGE_SIZE);
        // Parents link the new tables without NX or global, and present.
        assert_eq!(fake.read(PDPT, 1) & (PRESENT | WRITABLE | PAGE_SIZE | NX), PRESENT | WRITABLE);
        // Protecting again changes nothing and needs no table.
        let handed = fake.handed;
        assert_eq!(protect(&mut fake, &stack), Ok(AliasReport { read_only: 2, split_1g: 0, split_2m: 0 }));
        assert_eq!(fake.handed, handed);
    }

    #[test]
    fn frames_in_one_2m_range_share_a_single_split() {
        let mut fake = one_gib_hhdm();
        let frames: Vec<u64> = (0..32).map(|page| 0x8040_0000 + page * PAGE).collect();
        assert_eq!(protect(&mut fake, &frames), Ok(AliasReport { read_only: 32, split_1g: 1, split_2m: 1 }));
        assert_eq!(fake.handed, 2);
        assert_eq!(translate(&fake, HHDM + 0x8042_0000), Some((0x8042_0000, true)));
        assert_eq!(translate(&fake, HHDM + 0x803f_f000), Some((0x803f_f000, true)));
    }

    #[test]
    fn already_4k_aliases_need_no_split() {
        let mut fake = one_gib_hhdm();
        protect(&mut fake, &[0x1000]).unwrap();
        assert_eq!(protect(&mut fake, &[0x2000, 0x3000]), Ok(AliasReport { read_only: 2, split_1g: 0, split_2m: 0 }));
        assert_eq!(translate(&fake, HHDM + 0x4000), Some((0x4000, true)));
    }

    #[test]
    fn nothing_is_made_read_only_unless_every_alias_checks_out() {
        // Unaligned or out of range.
        for bad in [0x1001, 1 << 52] {
            let mut fake = one_gib_hhdm();
            assert_eq!(protect(&mut fake, &[0x1000, bad]), Err(AliasRefusal::BadFrame));
            assert_eq!(translate(&fake, HHDM + 0x1000), Some((0x1000, true)));
            assert_eq!(fake.handed, 0);
        }
        // Not mapped: beyond the four leaves, or a missing PML4 entry.
        let mut fake = one_gib_hhdm();
        assert_eq!(protect(&mut fake, &[0x1000, 4 << 30]), Err(AliasRefusal::NotMapped));
        assert_eq!(fake.handed, 0);
        let mut fake = one_gib_hhdm();
        fake.write(ROOT, index(HHDM, 3), 0);
        assert_eq!(protect(&mut fake, &[0x1000]), Err(AliasRefusal::NotMapped));
        // A leaf that maps another frame is not the alias.
        let mut fake = one_gib_hhdm();
        fake.write(PDPT, 2, (3 << 30) | PRESENT | WRITABLE | PAGE_SIZE);
        assert_eq!(protect(&mut fake, &[0x1000, 0x8000_1000]), Err(AliasRefusal::AliasMismatch));
        assert_eq!(translate(&fake, HHDM + 0x1000), Some((0x1000, true)));
        // A large leaf with its PAT bit set is not split.
        let mut fake = one_gib_hhdm();
        fake.write(PDPT, 1, (1 << 30) | PRESENT | WRITABLE | PAGE_SIZE | (1 << 12));
        assert_eq!(protect(&mut fake, &[0x1000, 0x4000_1000]), Err(AliasRefusal::LargeLeafAttributes));
        assert_eq!(fake.handed, 0);
        // Nor a 2 MiB leaf with a reserved bit.
        let mut fake = one_gib_hhdm();
        protect(&mut fake, &[0x1000]).unwrap();
        let found = walk(&fake, ROOT, HHDM + 0x20_0000).unwrap();
        assert_eq!(found.leaf, Leaf::Huge2M);
        fake.write(found.table, found.index, found.entry | (1 << 20));
        assert_eq!(protect(&mut fake, &[0x20_0000]), Err(AliasRefusal::LargeLeafAttributes));
    }

    #[test]
    fn an_alias_outside_the_upper_half_or_the_address_width_is_refused() {
        let mut fake = one_gib_hhdm();
        assert_eq!(protect(&mut fake, &[1 << 52]), Err(AliasRefusal::BadFrame));
        // An HHDM in the lower half is not the kernel's: refused before any walk.
        let mut frames = Frames(&mut fake.next.clone(), &mut 0, 4);
        assert_eq!(write_protect(&mut fake, &mut frames, ROOT, 0, &[0x1000]), Err(AliasRefusal::BadFrame));
        assert_eq!(write_protect(&mut fake, &mut frames, ROOT, u64::MAX & !0xfff, &[0x1000]), Err(AliasRefusal::BadFrame));
    }

    #[test]
    fn an_entry_without_its_present_bit_is_never_followed() {
        // Each level in turn keeps its address and flags but loses PRESENT;
        // a walk that followed it anyway would find a usable leaf below.
        let fresh = || {
            let mut fake = one_gib_hhdm();
            protect(&mut fake, &[0x1000]).unwrap();
            fake
        };
        let virt = HHDM + 0x2000;
        let pd = fake_table(&fresh(), virt, 2);
        let pt = fake_table(&fresh(), virt, 1);
        for (table, index) in [(ROOT, index(virt, 3)), (PDPT, index(virt, 2)), (pd, index(virt, 1)), (pt, index(virt, 0))] {
            let mut fake = fresh();
            let entry = fake.read(table, index);
            assert_ne!(entry & PRESENT, 0);
            fake.write(table, index, entry & !PRESENT);
            assert_eq!(protect(&mut fake, &[0x2000]), Err(AliasRefusal::NotMapped), "table {table:#x}");
        }
        // A non-present 1 GiB leaf is not mapped either.
        let mut fake = one_gib_hhdm();
        let entry = fake.read(PDPT, 1);
        fake.write(PDPT, 1, entry & !PRESENT);
        assert_eq!(protect(&mut fake, &[0x4000_1000]), Err(AliasRefusal::NotMapped));
        assert_eq!(fake.handed, 0);
    }

    /// The table a walk of `virt` reads at `level` (2 = PD, 1 = PT).
    fn fake_table(fake: &Fake, virt: u64, level: u32) -> u64 {
        let mut table = fake.read(ROOT, index(virt, 3)) & ADDRESS;
        for l in (level..3).rev() {
            table = fake.read(table, index(virt, l)) & ADDRESS;
        }
        table
    }

    #[test]
    fn a_split_keeps_the_user_and_writable_bits_it_found() {
        let mut fake = one_gib_hhdm();
        let entry = fake.read(PDPT, 0);
        fake.write(PDPT, 0, entry | USER);
        protect(&mut fake, &[0x1000]).unwrap();
        assert_ne!(fake.read(PDPT, 0) & USER, 0, "the new PD link keeps USER");
        let found = walk(&fake, ROOT, HHDM + 0x1000).unwrap();
        let pd_entry = fake.read(fake_table(&fake, HHDM + 0x1000, 2), 0);
        assert_ne!(pd_entry & USER, 0, "the new PT link keeps USER");
        assert_ne!(found.entry & USER, 0, "the 4 KiB leaf keeps USER");
        // A read-only large leaf splits into read-only leaves: no neighbour
        // gains a writable bit.
        let mut fake = one_gib_hhdm();
        let entry = fake.read(PDPT, 0);
        fake.write(PDPT, 0, entry & !WRITABLE);
        protect(&mut fake, &[0x1000]).unwrap();
        for neighbour in [0x2000, 0x20_0000] {
            assert_eq!(walk(&fake, ROOT, HHDM + neighbour).unwrap().entry & WRITABLE, 0);
        }
        // A supervisor leaf gains no USER bit anywhere.
        let mut fake = one_gib_hhdm();
        protect(&mut fake, &[0x1000]).unwrap();
        assert_eq!(fake.read(PDPT, 0) & USER, 0);
    }

    /// Hands every read through `change` once a 4 KiB leaf has lost its
    /// writable bit, as if the tables moved under the readback.
    struct Tamper<F: Fn(u64, usize, u64) -> u64> {
        fake: Fake,
        cleared: bool,
        change: F,
    }

    impl<F: Fn(u64, usize, u64) -> u64> TableMemory for Tamper<F> {
        fn read(&self, table: u64, index: usize) -> u64 {
            let value = self.fake.read(table, index);
            if self.cleared { (self.change)(table, index, value) } else { value }
        }
        fn write(&mut self, table: u64, index: usize, value: u64) {
            let old = self.fake.read(table, index);
            if old & (PRESENT | WRITABLE | PAGE_SIZE) == PRESENT | WRITABLE && value == old & !WRITABLE {
                self.cleared = true;
            }
            self.fake.write(table, index, value);
        }
    }

    fn tampered(change: impl Fn(u64, usize, u64) -> u64) -> Result<AliasReport, AliasRefusal> {
        let mut tamper = Tamper { fake: one_gib_hhdm(), cleared: false, change };
        let (mut next, mut handed) = (0x20_0000, 0);
        write_protect(&mut tamper, &mut Frames(&mut next, &mut handed, 4), ROOT, HHDM, &[0x1000])
    }

    #[test]
    fn a_readback_that_is_not_the_read_only_4k_alias_is_refused() {
        // Frames from 0x20_1000: the PD, then the PT; the alias is PT[1].
        assert_eq!(tampered(|_, _, v| v), Ok(AliasReport { read_only: 1, split_1g: 1, split_2m: 1 }));
        // The PDPT entry is back to a read-only 1 GiB leaf for the same frame.
        assert_eq!(tampered(|t, i, v| if t == PDPT && i == 0 { PRESENT | PAGE_SIZE } else { v }), Err(AliasRefusal::Readback));
        // The leaf is read-only but maps the next frame.
        assert_eq!(tampered(|t, i, v| if t == 0x20_2000 && i == 1 { v + PAGE } else { v }), Err(AliasRefusal::Readback));
        // The leaf is gone.
        assert_eq!(tampered(|t, i, v| if t == 0x20_2000 && i == 1 { 0 } else { v }), Err(AliasRefusal::Readback));
    }

    #[test]
    fn without_a_table_frame_no_alias_becomes_read_only() {
        let mut fake = one_gib_hhdm();
        fake.limit = 1;
        assert_eq!(protect(&mut fake, &[0x1000, 0x4000_1000]), Err(AliasRefusal::NoFrame));
        assert_eq!(translate(&fake, HHDM + 0x1000), Some((0x1000, true)));
        assert_eq!(translate(&fake, HHDM + 0x4000_1000), Some((0x4000_1000, true)));
        // A misaligned frame from the source is refused the same way.
        struct Odd;
        impl TableFrames for Odd {
            fn table(&mut self) -> Option<u64> {
                Some(0x30_0800)
            }
        }
        let mut fake = one_gib_hhdm();
        assert_eq!(write_protect(&mut fake, &mut Odd, ROOT, HHDM, &[0x1000]), Err(AliasRefusal::NoFrame));
        assert_eq!(translate(&fake, HHDM + 0x1000), Some((0x1000, true)));
        struct Wide;
        impl TableFrames for Wide {
            fn table(&mut self) -> Option<u64> {
                Some(1 << 52)
            }
        }
        let mut fake = one_gib_hhdm();
        assert_eq!(write_protect(&mut fake, &mut Wide, ROOT, HHDM, &[0x1000]), Err(AliasRefusal::NoFrame));
        assert_eq!(translate(&fake, HHDM + 0x1000), Some((0x1000, true)));
    }

    #[test]
    fn a_change_that_does_not_read_back_is_refused() {
        /// Drops every write that would clear the writable bit of a 4 KiB leaf.
        struct Stuck(Fake);
        impl TableMemory for Stuck {
            fn read(&self, table: u64, index: usize) -> u64 {
                self.0.read(table, index)
            }
            fn write(&mut self, table: u64, index: usize, value: u64) {
                let old = self.0.read(table, index);
                if old & (PRESENT | WRITABLE) == PRESENT | WRITABLE && value == old & !WRITABLE {
                    return;
                }
                self.0.write(table, index, value);
            }
        }
        let mut stuck = Stuck(one_gib_hhdm());
        let (mut next, mut handed) = (0x20_0000, 0);
        let result = write_protect(&mut stuck, &mut Frames(&mut next, &mut handed, 4), ROOT, HHDM, &[0x1000]);
        assert_eq!(result, Err(AliasRefusal::Readback));
    }
}
