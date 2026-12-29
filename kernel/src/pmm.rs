//! WolfOS P1 scalable bootstrap frame allocator.
//! Bitmap memory is reserved from Limine MEMMAP_USABLE RAM, accessed via HHDM.
//! There is no fixed 64-GiB RAM cap or 2-MiB static bitmap.
//! Metadata is backed by usable RAM, NOT by unbounded kernel BSS.
//!
//! IMPORTANT LIMITS: up to 256 usable regions in the bootstrap directory,
//! no memory hot-plug or NUMA awareness yet. Maskable same-CPU IRQ
//! reentry is excluded while locked, but NMI and synchronous recursive
//! allocator calls remain unsupported.
//! Pointers require Limine's HHDM mapping to remain installed.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};
use limine::memmap::{Entry, MEMMAP_USABLE};

#[cfg(any(test, wolfos_desktop))]
use crate::pmm_bitmap_scan::first_clear_run;
use crate::pmm_bitmap_scan::{first_clear_bit, audit_bitmap, AuditError, BitmapAudit};
use crate::pmm_layout::{
    bitmap_bytes_for_frames, metadata_pages_for_frames, physical_address,
    plan_memory_map, MemoryMapError, MemoryRegion as Region, MemoryRegionInput,
    MAX_REGIONS, PAGE_SIZE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitError {
    AlreadyInitialized,
    TooManyRegions,
    CapacityExceeded,
    InvalidMemoryMap,
    OverlappingRegions,
    NoUsableMemory,
    NoContiguousMetadataRegion,
    InvalidHhdm,
}

impl From<MemoryMapError> for InitError {
    fn from(error: MemoryMapError) -> Self {
        match error {
            MemoryMapError::TooManyRegions => Self::TooManyRegions,
            MemoryMapError::CapacityExceeded => Self::CapacityExceeded,
            MemoryMapError::InvalidMemoryMap => Self::InvalidMemoryMap,
            MemoryMapError::OverlappingRegions => Self::OverlappingRegions,
            MemoryMapError::NoUsableMemory => Self::NoUsableMemory,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, wolfos_desktop, feature = "smoke-exit"))]
pub enum FreeError {
    NotInitialized,
    NotAligned,
    NotManaged,
    DoubleFree,
    MetadataReserved,
}

#[derive(Clone, Copy)]
pub struct Statistics {
    pub usable_regions: usize,
    pub total_frames: usize,
    pub metadata_frames: usize,
    pub allocated_frames: usize,
    pub bitmap_bytes: usize,
}

impl Statistics {
    pub fn free_frames(self) -> usize {
        self.total_frames - self.metadata_frames - self.allocated_frames
    }
}

struct FrameState {
    regions: [Region; MAX_REGIONS],
    count: usize,
    total: usize,
    used: usize,
    next: usize,
    bitmap_addr: usize,
    bitmap_bytes: usize,
    metadata_phys: u64,
    metadata_frames: usize,
    metadata_first_bit: usize,
    hhdm_offset: u64,
    initialized: bool,
}

impl FrameState {
    const fn empty() -> Self {
        Self {
            regions: [Region::EMPTY; MAX_REGIONS],
            count: 0,
            total: 0,
            used: 0,
            next: 0,
            bitmap_addr: 0,
            bitmap_bytes: 0,
            metadata_phys: 0,
            metadata_frames: 0,
            metadata_first_bit: 0,
            hhdm_offset: 0,
            initialized: false,
        }
    }

    fn stats(&self) -> Statistics {
        Statistics {
            usable_regions: self.count,
            total_frames: self.total,
            metadata_frames: self.metadata_frames,
            allocated_frames: self.used,
            bitmap_bytes: self.bitmap_bytes,
        }
    }

    #[cfg(any(test, wolfos_desktop, feature = "smoke-exit"))]
    fn is_metadata_bit(&self, index: usize) -> bool {
        index >= self.metadata_first_bit
            && index - self.metadata_first_bit < self.metadata_frames
    }

    #[cfg(any(test, wolfos_desktop, feature = "smoke-exit"))]
    fn is_used(&self, index: usize) -> bool {
        debug_assert!(self.initialized && index < self.total);
        let index_byte = index / 8;
        debug_assert!(index_byte < self.bitmap_bytes);
        // SAFETY: bitmap_addr points to reserved HHDM-mapped usable RAM,
        // its size covers every frame bit, and the allocator lock is held.
        let value = unsafe { (self.bitmap_addr as *const u8).add(index_byte).read() };
        (value & (1 << (index % 8))) != 0
    }

    fn mark(&mut self, index: usize, used: bool) {
        debug_assert!(self.initialized && index < self.total);
        let index_byte = index / 8;
        debug_assert!(index_byte < self.bitmap_bytes);
        // SAFETY: validated, exclusive, HHDM-mapped metadata allocation.
        unsafe {
            let ptr = (self.bitmap_addr as *mut u8).add(index_byte);
            let mut value = ptr.read();
            let mask = 1_u8 << (index % 8);
            if used { value |= mask; } else { value &= !mask; }
            ptr.write(value);
        }
    }

    fn physical_address(&self, index: usize) -> Option<u64> {
        physical_address(&self.regions[..self.count], index)
    }

    fn allocate(&mut self) -> Option<u64> {
        if !self.initialized || self.used + self.metadata_frames == self.total {
            return None;
        }
        let pivot = self.next;
        for (begin, end) in [(pivot, self.total), (0, pivot)] {
            // SAFETY: init reserved an HHDM-backed bitmap of exactly this
            // length. The allocator lock excludes all other PMM mutations.
            // This temporary shared slice ends before mark() writes the bit.
            let free = {
                let bitmap = unsafe {
                    core::slice::from_raw_parts(
                        self.bitmap_addr as *const u8, self.bitmap_bytes,
                    )
                };
                first_clear_bit(bitmap, begin, end)
            };
            if let Some(index) = free {
                let addr = self.physical_address(index)?;
                self.mark(index, true);
                self.used += 1;
                self.next = (index + 1) % self.total;
                return Some(addr);
            }
        }
        None
    }

    /// `count` free frames in a row, one region's: the first one's address.
    #[cfg(any(test, wolfos_desktop))]
    fn allocate_run(&mut self, count: usize) -> Option<u64> {
        if !self.initialized || count == 0 {
            return None;
        }
        let first = {
            // SAFETY: as in `allocate`; the slice ends before `mark`.
            let bitmap = unsafe { core::slice::from_raw_parts(self.bitmap_addr as *const u8, self.bitmap_bytes) };
            self.regions[..self.count].iter()
                .find_map(|r| first_clear_run(bitmap, r.first_bit, r.first_bit + r.pages, count))?
        };
        let addr = self.physical_address(first)?;
        (first..first + count).for_each(|index| self.mark(index, true));
        self.used += count;
        Some(addr)
    }

    /// Bit index of a managed frame, or `None` if `addr` is unaligned
    /// or outside every managed region.
    #[cfg(any(test, feature = "qemu-iommu-smoke", protected_desktop))]
    fn frame_index(&self, addr: u64) -> Option<usize> {
        if addr % PAGE_SIZE as u64 != 0 { return None; }
        self.regions[..self.count].iter().find_map(|r| {
            let offset = addr.checked_sub(r.start)?;
            let page = offset / PAGE_SIZE as u64;
            (page < r.pages as u64).then(|| r.first_bit + page as usize)
        })
    }

    /// Whether a managed frame is in use, the allocator's own included.
    #[cfg(any(test, protected_desktop))]
    fn in_use(&self, addr: u64) -> Option<bool> {
        self.frame_index(addr).map(|index| self.is_used(index))
    }

    /// Hand out this very frame, if it is free.
    #[cfg(any(test, protected_desktop))]
    fn take(&mut self, addr: u64) -> bool {
        let Some(index) = self.frame_index(addr).filter(|&index| !self.is_used(index)) else { return false };
        self.mark(index, true);
        self.used += 1;
        true
    }

    /// ADR-0169: the object at `virtual_address` is the frame at
    /// `physical` (it sits at exactly this allocator's HHDM offset
    /// plus `physical`) and the frame is managed, not metadata, and
    /// currently allocated.
    #[cfg(any(test, feature = "qemu-iommu-smoke"))]
    fn backs(&self, virtual_address: u64, physical: u64) -> bool {
        if !self.initialized
            || self.hhdm_offset.checked_add(physical) != Some(virtual_address)
        {
            return false;
        }
        self.frame_index(physical)
            .is_some_and(|index| !self.is_metadata_bit(index) && self.is_used(index))
    }

    #[cfg(any(test, wolfos_desktop, feature = "smoke-exit"))]
    fn free(&mut self, addr: u64) -> Result<(), FreeError> {
        if !self.initialized { return Err(FreeError::NotInitialized); }
        if addr % PAGE_SIZE as u64 != 0 { return Err(FreeError::NotAligned); }
        for r in self.regions[..self.count].iter() {
            if addr < r.start { continue; }
            let offset = addr - r.start;
            if offset / PAGE_SIZE as u64 >= r.pages as u64 { continue; }
            let index = r.first_bit + (offset / PAGE_SIZE as u64) as usize;
            if self.is_metadata_bit(index) { return Err(FreeError::MetadataReserved); }
            if !self.is_used(index) { return Err(FreeError::DoubleFree); }
            self.mark(index, false);
            self.used -= 1;
            self.next = self.next.min(index);
            return Ok(());
        }
        Err(FreeError::NotManaged)
    }
}

/// Bootstrap exclusive lock. Local maskable IRQs must be disabled before
/// acquisition, otherwise an interrupt on the holder CPU can deadlock while
/// spinning for the same lock. NMI and synchronous recursion are unsupported.
struct LockedState {
    held: AtomicBool,
    inner: UnsafeCell<FrameState>,
}

// SAFETY: all access uses the exclusive lock. IRQ reentry is prohibited.
unsafe impl Sync for LockedState {}

impl LockedState {
    const fn new() -> Self {
        Self { held: AtomicBool::new(false), inner: UnsafeCell::new(FrameState::empty()) }
    }

    fn with<R>(&self, operation: impl FnOnce(&mut FrameState) -> R) -> R {
        // Save IF and mask local interrupts *before* taking the lock. The
        // release guard drops before without_interrupts restores the caller's
        // original IF state. Another CPU may still contend normally.
        x86_64::instructions::interrupts::without_interrupts(|| {
            while self.held.compare_exchange_weak(
                false, true, Ordering::Acquire, Ordering::Relaxed
            ).is_err() {
                core::hint::spin_loop();
            }
            struct Release<'a>(&'a AtomicBool);
            impl Drop for Release<'_> {
                fn drop(&mut self) { self.0.store(false, Ordering::Release); }
            }
            let _release = Release(&self.held);
            // SAFETY: the lock excludes all other mutable accesses to FrameState.
            operation(unsafe { &mut *self.inner.get() })
        })
    }
}

