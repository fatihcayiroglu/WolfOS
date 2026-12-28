//! Byte-derived, bounded one/two-PT mapping recipe shared by Ring3 launches.
//!
//! A recipe borrows no hardware or memory, owns no frames and cannot free
//! them. The caller authenticates PMM ownership, destination HHDM pointers,
//! payload bytes and kernel grafts separately before publishing a CR3.

use crate::{
    elf64_page_image::{materialize_pages, Backings, MaterializeError, PageBacking, PageContents, PAGE_SIZE},
    elf64_preflight::{PAGE_BYTES, USER_END},
    user_elf_launch_layout::{
        BudgetedLaunch, LaunchError, MAX_BOUNDED_LOAD_PAGES, MAX_LEAVES, TWO_PT_TABLE_FRAMES,
        plan_bounded_with_budget,
    },
};

pub const ENTRIES: usize = 512;
const MAX_FRAMES: usize = TWO_PT_TABLE_FRAMES + MAX_LEAVES;
/// How many LOAD pages a staging report tells of: the first ones. Every byte
/// of every page is audited against the image afterwards.
pub const REPORTED: usize = 8;
pub type StagingReport = [Option<PageContents>; REPORTED];
const P: u64 = 1;
const W: u64 = 2;
const U: u64 = 4;
const NX: u64 = 1 << 63;
const SLOT_SIZE: u64 = 1 << 39;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MappingError {
    Image(LaunchError),
    InvalidUserSlot,
    AddressRange,
    FrameCount,
    InvalidFrame,
    AliasedFrame,
    TableCount,
    DirtyTable,
    MismatchedTable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageError {
    Image(LaunchError),
    ChangedImageLayout,
    BackingCount,
    BackingFrameMismatch { index: usize },
    DirtyOwnedPage { index: usize },
    MissingSource,
    Materialize(MaterializeError),
}

/// A caller-owned HHDM page accompanied by its claimed PMM frame number.
/// The caller must separately authenticate pointer-to-physical provenance.
pub struct OwnedLeafPage<'a> {
    pub physical_frame: u64,
    pub bytes: &'a mut [u8; PAGE_SIZE],
}

impl PageBacking for OwnedLeafPage<'_> {
    fn page_bytes_mut(&mut self) -> &mut [u8; PAGE_SIZE] { &mut *self.bytes }
}

/// LOAD pages with the frame each claims to be, found by their place.
pub trait LeafPages: Backings {
    fn frame(&self, at: usize) -> u64;
}

impl LeafPages for [OwnedLeafPage<'_>] {
    fn frame(&self, at: usize) -> u64 { self[at].physical_frame }
}

/// Actual distinct caller-owned table buffers, rather than a fictitious
/// fifth table borrowed from a data page in a six/seven-frame launch.
pub struct TableBuffers<'a> {
    pub pml4: &'a mut [u64; ENTRIES],
    pub pdpt: &'a mut [u64; ENTRIES],
    pub pd: &'a mut [u64; ENTRIES],
    pub pt0: &'a mut [u64; ENTRIES],
    pub pt1: Option<&'a mut [u64; ENTRIES]>,
}

/// Immutable metadata, not an address-space owner or execution authorization.
/// Private fields prevent callers from changing the ELF-derived leaf recipe.
/// It borrows the lease, so the frames cannot change under it.
pub struct ElfPageTables<'f> {
    launch: BudgetedLaunch,
    slot: usize,
    base: u64,
    regions: [u64; 2],
    region_count: usize,
    frames: &'f [u64],
}

impl<'f> ElfPageTables<'f> {
    /// Reparse the immutable ELF and bind its ordered leaves to an exact
    /// physical lease. No caller-chosen VA, flags, table count or padding is
    /// trusted. All unsupported input is rejected before table access.
    pub fn bind(image: &[u8], slot: usize, frames: &'f [u64]) -> Result<Self, MappingError> {
        if !(1..256).contains(&slot) {
            return Err(MappingError::InvalidUserSlot);
        }
        let launch = plan_bounded_with_budget(image).map_err(MappingError::Image)?;
        let stack_end = launch
            .layout
            .stack_page
            .checked_add(PAGE_BYTES)
            .ok_or(MappingError::AddressRange)?;
        let base = (slot as u64) << 39;
        // This bounded placement contract supports source slot zero only.
        // The eventual user RSP must also be canonical, not USER_END itself.
        if stack_end > SLOT_SIZE
            || launch.layout.image.entry >= SLOT_SIZE
            || base
                .checked_add(stack_end)
                .is_none_or(|top| top >= USER_END)
        {
            return Err(MappingError::AddressRange);
        }
        if frames.len() != launch.frames.total_frames || frames.len() > MAX_FRAMES {
            return Err(MappingError::FrameCount);
        }
        for (i, frame) in frames.iter().copied().enumerate() {
            if frame == 0 || frame >= 1 << 52 || frame & (PAGE_BYTES - 1) != 0 {
                return Err(MappingError::InvalidFrame);
            }
            if frames[..i].contains(&frame) {
                return Err(MappingError::AliasedFrame);
            }
        }
        Ok(Self::bound(launch, slot, frames))
    }

    /// The recipe again, of a launch, a slot and a lease `bind` accepted.
    pub(crate) fn bound(launch: BudgetedLaunch, slot: usize, frames: &'f [u64]) -> Self {
        let mut regions = [0; 2];
        let mut region_count = 0;
        for leaf in launch.layout.leaves() {
            let region = leaf.virtual_address >> 21;
            if !regions[..region_count].contains(&region) {
                regions[region_count] = region;
                region_count += 1;
            }
        }
        Self { launch, slot, base: (slot as u64) << 39, regions, region_count, frames }
    }

