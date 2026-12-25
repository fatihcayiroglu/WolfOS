//! Where WolfGPU resources sit for a hardware backend, and when their
//! memory may be reused (ADR-0387).
//!
//! The software renderer reaches a resource through the kernel's own
//! mapping. A GPU reaches it by DMA, at an I/O virtual address (IOVA) its
//! IOMMU domain translates. This ledger keeps the one rule that couples the
//! two lifetimes: a resource's memory goes back only after the device can no
//! longer reach it. That takes, in order:
//!
//! 1. the resource destroyed (or its owner revoked) in `wolfgpu::Gpu`, with
//!    the fence of the last submission that writes it;
//! 2. that fence completed, so no queued work still names the IOVA;
//! 3. the IOVA unmapped in the device's IOMMU domain and the IOTLB
//!    invalidated, which only the kernel's DMA layer can show: it hands this
//!    ledger the receipt (`unmapped`) for exactly that window.
//!
//! Only then is the window's IOVA range and the resource's memory free. A
//! mapping is made only for a live resource of the asking process, only
//! while the device's DMA is isolated by an IOMMU, and never for more bytes
//! than the resource holds.
//!
//! This ledger grants nothing. Whether a device may master the bus at all
//! is the driver binding gate's decision (`driver_security`), which stays
//! closed for production until a unit's isolation evidence is verified on
//! the machine. Nothing here allocates or touches hardware.

use crate::wolfgpu::{Fence, Handle, Pid};

/// IOVA pages.
pub const PAGE: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// No IOMMU isolates the device: nothing may be mapped for it.
    NotIsolated,
    /// The window already maps this resource.
    AlreadyMapped,
    /// No room in the IOVA range or in the ledger.
    Full,
    /// No window of the caller's for that resource.
    Unknown,
    /// The step is out of order: a receipt before the fence completed, or
    /// one that names another window.
    OutOfOrder,
    /// A resource of no bytes.
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    /// The device may reach `[iova, iova + bytes)`.
    Mapped,
    /// Destroyed; work up to `until` may still reach it.
    Draining { until: Fence },
    /// No work reaches it; the kernel must unmap it and show the receipt.
    Unmapping,
}

#[derive(Clone, Copy, Debug)]
struct Window {
    state: State,
    owner: Pid,
    handle: Handle,
    iova: u64,
    bytes: u64,
}

const EMPTY: Window = Window { state: State::Free, owner: 0, handle: Handle::from_raw(0), iova: 0, bytes: 0 };

/// What the kernel must do next for a window, as `completed` reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unmap {
    pub iova: u64,
    pub bytes: u64,
}

/// Up to `N` windows in the IOVA range `[base, base + span)`.
pub struct Residency<const N: usize> {
    windows: [Window; N],
    base: u64,
    span: u64,
    isolated: bool,
}

impl<const N: usize> Residency<N> {
    /// An empty ledger for an IOVA range, page aligned. Nothing may be
    /// mapped until `isolated` says an IOMMU isolates the device.
    pub const fn new(base: u64, span: u64) -> Self {
        assert!(base % PAGE == 0 && span % PAGE == 0 && N > 0);
        Self { windows: [EMPTY; N], base, span, isolated: false }
    }

    /// Whether an IOMMU domain isolates the device, as the kernel's DMA
    /// layer measured it. Losing isolation forbids new windows; the
    /// existing ones still drain in order.
    pub fn set_isolated(&mut self, isolated: bool) {
        self.isolated = isolated;
    }

    fn find(&self, owner: Pid, handle: Handle) -> Option<usize> {
        self.windows.iter().position(|w| w.state != State::Free && w.owner == owner && w.handle == handle)
    }

    /// The lowest free IOVA range of `bytes` (rounded to pages), first fit.
    fn place(&self, bytes: u64) -> Option<u64> {
        let mut at = self.base;
        loop {
            let end = at.checked_add(bytes)?;
            if end > self.base + self.span {
                return None;
            }
            match self
                .windows
                .iter()
                .filter(|w| w.state != State::Free && w.iova < end && at < w.iova + w.bytes)
                .map(|w| w.iova + w.bytes)
                .max()
            {
                None => return Some(at),
                Some(after) => at = after,
            }
        }
    }