static FRAMES: LockedState = LockedState::new();

/// Initialize from Limine's usable RAM ranges and its higher-half direct map.
/// Bitmap backing pages are taken from a single usable region and reserved.
/// The initial memory map must not overlap the kernel, bootloader or modules.
pub fn initialize(entries: &[&Entry], hhdm_offset: u64) -> Result<(), InitError> {
    FRAMES.with(|state| {
        if state.initialized { return Err(InitError::AlreadyInitialized); }
        if hhdm_offset % PAGE_SIZE as u64 != 0 { return Err(InitError::InvalidHhdm); }
        let plan = plan_memory_map::<MAX_REGIONS>(entries.iter().map(|entry| MemoryRegionInput {
            base: entry.base,
            length: entry.length,
            usable: entry.type_ == MEMMAP_USABLE,
        }))?;
        state.regions = [Region::EMPTY; MAX_REGIONS];
        state.count = plan.regions().len();
        state.regions[..state.count].copy_from_slice(plan.regions());
        let total = plan.total_frames();

        let bitmap_bytes = bitmap_bytes_for_frames(total).ok_or(InitError::CapacityExceeded)?;
        let metadata_frames = metadata_pages_for_frames(total).ok_or(InitError::CapacityExceeded)?;
        let Some(metadata_region) = state.regions[..state.count].iter()
            .copied().find(|region| region.pages >= metadata_frames)
        else { return Err(InitError::NoContiguousMetadataRegion); };

        let metadata_bytes = u64::try_from(metadata_frames).ok()
            .and_then(|n| n.checked_mul(PAGE_SIZE as u64))
            .ok_or(InitError::InvalidMemoryMap)?;
        let metadata_end = metadata_region.start.checked_add(metadata_bytes)
            .ok_or(InitError::InvalidMemoryMap)?;
        let last_bit = metadata_region.first_bit.checked_add(metadata_frames - 1)
            .ok_or(InitError::InvalidMemoryMap)?;
        // Prove both selected frame indices resolve to the actual physical
        // backing range, not a neighbouring or discontiguous region.
        if plan.physical_address(metadata_region.first_bit) != Some(metadata_region.start)
            || plan.physical_address(last_bit).and_then(|p| p.checked_add(PAGE_SIZE as u64))
                != Some(metadata_end)
        {
            return Err(InitError::InvalidMemoryMap);
        }
        let virtual_address = hhdm_offset
            .checked_add(metadata_region.start)
            .ok_or(InitError::InvalidHhdm)?;
        let bitmap_addr = usize::try_from(virtual_address)
            .map_err(|_| InitError::InvalidHhdm)?;
        if bitmap_addr == 0 { return Err(InitError::InvalidHhdm); }

        // SAFETY: Limine maps MEMMAP_USABLE physical pages in its HHDM.
        // This is done only after full map validation; metadata resides
        // wholly inside one usable region and stays reserved permanently.
        unsafe {
            core::ptr::write_bytes(bitmap_addr as *mut u8, 0, bitmap_bytes);
        }
        state.total = total;
        state.bitmap_addr = bitmap_addr;
        state.bitmap_bytes = bitmap_bytes;
        state.metadata_phys = metadata_region.start;
        state.metadata_frames = metadata_frames;
        state.metadata_first_bit = metadata_region.first_bit;
        state.hhdm_offset = hhdm_offset;
        state.used = 0;
        state.next = 0;
        state.initialized = true;

        for i in metadata_region.first_bit..(metadata_region.first_bit + metadata_frames) {
            state.mark(i, true);
        }
        Ok(())
    })
}

