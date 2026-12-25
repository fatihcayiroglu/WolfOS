//! The kernel's lock around one WolfOS process table (ADR-0379).
//!
//! The table itself is a pure model in `wolfos_model::process_table`; this
//! is the runtime half: an interior-mutable static that the BSP stages lock
//! while they own the table.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

use wolfos_model::process_table::{ProcessTable, TableError};

/// Bounded nonreentrant lock for the table. Callers must disable local IRQs
/// before this lock until kernel preemption and lock ordering are designed.
pub struct ProcessTableCell<const SLOTS: usize, const FRAMES: usize> {
    held: AtomicBool,
    table: UnsafeCell<ProcessTable<SLOTS, FRAMES>>,
}
// SAFETY: with() accesses the table exclusively while the AtomicBool is
// held; no references escape the closure, and the guard unlocks on unwind.
unsafe impl<const SLOTS: usize, const FRAMES: usize> Sync
    for ProcessTableCell<SLOTS, FRAMES> {}

struct Release<'a>(&'a AtomicBool);
impl Drop for Release<'_> {
    fn drop(&mut self) { self.0.store(false, Ordering::Release); }
}

impl<const SLOTS: usize, const FRAMES: usize> ProcessTableCell<SLOTS, FRAMES> {
    pub const fn new() -> Self {
        Self { held: AtomicBool::new(false), table: UnsafeCell::new(ProcessTable::new()) }
    }
    pub fn with<T>(&self, f: impl FnOnce(&mut ProcessTable<SLOTS, FRAMES>) -> T)
        -> Result<T, TableError>
    {
        if self.held.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err() { return Err(TableError::LockBusy) }
        let _release = Release(&self.held);
        // SAFETY: only one owner after acquiring the lock.
        Ok(f(unsafe { &mut *self.table.get() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frames(start: u64) -> [u64; 7] {
        core::array::from_fn(|i| start + i as u64 * 4096)
    }

    #[test]
    fn cell_lock_is_nonreentrant_and_restored_after_unwind() {
        let cell = ProcessTableCell::<3,7>::new();
        cell.with(|table| {
            let a = frames(0x1000);
            assert_eq!(table.reserve(a[0], a), Ok(1));
            assert_eq!(cell.with(|_| ()), Err(TableError::LockBusy));
        }).unwrap();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cell.with(|_| panic!("recovery")).ok();
        }));
        assert_eq!(cell.with(|table| table.occupied()), Ok(1));
    }
}
