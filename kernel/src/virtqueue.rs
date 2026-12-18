//! The driver side of one split virtqueue (ADR-0212).
//!
//! The layout follows `refs/linux-v6.12/uapi-virtio_ring.h`: a descriptor
//! table of 16-byte entries, the available ring the driver writes and the
//! used ring the device writes, each little-endian as `VIRTIO_F_VERSION_1`
//! requires. No code is copied.
//!
//! Every buffer is one descriptor: no chains and no indirect tables, so
//! nothing the device writes can make the driver follow a pointer. The
//! driver keeps its own record of each buffer it handed over and believes
//! nothing about a buffer from the rings: what comes back is checked
//! against that record. A used entry naming a descriptor out of range or
//! not handed over, a used index that moves by more than the buffers the
//! device holds, or a written length longer than the buffer poisons the
//! queue: it hands out and takes back nothing more, and the caller must
//! reset the device.
//!
//! Ring memory is reached only through `Memory`, so the kernel can read the
//! device's writes with volatile accesses while host tests use plain bytes.

#![cfg_attr(not(test), allow(dead_code))]

use core::sync::atomic::{fence, Ordering};

/// The largest queue this driver sets up.
pub const MAX_SIZE: u16 = 256;

/// `VRING_DESC_F_WRITE`: the device writes the buffer.
const DESC_F_WRITE: u16 = 2;
const DESC_BYTES: usize = 16;
const USED_ELEM_BYTES: usize = 8;
/// `VRING_DESC_ALIGN_SIZE`, `VRING_AVAIL_ALIGN_SIZE`, `VRING_USED_ALIGN_SIZE`.
const DESC_ALIGN: usize = 16;
const AVAIL_ALIGN: usize = 2;
const USED_ALIGN: usize = 4;

/// The ring memory one queue lives in, as the driver reaches it.
pub trait Memory {
    fn len(&self) -> usize;
    fn read_u16(&self, offset: usize) -> u16;
    fn read_u32(&self, offset: usize) -> u32;
    fn write_u16(&mut self, offset: usize, value: u16);
    fn write_u32(&mut self, offset: usize, value: u32);
    fn write_u64(&mut self, offset: usize, value: u64);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A size that is zero, not a power of two, or over `MAX_SIZE`.
    BadSize,
    /// Ring memory too small or misaligned for the layout.
    BadMemory,
    /// A buffer of length zero, or one that would wrap the address space.
    BadBuffer,
    /// Every descriptor is with the device.
    Full,
    /// The device broke the ring rules; the queue takes no more buffers.
    DeviceFault,
    /// The queue was poisoned earlier.
    Poisoned,
}

/// Where the three parts of a queue sit, as offsets from the start of its
/// ring memory, whose physical address must be 16-byte aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub size: u16,
    pub desc: usize,
    pub avail: usize,
    pub used: usize,
    /// Bytes the whole layout takes.
    pub bytes: usize,
}

const fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

impl Layout {
    /// Packs a queue of `size` entries: the descriptor table first, the
    /// available ring with its used-event word, then the used ring with its
    /// avail-event word.
    pub fn new(size: u16) -> Result<Self, Error> {
        if size == 0 || !size.is_power_of_two() || size > MAX_SIZE {
            return Err(Error::BadSize);
        }
        let n = usize::from(size);
        let desc = 0;
        let avail = align_up(desc + DESC_BYTES * n, AVAIL_ALIGN);
        let used = align_up(avail + 2 * (3 + n), USED_ALIGN);
        let bytes = used + 2 * 3 + USED_ELEM_BYTES * n;
        debug_assert!(desc % DESC_ALIGN == 0);
        Ok(Self { size, desc, avail, used, bytes })
    }

    fn desc_at(&self, index: u16) -> usize {
        self.desc + DESC_BYTES * usize::from(index)
    }

    fn avail_ring(&self, slot: u16) -> usize {
        self.avail + 4 + 2 * usize::from(slot)
    }

    fn used_elem(&self, slot: u16) -> usize {
        self.used + 4 + USED_ELEM_BYTES * usize::from(slot)
    }
}

/// A buffer the driver handed to the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub addr: u64,
    pub len: u32,
    /// The device writes it (receive); otherwise it reads it (transmit).
    pub writable: bool,
}

/// A buffer the device gave back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Used {
    /// The descriptor it went out in.
    pub id: u16,
    pub buffer: Buffer,
    /// Bytes the device wrote; always 0 for a buffer it only read.
    pub written: u32,
}