pub fn allocate_frame() -> Option<u64> {
    FRAMES.with(FrameState::allocate)
}

/// `count` frames that lie together, kept for good: the first one's address.
#[cfg(wolfos_desktop)]
pub fn allocate_run(count: usize) -> Option<u64> {
    FRAMES.with(|state| state.allocate_run(count))
}

#[cfg(any(test, wolfos_desktop, feature = "smoke-exit"))]
pub fn free_frame(addr: u64) -> Result<(), FreeError> {
    FRAMES.with(|state| state.free(addr))
}

/// Whether the frame at `addr` is in use; None if it is not the allocator's.
#[cfg(protected_desktop)]
pub fn in_use(addr: u64) -> Option<bool> {
    FRAMES.with(|state| state.in_use(addr))
}

/// Hand out the frame at `addr`. False if it is in use or not the allocator's.
#[cfg(protected_desktop)]
pub fn take(addr: u64) -> bool {
    FRAMES.with(|state| state.take(addr))
}

/// The allocator as the authority on which frame backs an IOMMU table
/// page object (ADR-0169): see [`FrameState::backs`].
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
pub struct KernelFrames;

#[cfg(any(test, feature = "qemu-iommu-smoke"))]
impl crate::iommu_backend::TableFrameOracle for KernelFrames {
    fn backs(&self, virtual_address: u64, physical: u64) -> bool {
        FRAMES.with(|state| state.backs(virtual_address, physical))
    }
}