    /// A window for `owner`'s live resource `handle` of `bytes`; its IOVA.
    /// The caller checks with `wolfgpu::Gpu::kind` that the resource is live
    /// and `owner`'s, and passes its size, before it maps the pages.
    pub fn map(&mut self, owner: Pid, handle: Handle, bytes: u64) -> Result<u64, Error> {
        if !self.isolated {
            return Err(Error::NotIsolated);
        }
        if bytes == 0 {
            return Err(Error::Empty);
        }
        if self.find(owner, handle).is_some() {
            return Err(Error::AlreadyMapped);
        }
        let bytes = bytes.div_ceil(PAGE) * PAGE;
        let slot = self.windows.iter().position(|w| w.state == State::Free).ok_or(Error::Full)?;
        let iova = self.place(bytes).ok_or(Error::Full)?;
        self.windows[slot] = Window { state: State::Mapped, owner, handle, iova, bytes };
        Ok(iova)
    }

    /// The window of `owner`'s resource, while the device may use it.
    pub fn iova(&self, owner: Pid, handle: Handle) -> Option<u64> {
        let w = &self.windows[self.find(owner, handle)?];
        (w.state == State::Mapped).then_some(w.iova)
    }

    /// `owner` destroyed `handle`; `last_use` is the fence of the last
    /// submission that writes it (`Fence(0)` when none was queued).
    pub fn destroyed(&mut self, owner: Pid, handle: Handle, last_use: Fence) -> Result<(), Error> {
        let index = self.find(owner, handle).ok_or(Error::Unknown)?;
        let window = &mut self.windows[index];
        if window.state != State::Mapped {
            return Err(Error::Unknown);
        }
        window.state = State::Draining { until: last_use };
        Ok(())
    }

    /// The device finished every submission up to `fence`. Each window whose
    /// last work that was is now for the kernel to unmap: they are written
    /// to `out`, and how many is returned. A window drained earlier but not
    /// yet unmapped is written again, so none is forgotten.
    pub fn completed(&mut self, fence: Fence, out: &mut [Unmap]) -> usize {
        let mut count = 0;
        for window in &mut self.windows {
            if let State::Draining { until } = window.state
                && until <= fence
            {
                window.state = State::Unmapping;
            }
            if window.state == State::Unmapping && count < out.len() {
                out[count] = Unmap { iova: window.iova, bytes: window.bytes };
                count += 1;
            }
        }
        count
    }

    /// The kernel's DMA layer unmapped `[iova, iova + bytes)` and the IOTLB
    /// invalidation completed. The window, its IOVA range and the resource's
    /// memory are free.
    pub fn unmapped(&mut self, iova: u64, bytes: u64) -> Result<(), Error> {
        let index = self
            .windows
            .iter()
            .position(|w| w.state != State::Free && w.iova == iova)
            .ok_or(Error::OutOfOrder)?;
        let window = &mut self.windows[index];
        if window.state != State::Unmapping || window.bytes != bytes {
            return Err(Error::OutOfOrder);
        }
        *window = EMPTY;
        Ok(())
    }

    /// Whether `owner`'s resource still has a window in any state: its
    /// memory may go back only once this is false.
    pub fn holds(&self, owner: Pid, handle: Handle) -> bool {
        self.find(owner, handle).is_some()
    }