    pub fn launch(&self) -> &BudgetedLaunch {
        &self.launch
    }
    pub fn entry(&self) -> u64 {
        self.base + self.launch.layout.image.entry
    }
    pub fn stack_page(&self) -> u64 {
        self.base + self.launch.layout.stack_page
    }

    /// Stage only validated PT_LOAD leaves into already-owned, zeroed PMM
    /// buffers from this exact page-table recipe. The stack is an independent
    /// zero-filled leaf, never taken from the ELF. All frame identities,
    /// destination cleanliness and source ranges are checked before any
    /// backing byte changes. No table entry, ownership or CR3 is mutated.
    ///
    /// The trusted caller must keep the ELF bytes stable from bind through
    /// staging and perform final HHDM, page-byte and table admission audits.
    pub fn stage_load_and_stack(
        &self,
        image: &[u8],
        loads: &mut (impl LeafPages + ?Sized),
        stack: &mut OwnedLeafPage<'_>,
    ) -> Result<StagingReport, StageError> {
        let again = plan_bounded_with_budget(image).map_err(StageError::Image)?;
        if again != self.launch {
            return Err(StageError::ChangedImageLayout);
        }
        let count = self.launch.layout.load_pages();
        if count == 0 || count > MAX_BOUNDED_LOAD_PAGES || loads.count() != count {
            return Err(StageError::BackingCount);
        }
        let tables = self.launch.frames.table_frames;
        for i in 0..count {
            if loads.frame(i) != self.frames[tables + i] {
                return Err(StageError::BackingFrameMismatch { index: i });
            }
        }
        if stack.physical_frame != self.frames[tables + count] {
            return Err(StageError::BackingFrameMismatch { index: count });
        }
        for i in 0..count {
            if loads.page_mut(i).iter().any(|byte| *byte != 0) {
                return Err(StageError::DirtyOwnedPage { index: i });
            }
        }
        if stack.bytes.iter().any(|byte| *byte != 0) {
            return Err(StageError::DirtyOwnedPage { index: count });
        }
        if (0..count).any(|at| self.launch.layout.load(at).is_none()) {
            return Err(StageError::MissingSource);
        }
        let mut report = [None; REPORTED];
        materialize_pages(image, count, |at| self.launch.layout.load(at), loads, |at, contents| {
            if let Some(place) = report.get_mut(at) {
                *place = Some(contents);
            }
        })
        .map_err(StageError::Materialize)?;
        Ok(report)
    }

    fn check_buffers(&self, tables: &TableBuffers<'_>) -> Result<(), MappingError> {
        if tables.pt1.is_some() != (self.region_count == 2) {
            return Err(MappingError::TableCount);
        }
        Ok(())
    }

    /// Compute every expected entry independently of the destination tables.
    /// Parent NX stays clear for RX leaves; W is allowed at ancestors because
    /// the independently mapped RW/NX stack always requires it.
    fn expected(&self, level: usize, index: usize) -> u64 {
        let parent = P | W | U;
        match level {
            0 => {
                if index == self.slot {
                    self.frames[1] | parent
                } else {
                    0
                }
            }
            1 => {
                let first = self.launch.layout.leaf(0).expect("validated nonempty layout");
                if index == ((first.virtual_address >> 30) & 511) as usize {
                    self.frames[2] | parent
                } else {
                    0
                }
            }
            2 => self.regions[..self.region_count]
                .iter()
                .position(|region| (region & 511) as usize == index)
                .map_or(0, |pt| self.frames[3 + pt] | parent),
            _ => {
                let pt = level - 3;
                (pt < self.region_count)
                    .then(|| self.launch.layout.leaf_at(self.regions[pt] << 21 | (index as u64) << 12))
                    .flatten()
                    .map_or(0, |(i, leaf)| {
                        self.frames[self.launch.frames.table_frames + i]
                            | P
                            | U
                            | if leaf.writable { W } else { 0 }
                            | if leaf.executable { 0 } else { NX }
                    })
            }
        }
    }

    /// Fill disconnected tables only after checking the entire destination
    /// bank. A missing, extra or dirty table leaves every byte unchanged.
    pub fn populate(&self, tables: &mut TableBuffers<'_>) -> Result<(), MappingError> {
        self.check_buffers(tables)?;
        if tables
            .pml4
            .iter()
            .chain(tables.pdpt.iter())
            .chain(tables.pd.iter())
            .chain(tables.pt0.iter())
            .any(|entry| *entry != 0)
            || tables
                .pt1
                .as_ref()
                .is_some_and(|pt| pt.iter().any(|entry| *entry != 0))
        {
            return Err(MappingError::DirtyTable);
        }
        for i in 0..ENTRIES {
            tables.pml4[i] = self.expected(0, i);
            tables.pdpt[i] = self.expected(1, i);
            tables.pd[i] = self.expected(2, i);
            tables.pt0[i] = self.expected(3, i);
            if let Some(pt) = tables.pt1.as_deref_mut() {
                pt[i] = self.expected(4, i);
            }
        }
        Ok(())
    }

    /// Inspect every entry, including all unmapped gaps and supervisor slots,
    /// BEFORE a separate trusted high-half graft or hardware CR3 activation.
    pub fn audit(&self, tables: &TableBuffers<'_>) -> Result<(), MappingError> {
        self.check_buffers(tables)?;
        for i in 0..ENTRIES {
            if tables.pml4[i] != self.expected(0, i)
                || tables.pdpt[i] != self.expected(1, i)
                || tables.pd[i] != self.expected(2, i)
                || tables.pt0[i] != self.expected(3, i)
                || tables
                    .pt1
                    .as_ref()
                    .is_some_and(|pt| pt[i] != self.expected(4, i))
            {
                return Err(MappingError::MismatchedTable);
            }
        }
        Ok(())
    }
}
