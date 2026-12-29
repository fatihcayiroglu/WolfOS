//! Makes the HHDM aliases of the static kernel stacks read-only on the
//! live page tables (ADR-0198), using `hhdm_alias`.
//!
//! The stacks are the BSP stack (ADR-0145), the BSP's #DF IST stack
//! (ADR-0180) and every AP slot's kernel and #DF IST stack (ADR-0138).
//! All live in kernel BSS for the whole boot and are never freed, so
//! their aliases never need to become writable again. Each stack is
//! reached through its kernel-image address; its HHDM alias is only a
//! second, unneeded path to the same frames.

use x86_64::registers::control::{Cr0, Cr0Flags, Cr3};
use x86_64::structures::paging::{OffsetPageTable, PageTable, Translate};
use x86_64::VirtAddr;

use crate::hhdm_alias::{self, AliasRefusal, AliasReport, TableFrames, TableMemory, PAGE};

/// The live tables, read and written through the HHDM.
struct LiveTables {
    hhdm: u64,
}

impl TableMemory for LiveTables {
    fn read(&self, table: u64, index: usize) -> u64 {
        let entry = (self.hhdm + table) as *const u64;
        // SAFETY: `table` is a page-table frame reached from CR3 or handed
        // out by the PMM, mapped by the HHDM; `index` < 512.
        unsafe { core::ptr::read_volatile(entry.add(index)) }
    }

    fn write(&mut self, table: u64, index: usize, value: u64) {
        let entry = (self.hhdm + table) as *mut u64;
        // SAFETY: as for `read`; the caller is the only CPU using these tables.
        unsafe { core::ptr::write_volatile(entry.add(index), value) }
    }
}

struct PmmTables;

impl TableFrames for PmmTables {
    fn table(&mut self) -> Option<u64> {
        crate::pmm::allocate_frame()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StackAliasReport {
    /// Stacks whose every page's alias is now read-only.
    pub stacks: usize,
    pub totals: AliasReport,
    pub cr0_wp: bool,
    pub first_refusal: Option<StackAliasRefusal>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackAliasRefusal {
    /// CR0.WP is clear: a read-only leaf would not stop a kernel write.
    WriteProtectOff,
    /// A stack page has no kernel-image translation.
    StackNotMapped,
    Alias(AliasRefusal),
}

pub fn refusal_name(refusal: Option<StackAliasRefusal>) -> &'static str {
    match refusal {
        None => "none",
        Some(StackAliasRefusal::WriteProtectOff) => "write_protect_off",
        Some(StackAliasRefusal::StackNotMapped) => "stack_not_mapped",
        Some(StackAliasRefusal::Alias(AliasRefusal::BadFrame)) => "bad_frame",
        Some(StackAliasRefusal::Alias(AliasRefusal::NotMapped)) => "alias_not_mapped",
        Some(StackAliasRefusal::Alias(AliasRefusal::AliasMismatch)) => "alias_mismatch",
        Some(StackAliasRefusal::Alias(AliasRefusal::LargeLeafAttributes)) => "large_leaf_attributes",
        Some(StackAliasRefusal::Alias(AliasRefusal::NoFrame)) => "no_frame",
        Some(StackAliasRefusal::Alias(AliasRefusal::Readback)) => "readback",
    }
}

const MAX_STACK_PAGES: usize = 64;

/// The protected desktop's session has a stack of its own (ADR-0489).
#[cfg(protected_desktop)]
fn session_stack() -> Option<Option<(usize, usize)>> {
    Some(Some(crate::bsp_stack::session_range()))
}
#[cfg(not(protected_desktop))]
fn session_stack() -> Option<Option<(usize, usize)>> {
    None
}

/// BSP only, IF=0, after the PMM is up and before any AP is started, so
/// no other CPU walks or caches the entries this changes.
///
/// # Safety
/// The caller is the only CPU running, and holds no other live mapper.
pub unsafe fn protect(hhdm: u64) -> StackAliasReport {
    let mut report = StackAliasReport { cr0_wp: Cr0::read().contains(Cr0Flags::WRITE_PROTECT), ..Default::default() };
    if !report.cr0_wp {
        report.first_refusal = Some(StackAliasRefusal::WriteProtectOff);
        return report;
    }
    let (root, _) = Cr3::read();
    let root = root.start_address().as_u64();
    let mut stacks = core::iter::once(Some(crate::bsp_stack::stack_range()))
        .chain(session_stack())
        .chain(core::iter::once(crate::interrupts::ist_stack_range(None)))
        .chain((0..crate::smp::MAX_BOOT_CPUS).map(crate::ap_stack::stack_range))
        .chain((0..crate::smp::MAX_BOOT_CPUS).map(|index| crate::interrupts::ist_stack_range(Some(index))));
    let result = stacks.try_for_each(|range| {
        let (bottom, size) = range.ok_or(StackAliasRefusal::StackNotMapped)?;
        // SAFETY: forwarded caller contract.
        let one = unsafe { protect_stack(root, hhdm, bottom, size) }?;
        report.stacks += 1;
        report.totals.read_only += one.read_only;
        report.totals.split_1g += one.split_1g;
        report.totals.split_2m += one.split_2m;
        Ok(())
    });
    report.first_refusal = result.err();
    report
}

/// # Safety
/// As for [`protect`].
unsafe fn protect_stack(root: u64, hhdm: u64, bottom: usize, size: usize) -> Result<AliasReport, StackAliasRefusal> {
    let pages = size / PAGE as usize;
    if bottom % PAGE as usize != 0 || size % PAGE as usize != 0 || pages == 0 || pages > MAX_STACK_PAGES {
        return Err(StackAliasRefusal::StackNotMapped);
    }
    let root_virtual = VirtAddr::try_new(hhdm + root).map_err(|_| StackAliasRefusal::StackNotMapped)?;
    // SAFETY: the HHDM maps the active PML4; this mapper only translates.
    let mapper = unsafe { OffsetPageTable::new(&mut *root_virtual.as_mut_ptr::<PageTable>(), VirtAddr::new(hhdm)) };
    let mut frames = [0_u64; MAX_STACK_PAGES];
    for (page, frame) in frames.iter_mut().take(pages).enumerate() {
        let virt = VirtAddr::try_new((bottom + page * PAGE as usize) as u64).map_err(|_| StackAliasRefusal::StackNotMapped)?;
        *frame = mapper.translate_addr(virt).ok_or(StackAliasRefusal::StackNotMapped)?.as_u64();
    }
    let report = hhdm_alias::write_protect(&mut LiveTables { hhdm }, &mut PmmTables, root, hhdm, &frames[..pages])
        .map_err(StackAliasRefusal::Alias);
    // Flush every alias this call may have changed, whether or not it
    // finished: INVLPG drops the TLB entry of whatever page size covers the
    // address and the paging-structure caches; the CR3 reload drops the rest.
    for &frame in &frames[..pages] {
        x86_64::instructions::tlb::flush(VirtAddr::new(hhdm + frame));
    }
    x86_64::instructions::tlb::flush_all();
    report
}