// SAFETY: each page is a fresh frame the allocator just marked used,
// reached at the HHDM offset Limine mapped all usable RAM at, so it is
// valid, page-aligned and touched by nobody else until `free_frame`
// takes it back; `free_frame` refuses unmanaged and already-free frames.
#[cfg(any(test, feature = "qemu-iommu-smoke", vtd_driver_proof))]
unsafe impl crate::iommu_backend::TablePageSource for KernelFrames {
    fn allocate(
        &mut self,
    ) -> Option<(core::ptr::NonNull<crate::iommu_backend::IommuTablePage>, u64)> {
        let (physical, hhdm) = FRAMES.with(|state| {
            let physical = state.allocate()?;
            Some((physical, state.hhdm_offset))
        })?;
        let page = hhdm
            .checked_add(physical)
            .and_then(|address| usize::try_from(address).ok())
            .and_then(|address| core::ptr::NonNull::new(address as *mut _));
        if page.is_none() {
            let _ = free_frame(physical);
        }
        Some((page?, physical))
    }

    fn release(&mut self, physical: u64) -> bool {
        free_frame(physical).is_ok()
    }
}

pub fn statistics() -> Statistics {
    FRAMES.with(|state| state.stats())
}

/// Reconcile the live bootstrap bitmap once, while the lock holds its
/// counters and metadata reservation stable. No allocation or bitmap write.
pub fn audit_boot() -> Result<(Statistics, BitmapAudit), AuditError> {
    FRAMES.with(|state| {
        let metadata_end = state.metadata_first_bit.checked_add(state.metadata_frames)
            .ok_or(AuditError::InvalidLayout)?;
        if !state.initialized || state.count == 0 || state.count > MAX_REGIONS
            || state.total == 0 || state.next >= state.total || state.metadata_frames == 0
            || metadata_end > state.total || state.bitmap_addr == 0
            || bitmap_bytes_for_frames(state.total) != Some(state.bitmap_bytes)
            || metadata_pages_for_frames(state.total) != Some(state.metadata_frames)
            || state.physical_address(state.metadata_first_bit) != Some(state.metadata_phys)
            || state.hhdm_offset.checked_add(state.metadata_phys)
                != Some(state.bitmap_addr as u64)
        {
            return Err(AuditError::InvalidLayout);
        }
        let last_physical = state.metadata_phys.checked_add(
            u64::try_from(state.metadata_frames - 1).ok()
                .and_then(|n| n.checked_mul(PAGE_SIZE as u64))
                .ok_or(AuditError::InvalidLayout)?
        ).ok_or(AuditError::InvalidLayout)?;
        if state.physical_address(metadata_end - 1) != Some(last_physical)
            || state.bitmap_addr.checked_add(state.bitmap_bytes).is_none()
            || state.bitmap_bytes > isize::MAX as usize
        {
            return Err(AuditError::InvalidLayout);
        }
        // SAFETY: initialize reserved this contiguous HHDM-backed bitmap
        // within the validated usable region and the lock excludes all
        // writers. Above checks verify its size and mapping arithmetic.
        let bitmap = unsafe {
            core::slice::from_raw_parts(state.bitmap_addr as *const u8, state.bitmap_bytes)
        };
        let report = audit_bitmap(bitmap, state.total, state.metadata_first_bit,
                                  state.metadata_frames, state.used)?;
        Ok((state.stats(), report))
    })
}