pub struct Queue {
    layout: Layout,
    /// Buffers with the device, by descriptor.
    held: [Option<Buffer>; MAX_SIZE as usize],
    /// Descriptors free to use, as a stack.
    free: [u16; MAX_SIZE as usize],
    free_count: u16,
    /// The next available-ring index the driver publishes.
    next_avail: u16,
    /// The used-ring index the driver has read up to.
    last_used: u16,
    poisoned: bool,
}

impl Queue {
    /// Lays the queue out in `memory`, clearing every byte of it, so the
    /// device starts from empty rings.
    pub fn new(size: u16, memory: &mut impl Memory) -> Result<Self, Error> {
        let layout = Layout::new(size)?;
        if memory.len() < layout.bytes {
            return Err(Error::BadMemory);
        }
        for offset in (0..layout.bytes).step_by(2) {
            memory.write_u16(offset, 0);
        }
        let mut free = [0u16; MAX_SIZE as usize];
        for (slot, entry) in free.iter_mut().take(usize::from(size)).enumerate() {
            // Pop the lowest descriptor first.
            *entry = size - 1 - slot as u16;
        }
        Ok(Self {
            layout,
            held: [None; MAX_SIZE as usize],
            free,
            free_count: size,
            next_avail: 0,
            last_used: 0,
            poisoned: false,
        })
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Buffers with the device.
    pub fn held(&self) -> u16 {
        self.layout.size - self.free_count
    }

    pub fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Hands one buffer to the device and returns its descriptor. The
    /// caller notifies the device afterwards.
    pub fn post(&mut self, memory: &mut impl Memory, buffer: Buffer) -> Result<u16, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        if buffer.len == 0 || buffer.addr.checked_add(u64::from(buffer.len)).is_none() {
            return Err(Error::BadBuffer);
        }
        if self.free_count == 0 {
            return Err(Error::Full);
        }
        self.free_count -= 1;
        let id = self.free[usize::from(self.free_count)];
        let at = self.layout.desc_at(id);
        memory.write_u64(at, buffer.addr);
        memory.write_u32(at + 8, buffer.len);
        memory.write_u16(at + 12, if buffer.writable { DESC_F_WRITE } else { 0 });
        memory.write_u16(at + 14, 0);
        self.held[usize::from(id)] = Some(buffer);
        let slot = self.next_avail % self.layout.size;
        memory.write_u16(self.layout.avail_ring(slot), id);
        // The descriptor and ring entry must be visible before the index
        // that publishes them.
        fence(Ordering::Release);
        self.next_avail = self.next_avail.wrapping_add(1);
        memory.write_u16(self.layout.avail + 2, self.next_avail);
        Ok(id)
    }

    /// Takes back the next buffer the device finished with, if any.
    pub fn take(&mut self, memory: &impl Memory) -> Result<Option<Used>, Error> {
        if self.poisoned {
            return Err(Error::Poisoned);
        }
        let used_index = memory.read_u16(self.layout.used + 2);
        // Read the entries only after the index that publishes them.
        fence(Ordering::Acquire);
        let pending = used_index.wrapping_sub(self.last_used);
        if pending == 0 {
            return Ok(None);
        }
        if pending > self.held() {
            return Err(self.poison());
        }
        let at = self.layout.used_elem(self.last_used % self.layout.size);
        let id = memory.read_u32(at);
        let written = memory.read_u32(at + 4);
        if id >= u32::from(self.layout.size) {
            return Err(self.poison());
        }
        let id = id as u16;
        let Some(buffer) = self.held[usize::from(id)] else {
            return Err(self.poison());
        };
        // A buffer the device only reads reports nothing written, whatever
        // the device put in the length; one it writes cannot overflow.
        let written = if buffer.writable {
            if written > buffer.len {
                return Err(self.poison());
            }
            written
        } else {
            0
        };
        self.held[usize::from(id)] = None;
        self.free[usize::from(self.free_count)] = id;
        self.free_count += 1;
        self.last_used = self.last_used.wrapping_add(1);
        Ok(Some(Used { id, buffer, written }))
    }

