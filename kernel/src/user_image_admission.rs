//! Fail-closed, allocation-free admission of a *disconnected* ELF shadow image.
//!
//! Combines three previously independent proofs: exact ELF-to-PTE binding,
//! every file/BSS byte in each staged backing page, and a zeroed NX stack.
//! The caller must derive each byte slice from the stated PMM frame through
//! its trusted HHDM mapping, hold exclusive ownership, and keep ELF bytes
//! immutable while this audit runs. Rust references alone cannot prove a
//! supplied physical address matches an arbitrary borrowed slice.
//! No CR3 switch, process publication, or CPL3 execution occurs here.

use crate::elf64_page_image::{
    audit_materialized_batch, audit_zeroed_stack, PageAuditError, PAGE_SIZE,
};
use crate::user_vm_layout::ENTRY_COUNT;
use crate::user_vm_multi::UserPage;
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
use crate::user_vm_multi::ElfBindingError;
// Only the shadow-VM proof binds a whole image plan.
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
use crate::elf64_preflight::ImagePlan;
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
use crate::user_vm_multi::{self, TABLE_FRAMES};

/// A one-PT shadow admission failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
pub enum AdmissionError {
    Mapping(ElfBindingError),
    BackingCount,
    BackingMismatch,
    FileBytes(PageAuditError),
    StackBytes(usize),
}

/// A caller-owned, HHDM-derived immutable view of one staged PMM frame.
#[derive(Clone, Copy)]
pub struct BackingPage<'a> {
    pub virtual_address: u64,
    pub physical_frame: u64,
    pub bytes: &'a [u8; PAGE_SIZE],
}

/// Check the complete four-level shadow PTE layout, every ELF-backed page
/// (including full BSS leaves), and the distinct, entirely zeroed user stack.
/// Missing/extra/duplicate/wrong-frame backing entries are rejected even when
/// individual page contents are valid. Never mutates any supplied memory.
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
pub fn audit_staged_image(
    image: &[u8],
    stack_virtual: u64,
    tables: [u64; TABLE_FRAMES],
    mapped: &[UserPage],
    pml4: &[u64; ENTRY_COUNT],
    pdpt: &[u64; ENTRY_COUNT],
    pd: &[u64; ENTRY_COUNT],
    pt: &[u64; ENTRY_COUNT],
    file_backings: &[BackingPage<'_>],
    stack: BackingPage<'_>,
) -> Result<ImagePlan, AdmissionError> {
    let plan = user_vm_multi::audit_elf_bindings(
        image, stack_virtual, pml4, pdpt, pd, pt, tables, mapped,
    ).map_err(AdmissionError::Mapping)?;

    if file_backings.len().checked_add(1) != Some(mapped.len()) {
        return Err(AdmissionError::BackingCount);
    }
    let Some(stack_leaf) = mapped.iter()
        .find(|page| page.virtual_address == stack_virtual)
    else { return Err(AdmissionError::BackingMismatch) };
    if stack.virtual_address != stack_virtual
        || stack.physical_frame != stack_leaf.physical_frame
    {
        return Err(AdmissionError::BackingMismatch);
    }

    for (i, backing) in file_backings.iter().enumerate() {
        if backing.virtual_address == stack_virtual
            || core::ptr::eq(backing.bytes, stack.bytes)
            || file_backings[..i].iter().any(|earlier|
                earlier.virtual_address == backing.virtual_address
                    || core::ptr::eq(earlier.bytes, backing.bytes))
        {
            return Err(AdmissionError::BackingMismatch);
        }
        let Some(leaf) = mapped.iter()
            .find(|page| page.virtual_address == backing.virtual_address)
        else { return Err(AdmissionError::BackingMismatch) };
        if leaf.physical_frame != backing.physical_frame {
            return Err(AdmissionError::BackingMismatch);
        }
        let Some(segment) = plan.segments[..plan.len].iter().flatten()
            .find(|seg| backing.virtual_address >= seg.page_start
                && backing.virtual_address < seg.page_end)
        else { return Err(AdmissionError::BackingMismatch) };

        audit_materialized_batch(
            image, [(segment, backing.virtual_address)], [backing.bytes],
        ).map_err(AdmissionError::FileBytes)?;
    }
    audit_zeroed_stack(stack.bytes).map_err(AdmissionError::StackBytes)?;
    Ok(plan)
}

/// A two-PT admission failure. Unlike the legacy one-PT contract, this
/// independently binds every derived LOAD leaf to its owned data frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TwoPtAdmissionError {
    Mapping(crate::user_vm_two_pt::TwoPtElfError),
    BackingCount,
    BackingMismatch,
    FileBytes(PageAuditError),
    StackBytes(usize),
}