/// Verify bitmap address reservation, unique pages, double-free guards and
/// 10,000 allocation/free cycles inside real QEMU boot.
#[cfg(feature = "smoke-exit")]
pub fn self_test() -> bool {
    let interrupt_state_before = x86_64::instructions::interrupts::are_enabled();
    let before = statistics();
    if before.free_frames() < 128 { return false; }

    let mut frames = [0_u64; 128];
    for i in 0..frames.len() {
        let Some(frame) = allocate_frame() else { return false; };
        if frame % PAGE_SIZE as u64 != 0 || frames[..i].contains(&frame) {
            return false;
        }
        frames[i] = frame;
    }
    if statistics().allocated_frames != before.allocated_frames + 128 { return false; }

    for frame in frames.iter().rev().copied() {
        if free_frame(frame).is_err() { return false; }
    }
    if free_frame(frames[0]) != Err(FreeError::DoubleFree) { return false; }
    if free_frame(frames[0] + 1) != Err(FreeError::NotAligned) { return false; }

    for _ in 0..10_000 {
        let Some(frame) = allocate_frame() else { return false; };
        if free_frame(frame).is_err() { return false; }
    }
    let after = statistics();
    after.allocated_frames == before.allocated_frames
        && after.free_frames() == before.free_frames()
        && x86_64::instructions::interrupts::are_enabled() == interrupt_state_before
}

#[cfg(feature = "pmm-high-memory-smoke")]
pub fn allocate_and_release_frame_above_64_gib() -> Result<Option<u64>, FreeError> {
    const HIGH_MEMORY_START: u64 = 1_u64 << 36;

    FRAMES.with(|state| {
        if !state.initialized {
            return Err(FreeError::NotInitialized);
        }
        let target = state.regions[..state.count].iter().find_map(|region| {
            let offset = if region.start >= HIGH_MEMORY_START {
                0
            } else {
                usize::try_from((HIGH_MEMORY_START - region.start) / PAGE_SIZE as u64).ok()?
            };
            if offset >= region.pages {
                return None;
            }
            region.first_bit.checked_add(offset)
        });
        let Some(target) = target else {
            return Ok(None);
        };

        let previous_next = state.next;
        let previous_used = state.used;
        state.next = target;
        let frame = state.allocate();
        let high_frame = match frame {
            Some(address) => match state.free(address) {
                Ok(()) if address >= HIGH_MEMORY_START => Ok(Some(address)),
                Ok(()) => Ok(None),
                Err(error) => Err(error),
            },
            None => Ok(None),
        };
        state.next = previous_next;
        if state.used != previous_used {
            return Ok(None);
        }
        high_frame
    })
}
