//! WolfGPU graphics memory (ADR-0389): one pool of pixels that WolfGPU
//! resources take ranges of, instead of a fixed slot each.
//!
//! A range is first-fit, rounded up to the pool's alignment, and named by
//! the raw WolfGPU handle of the resource it backs. Destroying a resource
//! does not free its range: the device may still write it until the fence
//! of its last submission. The range waits, retiring, until the caller
//! says WolfGPU has released that handle (`Gpu::released`); only then does
//! it go back to the pool and join its free neighbours. So memory is never
//! handed to a new resource while queued work can still reach it.
//!
//! The pool is counted in units (pixels for the desktop's images). Nothing
//! here allocates, maps or touches hardware.

/// A part of the pool: its first unit and how many units it spans.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Range {
    pub offset: u32,
    pub len: u32,
}

impl Range {
    pub const fn end(self) -> u32 {
        self.offset + self.len
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A length of 0 or one larger than the pool.
    BadSize,
    /// No free range is long enough, though the pool may hold as much in
    /// pieces.
    NoRoom,
    /// Splitting a range would need more blocks than the table holds.
    TooManyBlocks,
    /// No range is held for this handle, or it is already retiring.
    Unknown,
    /// The handle already holds a range.
    Duplicate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Use {
    Free,
    Held(u32),
    /// Destroyed; free once WolfGPU releases the handle.
    Retiring(u32),
}

#[derive(Clone, Copy, Debug)]
struct Block {
    range: Range,
    use_: Use,
}

/// A pool of `size` units in at most `N` blocks, ranges aligned to `align`.
pub struct Memory<const N: usize> {
    blocks: [Block; N],
    count: usize,
    size: u32,
    align: u32,
}

impl<const N: usize> Memory<N> {
    /// One free range over the whole pool. `align` must be a power of two
    /// and `size` a multiple of it.
    pub const fn new(size: u32, align: u32) -> Self {
        assert!(N > 0 && size > 0 && align.is_power_of_two() && size % align == 0);
        Self {
            blocks: [Block { range: Range { offset: 0, len: size }, use_: Use::Free }; N],
            count: 1,
            size,
            align,
        }
    }

    fn holder(&self, handle: u32) -> Option<usize> {
        self.blocks[..self.count].iter().position(|block| block.use_ == Use::Held(handle))
    }

    /// A range of at least `len` units for `handle`, first fit.
    pub fn alloc(&mut self, handle: u32, len: u32) -> Result<Range, Error> {
        if len == 0 || len > self.size {
            return Err(Error::BadSize);
        }
        let used = self.blocks[..self.count]
            .iter()
            .any(|block| matches!(block.use_, Use::Held(h) | Use::Retiring(h) if h == handle));
        if used {
            return Err(Error::Duplicate);
        }
        let len = len.div_ceil(self.align) * self.align;
        let index = self.blocks[..self.count]
            .iter()
            .position(|block| block.use_ == Use::Free && block.range.len >= len)
            .ok_or(Error::NoRoom)?;
        let found = self.blocks[index].range;
        if found.len > len {
            if self.count == N {
                return Err(Error::TooManyBlocks);
            }
            self.blocks.copy_within(index + 1..self.count, index + 2);
            self.count += 1;
            self.blocks[index + 1] =
                Block { range: Range { offset: found.offset + len, len: found.len - len }, use_: Use::Free };
        }
        let range = Range { offset: found.offset, len };
        self.blocks[index] = Block { range, use_: Use::Held(handle) };
        Ok(range)
    }

    /// The range `handle` holds, while it is live.
    pub fn range(&self, handle: u32) -> Option<Range> {
        self.holder(handle).map(|index| self.blocks[index].range)
    }

    /// `handle`'s resource was destroyed: its range waits for `reclaim`.
    pub fn retire(&mut self, handle: u32) -> Result<(), Error> {
        let index = self.holder(handle).ok_or(Error::Unknown)?;
        self.blocks[index].use_ = Use::Retiring(handle);
        Ok(())
    }

    /// Free every retiring range whose handle `released` says WolfGPU has
    /// let go of, joining free neighbours. Returns the units freed.
    pub fn reclaim(&mut self, mut released: impl FnMut(u32) -> bool) -> u32 {
        let mut freed = 0;
        for block in &mut self.blocks[..self.count] {
            if let Use::Retiring(handle) = block.use_ {
                if released(handle) {
                    block.use_ = Use::Free;
                    freed += block.range.len;
                }
            }
        }
        let mut index = 0;
        while index + 1 < self.count {
            if self.blocks[index].use_ == Use::Free && self.blocks[index + 1].use_ == Use::Free {
                self.blocks[index].range.len += self.blocks[index + 1].range.len;
                self.blocks.copy_within(index + 2..self.count, index + 1);
                self.count -= 1;
            } else {
                index += 1;
            }
        }
        freed
    }

    /// Units in free ranges.
    pub fn free(&self) -> u32 {
        self.blocks[..self.count].iter().filter(|block| block.use_ == Use::Free).map(|block| block.range.len).sum()
    }

    /// The longest free range: the largest resource that fits now.
    pub fn largest_free(&self) -> u32 {
        self.blocks[..self.count]
            .iter()
            .filter(|block| block.use_ == Use::Free)
            .map(|block| block.range.len)
            .max()
            .unwrap_or(0)
    }

    /// Units destroyed but not yet released by WolfGPU.
    pub fn retiring(&self) -> u32 {
        self.blocks[..self.count]
            .iter()
            .filter(|block| matches!(block.use_, Use::Retiring(_)))
            .map(|block| block.range.len)
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wolfgpu::{Gpu, Handle, Kind};

    /// The blocks tile the pool in order, with no two free ones adjacent.
    fn check<const N: usize>(memory: &Memory<N>) {
        let mut at = 0;
        for pair in memory.blocks[..memory.count].windows(2) {
            assert!(!(pair[0].use_ == Use::Free && pair[1].use_ == Use::Free));
        }
        for block in &memory.blocks[..memory.count] {
            assert_eq!(block.range.offset, at);
            assert_eq!(block.range.offset % memory.align, 0);
            at = block.range.end();
        }
        assert_eq!(at, memory.size);
    }

    #[test]
    fn ranges_are_first_fit_aligned_and_never_overlap() {
        let mut memory = Memory::<8>::new(1024, 64);
        let a = memory.alloc(1, 100).unwrap();
        let b = memory.alloc(2, 64).unwrap();
        let c = memory.alloc(3, 1).unwrap();
        assert_eq!((a, b, c), (Range { offset: 0, len: 128 }, Range { offset: 128, len: 64 }, Range { offset: 192, len: 64 }));
        assert_eq!(memory.alloc(2, 4), Err(Error::Duplicate));
        assert_eq!(memory.alloc(4, 0), Err(Error::BadSize));
        assert_eq!(memory.alloc(4, 1025), Err(Error::BadSize));
        assert_eq!(memory.alloc(4, 832), Err(Error::NoRoom));
        assert_eq!(memory.free(), 768);
        assert_eq!(memory.range(2), Some(b));
        check(&memory);
    }

    #[test]
    fn a_destroyed_range_waits_for_its_release_then_joins_its_neighbours() {
        let mut memory = Memory::<8>::new(1024, 64);
        for (handle, len) in [(1, 256), (2, 256), (3, 256), (4, 256)] {
            memory.alloc(handle, len).unwrap();
        }
        memory.retire(2).unwrap();
        memory.retire(3).unwrap();
        assert_eq!(memory.retire(3), Err(Error::Unknown));
        assert_eq!(memory.range(2), None);
        // Not released yet: nothing comes back, nothing new fits.
        assert_eq!(memory.reclaim(|_| false), 0);
        assert_eq!((memory.free(), memory.retiring()), (0, 512));
        assert_eq!(memory.alloc(5, 64), Err(Error::NoRoom));
        // A retiring handle cannot take a second range either.
        assert_eq!(memory.alloc(2, 64), Err(Error::Duplicate));
        assert_eq!(memory.reclaim(|handle| handle == 2), 256);
        assert_eq!(memory.reclaim(|handle| handle == 3), 256);
        assert_eq!((memory.free(), memory.largest_free(), memory.count), (512, 512, 3));
        check(&memory);
        assert_eq!(memory.alloc(5, 512).unwrap(), Range { offset: 256, len: 512 });
        check(&memory);
    }

    #[test]
    fn the_block_table_limit_refuses_a_split_but_not_an_exact_fit() {
        let mut memory = Memory::<3>::new(256, 64);
        memory.alloc(1, 64).unwrap();
        memory.alloc(2, 64).unwrap();
        assert_eq!(memory.alloc(3, 64), Err(Error::TooManyBlocks));
        assert_eq!(memory.alloc(3, 128).unwrap(), Range { offset: 128, len: 128 });
        assert_eq!(memory.free(), 0);
        check(&memory);
    }

    #[test]
    fn memory_follows_wolfgpu_fences() {
        const SIDE: u16 = 16;
        let texture = Kind::Texture { width: SIDE, height: SIDE };
        let units = u32::from(SIDE) * u32::from(SIDE);
        let mut gpu = Gpu::<4, 2>::new(1 << 20);
        let mut memory = Memory::<8>::new(2 * units, 16);
        let a = gpu.create(9, texture).unwrap();
        let b = gpu.create(9, texture).unwrap();
        memory.alloc(a.raw(), units).unwrap();
        memory.alloc(b.raw(), units).unwrap();
        // Work on a is queued; a is destroyed before the device finishes.
        let fence = gpu.submit(9, &[a]).unwrap();
        gpu.destroy(9, a).unwrap();
        memory.retire(a.raw()).unwrap();
        fn released(gpu: &Gpu<4, 2>) -> impl FnMut(u32) -> bool + '_ {
            move |handle| gpu.released(Handle::from_raw(handle))
        }
        assert_eq!(memory.reclaim(released(&gpu)), 0);
        let c = gpu.create(9, texture).unwrap();
        assert_eq!(memory.alloc(c.raw(), units), Err(Error::NoRoom));
        gpu.complete(fence).unwrap();
        assert_eq!(memory.reclaim(released(&gpu)), units);
        assert_eq!(memory.alloc(c.raw(), units).unwrap(), Range { offset: 0, len: units });
        // b, destroyed with nothing queued, is released at once.
        gpu.destroy(9, b).unwrap();
        memory.retire(b.raw()).unwrap();
        assert_eq!(memory.reclaim(released(&gpu)), units);
        assert!(!gpu.released(c));
        check(&memory);
    }
}