    /// `owner` ended: each of its mapped windows drains from `last_use`,
    /// the last fence the process submitted. How many.
    pub fn revoke(&mut self, owner: Pid, last_use: Fence) -> usize {
        let mut revoked = 0;
        for window in &mut self.windows {
            if window.state == State::Mapped && window.owner == owner {
                window.state = State::Draining { until: last_use };
                revoked += 1;
            }
        }
        revoked
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wolfgpu::{Gpu, Kind};

    const BASE: u64 = 0x1_0000_0000;
    const IMAGE: Kind = Kind::Texture { width: 64, height: 64 };

    fn ledger() -> Residency<4> {
        let mut r = Residency::new(BASE, 16 * PAGE);
        r.set_isolated(true);
        r
    }

    #[test]
    fn nothing_is_mapped_without_an_iommu() {
        let mut r = Residency::<4>::new(BASE, 16 * PAGE);
        let h = Handle::from_raw(0x1_0001);
        assert_eq!(r.map(7, h, PAGE), Err(Error::NotIsolated));
        r.set_isolated(true);
        assert_eq!(r.map(7, h, PAGE), Ok(BASE));
        // Isolation lost: no new windows, the old one stays to drain.
        r.set_isolated(false);
        assert_eq!(r.map(7, Handle::from_raw(0x2_0001), PAGE), Err(Error::NotIsolated));
        assert_eq!(r.iova(7, h), Some(BASE));
    }

    #[test]
    fn windows_are_page_rounded_first_fit_and_never_overlap() {
        let mut r = ledger();
        let (a, b, c) = (Handle::from_raw(0x1_0001), Handle::from_raw(0x2_0001), Handle::from_raw(0x3_0001));
        assert_eq!(r.map(1, a, 1), Ok(BASE));
        assert_eq!(r.map(1, b, 3 * PAGE + 1), Ok(BASE + PAGE));
        assert_eq!(r.map(1, a, PAGE), Err(Error::AlreadyMapped));
        assert_eq!(r.map(1, c, 0), Err(Error::Empty));
        // 11 pages left in the range.
        assert_eq!(r.map(1, c, 12 * PAGE), Err(Error::Full));
        assert_eq!(r.map(1, c, 11 * PAGE), Ok(BASE + 5 * PAGE));
        assert_eq!(r.map(1, Handle::from_raw(0x4_0001), PAGE), Err(Error::Full));
    }

    #[test]
    fn memory_goes_back_only_after_the_fence_and_the_unmap_receipt() {
        let mut gpu: Gpu<4, 2> = Gpu::new(1 << 20);
        let mut r = ledger();
        let h = gpu.create(9, IMAGE).unwrap();
        let iova = r.map(9, h, IMAGE.bytes()).unwrap();
        let fence = gpu.submit(9, &[h]).unwrap();
        gpu.destroy(9, h).unwrap();
        r.destroyed(9, h, fence).unwrap();
        // No IOVA for the device any more, but the window holds the memory.
        assert_eq!(r.iova(9, h), None);
        assert!(r.holds(9, h));
        let mut out = [Unmap { iova: 0, bytes: 0 }; 4];
        assert_eq!(r.completed(Fence(fence.0 - 1), &mut out), 0);
        // A receipt before the fence is refused.
        assert_eq!(r.unmapped(iova, IMAGE.bytes()), Err(Error::OutOfOrder));
        gpu.complete(fence).unwrap();
        assert_eq!(r.completed(fence, &mut out), 1);
        assert_eq!(out[0], Unmap { iova, bytes: IMAGE.bytes() });
        // Until the receipt, it is asked for again and still held.
        assert_eq!(r.completed(fence, &mut out), 1);
        assert!(r.holds(9, h));
        assert_eq!(r.unmapped(iova, PAGE), Err(Error::OutOfOrder));
        assert_eq!(r.unmapped(iova + PAGE, IMAGE.bytes()), Err(Error::OutOfOrder));
        r.unmapped(iova, IMAGE.bytes()).unwrap();
        assert!(!r.holds(9, h));
        assert_eq!(r.unmapped(iova, IMAGE.bytes()), Err(Error::OutOfOrder));
        // The range is free again.
        let next = gpu.create(9, IMAGE).unwrap();
        assert_eq!(r.map(9, next, IMAGE.bytes()), Ok(iova));
    }

    #[test]
    fn a_process_reaches_only_its_own_windows_and_loses_them_when_it_ends() {
        let mut r = ledger();
        let (a, b) = (Handle::from_raw(0x1_0001), Handle::from_raw(0x2_0001));
        r.map(1, a, PAGE).unwrap();
        r.map(2, b, PAGE).unwrap();
        assert_eq!(r.iova(2, a), None);
        assert_eq!(r.destroyed(2, a, Fence(0)), Err(Error::Unknown));
        assert_eq!(r.revoke(1, Fence(5)), 1);
        assert_eq!(r.revoke(1, Fence(5)), 0);
        assert_eq!(r.iova(1, a), None);
        assert_eq!(r.iova(2, b), Some(BASE + PAGE));
        let mut out = [Unmap { iova: 0, bytes: 0 }; 1];
        assert_eq!(r.completed(Fence(5), &mut out), 1);
        assert_eq!(out[0].iova, BASE);
        // Destroying twice is refused.
        r.destroyed(2, b, Fence(0)).unwrap();
        assert_eq!(r.destroyed(2, b, Fence(0)), Err(Error::Unknown));
    }

    #[test]
    fn a_short_output_list_loses_no_window() {
        let mut r = ledger();
        for n in 1..=3u32 {
            let h = Handle::from_raw(n << 16 | 1);
            r.map(1, h, PAGE).unwrap();
            r.destroyed(1, h, Fence(1)).unwrap();
        }
        let mut out = [Unmap { iova: 0, bytes: 0 }; 2];
        assert_eq!(r.completed(Fence(1), &mut out), 2);
        r.unmapped(out[0].iova, PAGE).unwrap();
        r.unmapped(out[1].iova, PAGE).unwrap();
        assert_eq!(r.completed(Fence(1), &mut out), 1);
        r.unmapped(out[0].iova, PAGE).unwrap();
        assert_eq!(r.completed(Fence(1), &mut out), 0);
    }
}