/// Read-only, fail-closed last admission gate for a disconnected two-PT ELF.
///
/// Verifies the full five-table hierarchy and every ELF-derived RX/RW/NX
/// leaf, then demands exactly one distinct immutable backing per LOAD page
/// and a separate zeroed stack. Call hhdm_backings_match on the SAME borrowed
/// frames before accepting any HHDM/PMM provenance claim. After an optional
/// high-half graft the PML4 differs by design; this entire strict check
/// must be rerun on a new ungrafted root, not on a live CR3.
#[cfg(any(test, feature = "user-vm-shadow-smoke"))]
pub fn audit_two_pt_staged_image(
    image: &[u8],
    tables: [u64; crate::user_vm_two_pt::TABLE_FRAMES],
    mapped: &[UserPage],
    pml4: &[u64; ENTRY_COUNT],
    pdpt: &[u64; ENTRY_COUNT],
    pd: &[u64; ENTRY_COUNT],
    pt0: &[u64; ENTRY_COUNT],
    pt1: &[u64; ENTRY_COUNT],
    file_backings: &[BackingPage<'_>],
    stack: BackingPage<'_>,
) -> Result<crate::user_elf_launch_layout::StaticLaunchLayout, TwoPtAdmissionError> {
    let layout = crate::user_vm_two_pt::audit_elf_bindings(
        image, pml4, pdpt, pd, pt0, pt1, tables, mapped,
    ).map_err(TwoPtAdmissionError::Mapping)?;

    if file_backings.len().checked_add(1) != Some(mapped.len()) {
        return Err(TwoPtAdmissionError::BackingCount);
    }
    let Some(stack_leaf) = mapped.iter()
        .find(|page| page.virtual_address == layout.stack_page)
    else { return Err(TwoPtAdmissionError::BackingMismatch) };
    if stack.virtual_address != layout.stack_page
        || stack.physical_frame != stack_leaf.physical_frame
    {
        return Err(TwoPtAdmissionError::BackingMismatch);
    }

    for (i, backing) in file_backings.iter().enumerate() {
        if backing.virtual_address == layout.stack_page
            || core::ptr::eq(backing.bytes, stack.bytes)
            || file_backings[..i].iter().any(|earlier|
                earlier.virtual_address == backing.virtual_address
                    || core::ptr::eq(earlier.bytes, backing.bytes))
        {
            return Err(TwoPtAdmissionError::BackingMismatch);
        }
        let Some(mapped_leaf) = mapped.iter()
            .find(|page| page.virtual_address == backing.virtual_address)
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        if mapped_leaf.physical_frame != backing.physical_frame {
            return Err(TwoPtAdmissionError::BackingMismatch);
        }
        let Some(source_index) = layout.leaves[..layout.len].iter()
            .flatten()
            .find(|leaf| leaf.virtual_address == backing.virtual_address)
            .and_then(|leaf| leaf.source_segment)
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        let Some(segment) = layout.image.segments[usize::from(source_index)]
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        audit_materialized_batch(
            image, [(&segment, backing.virtual_address)], [backing.bytes],
        ).map_err(TwoPtAdmissionError::FileBytes)?;
    }
    audit_zeroed_stack(stack.bytes).map_err(TwoPtAdmissionError::StackBytes)?;
    Ok(layout)
}

/// Strict two-PT admission after selecting a vacant *nonzero* user PML4
/// slot. PT entries hold relocated user addresses, but ELF segment bytes
/// remain indexed by the original unrelocated source VA. Never use the
/// shifted VA as an offset into a file or BSS page.
pub fn audit_relocated_two_pt_staged_image(
    image: &[u8],
    user_pml4_slot: usize,
    tables: [u64; crate::user_vm_two_pt::TABLE_FRAMES],
    mapped: &[UserPage],
    pml4: &[u64; ENTRY_COUNT],
    pdpt: &[u64; ENTRY_COUNT],
    pd: &[u64; ENTRY_COUNT],
    pt0: &[u64; ENTRY_COUNT],
    pt1: &[u64; ENTRY_COUNT],
    file_backings: &[BackingPage<'_>],
    stack: BackingPage<'_>,
) -> Result<crate::user_vm_two_pt::RelocatedLaunchLayout, TwoPtAdmissionError> {
    let layout = crate::user_vm_two_pt::audit_relocated_elf_bindings(
        image, user_pml4_slot, pml4, pdpt, pd, pt0, pt1, tables, mapped,
    ).map_err(TwoPtAdmissionError::Mapping)?;
    if file_backings.len().checked_add(1) != Some(mapped.len()) {
        return Err(TwoPtAdmissionError::BackingCount);
    }
    let Some(stack_leaf) = mapped.iter()
        .find(|page| page.virtual_address == layout.stack_page)
    else { return Err(TwoPtAdmissionError::BackingMismatch) };
    if stack.virtual_address != layout.stack_page
        || stack.physical_frame != stack_leaf.physical_frame
    {
        return Err(TwoPtAdmissionError::BackingMismatch);
    }
    for (i, backing) in file_backings.iter().enumerate() {
        if backing.virtual_address == layout.stack_page
            || core::ptr::eq(backing.bytes, stack.bytes)
            || file_backings[..i].iter().any(|earlier|
                earlier.virtual_address == backing.virtual_address
                    || core::ptr::eq(earlier.bytes, backing.bytes))
        {
            return Err(TwoPtAdmissionError::BackingMismatch);
        }
        let Some(mapped_leaf) = mapped.iter()
            .find(|page| page.virtual_address == backing.virtual_address)
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        if mapped_leaf.physical_frame != backing.physical_frame {
            return Err(TwoPtAdmissionError::BackingMismatch);
        }
        let Some(source_va) = backing.virtual_address.checked_sub(layout.base)
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        let Some(source_index) = layout.source.leaves[..layout.source.len].iter()
            .flatten()
            .find(|leaf| leaf.virtual_address == source_va)
            .and_then(|leaf| leaf.source_segment)
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        let Some(segment) = layout.source.image.segments[usize::from(source_index)]
        else { return Err(TwoPtAdmissionError::BackingMismatch) };
        audit_materialized_batch(
            image, [(&segment, source_va)], [backing.bytes],
        ).map_err(TwoPtAdmissionError::FileBytes)?;
    }
    audit_zeroed_stack(stack.bytes).map_err(TwoPtAdmissionError::StackBytes)?;
    Ok(layout)
}

/// A kernel-side provenance check for the physical-to-virtual byte view.
/// The caller still owns/pins the PMM frames: this validates the actual
/// reference pointer address is EXACTLY HHDM + its asserted physical frame.
/// It does not independently inspect page ownership in PMM metadata.
fn matches_hhdm(hhdm: u64, frame: u64, pointer: u64) -> bool {
    const HIGH_HALF: u64 = 0xffff_8000_0000_0000;
    hhdm >= HIGH_HALF && hhdm & 4095 == 0
        && frame != 0 && frame & 4095 == 0 && frame < (1 << 52)
        && hhdm.checked_add(frame) == Some(pointer)
}

/// Whether every backing view's pointer is exactly HHDM + its physical
/// frame. The check is separate from both admissions. Only the kernel smokes
/// hold real HHDM views, so a host build never has a caller for it.
#[cfg(any(feature = "user-vm-shadow-smoke", feature = "user-elf-two-pt-run-smoke"))]
pub fn hhdm_backings_match(
    hhdm: u64,
    files: &[BackingPage<'_>],
    stack: BackingPage<'_>,
) -> bool {
    files.iter().chain(core::iter::once(&stack)).all(|backing|
        matches_hhdm(hhdm, backing.physical_frame, backing.bytes.as_ptr() as u64)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provenance_rejects_wrong_frame_high_half_and_overflow() {
        let base = 0xffff_8000_0000_0000;
        assert!(matches_hhdm(base, 0x4000, base + 0x4000));
        assert!(!matches_hhdm(base, 0x4000, base + 0x5000));
        assert!(!matches_hhdm(0, 0x4000, 0x4000));
        assert!(!matches_hhdm(base + 1, 0x4000, base + 0x4001));
        assert!(!matches_hhdm(u64::MAX & !4095, 0x4000, 0x3000));
        assert!(!matches_hhdm(base, 0, base));
        assert!(!matches_hhdm(base, 0x4001, base + 0x4001));
    }
}