    fn poison(&mut self) -> Error {
        self.poisoned = true;
        Error::DeviceFault
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bytes(Vec<u8>);

    impl Memory for Bytes {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn read_u16(&self, at: usize) -> u16 {
            u16::from_le_bytes(self.0[at..at + 2].try_into().unwrap())
        }
        fn read_u32(&self, at: usize) -> u32 {
            u32::from_le_bytes(self.0[at..at + 4].try_into().unwrap())
        }
        fn write_u16(&mut self, at: usize, value: u16) {
            self.0[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        fn write_u32(&mut self, at: usize, value: u32) {
            self.0[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        fn write_u64(&mut self, at: usize, value: u64) {
            self.0[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
    }

    /// A device that follows the rules, read from the bytes alone with the
    /// offsets of `uapi-virtio_ring.h`'s comment, not from `Layout`'s
    /// helpers.
    struct Device {
        size: usize,
        last_avail: u16,
        used_idx: u16,
    }

    impl Device {
        fn new(size: u16) -> Self {
            Self { size: usize::from(size), last_avail: 0, used_idx: 0 }
        }
        fn avail_base(&self) -> usize {
            16 * self.size
        }
        fn used_base(&self) -> usize {
            (16 * self.size + 2 * (3 + self.size) + 3) & !3
        }
        /// The next buffer offered: (descriptor, addr, len, flags, next).
        fn next(&mut self, m: &Bytes) -> Option<(u16, u64, u32, u16, u16)> {
            let avail = self.avail_base();
            let idx = m.read_u16(avail + 2);
            if idx == self.last_avail {
                return None;
            }
            let slot = usize::from(self.last_avail) % self.size;
            let id = m.read_u16(avail + 4 + 2 * slot);
            self.last_avail = self.last_avail.wrapping_add(1);
            let d = 16 * usize::from(id);
            let addr = u64::from_le_bytes(m.0[d..d + 8].try_into().unwrap());
            Some((id, addr, m.read_u32(d + 8), m.read_u16(d + 12), m.read_u16(d + 14)))
        }
        fn give_back(&mut self, m: &mut Bytes, id: u32, len: u32) {
            let used = self.used_base();
            let slot = usize::from(self.used_idx) % self.size;
            m.write_u32(used + 4 + 8 * slot, id);
            m.write_u32(used + 8 + 8 * slot, len);
            self.used_idx = self.used_idx.wrapping_add(1);
            m.write_u16(used + 2, self.used_idx);
        }
    }

    fn setup(size: u16) -> (Queue, Bytes, Device) {
        let mut memory = Bytes(vec![0xaa; 8192]);
        let queue = Queue::new(size, &mut memory).unwrap();
        (queue, memory, Device::new(size))
    }

    const RX: Buffer = Buffer { addr: 0x10_0000, len: 1526, writable: true };
    const TX: Buffer = Buffer { addr: 0x20_0000, len: 74, writable: false };

    #[test]
    fn the_layout_matches_vring_size() {
        // vring_size(num, 4) from the reference header: descriptors and
        // the available ring with its event word, rounded to 4, then the
        // used ring with its event word.
        for size in [1u16, 2, 4, 8, 16, 32, 64, 128, 256] {
            let n = usize::from(size);
            let expected = ((16 * n + 2 * (3 + n) + 3) & !3) + 2 * 3 + 8 * n;
            let layout = Layout::new(size).unwrap();
            assert_eq!(layout.bytes, expected, "size {size}");
            assert_eq!((layout.desc, layout.avail), (0, 16 * n));
            assert_eq!(layout.used % 4, 0);
            assert_eq!(layout.used, (16 * n + 2 * (3 + n) + 3) & !3);
        }
        assert_eq!(Layout::new(256).unwrap().bytes, 4096 + 518 + 2 + 6 + 2048);
        for size in [0u16, 3, 6, 100, 255, 512, 1024, u16::MAX] {
            assert_eq!(Layout::new(size), Err(Error::BadSize), "size {size}");
        }
    }

    #[test]
    fn a_new_queue_clears_its_rings_and_needs_room() {
        let layout = Layout::new(8).unwrap();
        let mut memory = Bytes(vec![0xaa; layout.bytes]);
        let queue = Queue::new(8, &mut memory).unwrap();
        assert!(memory.0.iter().all(|&b| b == 0));
        assert_eq!(queue.held(), 0);
        let mut small = Bytes(vec![0; layout.bytes - 1]);
        assert_eq!(Queue::new(8, &mut small).err(), Some(Error::BadMemory));
        assert_eq!(Queue::new(12, &mut memory).err(), Some(Error::BadSize));
        // Only the queue's own bytes are cleared.
        let mut bigger = Bytes(vec![0xaa; layout.bytes + 4]);
        Queue::new(8, &mut bigger).unwrap();
        assert!(bigger.0[..layout.bytes].iter().all(|&b| b == 0));
        assert!(bigger.0[layout.bytes..].iter().all(|&b| b == 0xaa));
    }

    #[test]
    fn posted_buffers_reach_the_device_as_written() {
        let (mut queue, mut memory, mut device) = setup(4);
        assert_eq!(queue.post(&mut memory, RX), Ok(0));
        assert_eq!(queue.post(&mut memory, TX), Ok(1));
        assert_eq!(device.next(&memory), Some((0, RX.addr, RX.len, 2, 0)));
        assert_eq!(device.next(&memory), Some((1, TX.addr, TX.len, 0, 0)));
        assert_eq!(device.next(&memory), None);
        assert_eq!(queue.held(), 2);
        // Returned out of order, each with its own buffer.
        device.give_back(&mut memory, 1, 0);
        device.give_back(&mut memory, 0, 60);
        assert_eq!(queue.take(&memory), Ok(Some(Used { id: 1, buffer: TX, written: 0 })));
        assert_eq!(queue.take(&memory), Ok(Some(Used { id: 0, buffer: RX, written: 60 })));
        assert_eq!(queue.take(&memory), Ok(None));
        assert_eq!(queue.held(), 0);
    }

    #[test]
    fn a_full_queue_refuses_and_frees_as_buffers_return() {
        let (mut queue, mut memory, mut device) = setup(4);
        for id in 0..4 {
            assert_eq!(queue.post(&mut memory, RX), Ok(id));
        }
        assert_eq!(queue.post(&mut memory, RX), Err(Error::Full));
        assert!(!queue.is_poisoned());
        for _ in 0..4 {
            device.next(&memory).unwrap();
        }
        device.give_back(&mut memory, 2, 10);
        assert_eq!(queue.take(&memory).unwrap().map(|u| u.id), Some(2));
        // The freed descriptor is the one reused.
        assert_eq!(queue.post(&mut memory, TX), Ok(2));
        assert_eq!(device.next(&memory), Some((2, TX.addr, TX.len, 0, 0)));
    }

    #[test]
    fn bad_buffers_are_refused_without_using_a_descriptor() {
        let (mut queue, mut memory, mut device) = setup(2);
        assert_eq!(queue.post(&mut memory, Buffer { len: 0, ..RX }), Err(Error::BadBuffer));
        assert_eq!(queue.post(&mut memory, Buffer { addr: u64::MAX, len: 1, writable: true }), Err(Error::BadBuffer));
        assert_eq!(queue.post(&mut memory, Buffer { addr: u64::MAX - 1, len: 1, writable: true }).map(|_| ()), Ok(()));
        assert_eq!(queue.held(), 1);
        assert_eq!(device.next(&memory).map(|d| d.0), Some(0));
        assert_eq!(device.next(&memory), None);
    }

    #[test]
    fn indices_wrap_past_65535() {
        for (size, rounds) in [(1u16, 66_000u32), (4, 70_000), (8, 66_000), (256, 66_000)] {
            wrap(size, rounds);
        }
    }

    /// Keeps up to `size` buffers out, returning the oldest each round once
    /// the queue is full, past every index wrap.
    fn wrap(size: u16, rounds: u32) {
        let (mut queue, mut memory, mut device) = setup(size);
        let mut out = std::collections::VecDeque::new();
        for round in 0..rounds {
            let buffer = Buffer { addr: 0x1000 + u64::from(round % 7), len: 1 + round % 100, writable: round % 3 != 0 };
            let id = queue.post(&mut memory, buffer).unwrap();
            let (seen, addr, len, flags, next) = device.next(&memory).unwrap();
            assert_eq!((seen, addr, len, flags, next), (id, buffer.addr, buffer.len, if buffer.writable { 2 } else { 0 }, 0));
            out.push_back((id, buffer));
            if out.len() == usize::from(size) {
                let (id, buffer) = out.pop_front().unwrap();
                device.give_back(&mut memory, u32::from(id), buffer.len / 2);
                let written = if buffer.writable { buffer.len / 2 } else { 0 };
                assert_eq!(queue.take(&memory), Ok(Some(Used { id, buffer, written })));
            }
        }
        assert_eq!(queue.held(), out.len() as u16);
    }

    #[test]
    fn one_buffer_at_a_time_wraps_too() {
        let (mut queue, mut memory, mut device) = setup(4);
        for round in 0..70_000u32 {
            let buffer = Buffer { addr: 0x1000 + u64::from(round % 7), len: 1 + round % 100, writable: round % 2 == 0 };
            let id = queue.post(&mut memory, buffer).unwrap();
            let (seen, addr, len, flags, _) = device.next(&memory).unwrap();
            assert_eq!((seen, addr, len, flags & 2 != 0), (id, buffer.addr, buffer.len, buffer.writable));
            device.give_back(&mut memory, u32::from(id), buffer.len / 2);
            let used = queue.take(&memory).unwrap().unwrap();
            let written = if buffer.writable { buffer.len / 2 } else { 0 };
            assert_eq!(used, Used { id, buffer, written });
        }
        assert_eq!(queue.held(), 0);
        assert_eq!(queue.take(&memory), Ok(None));
    }

    /// A device that breaks a rule poisons the queue, which then takes and
    /// gives nothing.
    fn poisoned_by(break_it: impl Fn(&mut Bytes, &mut Device)) {
        let (mut queue, mut memory, mut device) = setup(4);
        queue.post(&mut memory, RX).unwrap();
        queue.post(&mut memory, TX).unwrap();
        device.next(&memory).unwrap();
        device.next(&memory).unwrap();
        break_it(&mut memory, &mut device);
        assert_eq!(queue.take(&memory), Err(Error::DeviceFault));
        assert!(queue.is_poisoned());
        assert_eq!(queue.take(&memory), Err(Error::Poisoned));
        assert_eq!(queue.post(&mut memory, RX), Err(Error::Poisoned));
    }

    #[test]
    fn a_device_that_breaks_the_rules_poisons_the_queue() {
        // A descriptor out of range.
        poisoned_by(|m, d| d.give_back(m, 4, 0));
        poisoned_by(|m, d| d.give_back(m, 0x1_0000, 0));
        poisoned_by(|m, d| d.give_back(m, u32::MAX, 0));
        // A descriptor never handed over.
        poisoned_by(|m, d| d.give_back(m, 3, 0));
        // More written than the buffer holds.
        poisoned_by(|m, d| d.give_back(m, 0, RX.len + 1));
        poisoned_by(|m, d| d.give_back(m, 0, u32::MAX));
        // More entries than buffers held, and an index moved backwards.
        poisoned_by(|m, d| {
            d.give_back(m, 0, 0);
            d.give_back(m, 1, 0);
            d.give_back(m, 1, 0);
        });
        poisoned_by(|m, d| {
            let used = d.used_base();
            m.write_u16(used + 2, u16::MAX);
        });
    }

    #[test]
    fn the_largest_queue_refuses_a_descriptor_one_past_its_end() {
        let (mut queue, mut memory, mut device) = setup(256);
        queue.post(&mut memory, RX).unwrap();
        device.next(&memory).unwrap();
        device.give_back(&mut memory, 256, 0);
        assert_eq!(queue.take(&memory), Err(Error::DeviceFault));
    }

    #[test]
    fn a_descriptor_is_written_whole_over_whatever_was_there() {
        let (mut queue, mut memory, mut device) = setup(4);
        memory.0[..64].fill(0xff);
        queue.post(&mut memory, TX).unwrap();
        assert_eq!(device.next(&memory), Some((0, TX.addr, TX.len, 0, 0)));
    }

    #[test]
    fn a_buffer_given_back_twice_poisons_the_queue() {
        let (mut queue, mut memory, mut device) = setup(4);
        queue.post(&mut memory, RX).unwrap();
        queue.post(&mut memory, RX).unwrap();
        device.next(&memory).unwrap();
        device.next(&memory).unwrap();
        device.give_back(&mut memory, 0, 1);
        device.give_back(&mut memory, 0, 1);
        assert_eq!(queue.take(&memory).unwrap().map(|u| u.id), Some(0));
        assert_eq!(queue.take(&memory), Err(Error::DeviceFault));
    }

    #[test]
    fn a_full_write_is_allowed_and_a_read_only_length_is_ignored() {
        let (mut queue, mut memory, mut device) = setup(2);
        queue.post(&mut memory, RX).unwrap();
        queue.post(&mut memory, TX).unwrap();
        device.next(&memory).unwrap();
        device.next(&memory).unwrap();
        device.give_back(&mut memory, 0, RX.len);
        device.give_back(&mut memory, 1, u32::MAX);
        assert_eq!(queue.take(&memory).unwrap().unwrap().written, RX.len);
        assert_eq!(queue.take(&memory).unwrap().unwrap().written, 0);
        assert!(!queue.is_poisoned());
    }
}
