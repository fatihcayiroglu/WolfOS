//! The xHCI controller's register pages and the memory it shares with its
//! driver: what the proofs' driver (`xhci_smoke`) and the desktop's USB host
//! (`usb_host`) have in common. One controller, boot CPU only.

use core::sync::atomic::{Ordering, fence};

use crate::pci::{PciAddress, config_read_u32};
use crate::qemu_pci_write::config_write_u16;
use crate::xhci_layout::{self as layout, Capabilities, PAGE_BYTES, TRB_BYTES, Trb};
use crate::pmm;

/// Register, runtime and doorbell pages; distinct from every other driver's slot.
pub(crate) const REGISTER_SLOT: u64 = 0x0000_4000_001c_0000;
pub(crate) const RUNTIME_SLOT: u64 = REGISTER_SLOT + PAGE_BYTES as u64;
pub(crate) const DOORBELL_SLOT: u64 = REGISTER_SLOT + 2 * PAGE_BYTES as u64;
pub(crate) const PCI_COMMAND: u8 = 0x04;
pub(crate) const COMMAND_MEMORY: u16 = 1 << 1;
pub(crate) const COMMAND_BUS_MASTER: u16 = 1 << 2;
pub(crate) const COMMAND_INTX_DISABLE: u16 = 1 << 10;
pub(crate) const XHCI_CLASS: u32 = 0x0c_03_30;
/// The largest register window accepted from the capability registers.
pub(crate) const WINDOW: usize = 0x1_0000;
pub(crate) const WAIT_SPINS: u64 = 50_000_000;

pub(crate) fn page_of(offset: usize) -> u64 {
    (offset & !(PAGE_BYTES - 1)) as u64
}

/// The three mapped register pages, addressed by BAR offset.
#[derive(Clone, Copy)]
pub(crate) struct Regs {
    pub(crate) cap_length: usize,
    pub(crate) runtime: usize,
    pub(crate) doorbell: usize,
}

impl Regs {
    pub(crate) fn at(slot: u64, page_offset: usize) -> u64 {
        slot + (page_offset % PAGE_BYTES) as u64
    }

    pub(crate) fn cap(offset: usize) -> u32 {
        // SAFETY: the first register page stays mapped uncached for the
        // whole session and every offset read through here is below a page.
        unsafe { (Self::at(REGISTER_SLOT, offset) as *const u32).read_volatile() }
    }

    pub(crate) fn cap_write(offset: usize, value: u32) {
        // SAFETY: as in `cap`.
        unsafe { (Self::at(REGISTER_SLOT, offset) as *mut u32).write_volatile(value) }
    }

    pub(crate) fn op(self, offset: usize) -> u32 {
        Self::cap(self.cap_length + offset)
    }

    pub(crate) fn op_write(self, offset: usize, value: u32) {
        Self::cap_write(self.cap_length + offset, value)
    }

    pub(crate) fn op_write64(self, offset: usize, value: u64) {
        // Low half first: QEMU latches CRCR and the ring pointers on the
        // high half.
        self.op_write(offset, value as u32);
        self.op_write(offset + 4, (value >> 32) as u32);
    }

    #[cfg(any(test, feature = "xhci-smoke"))]
    pub(crate) fn op_read64(self, offset: usize) -> u64 {
        u64::from(self.op(offset)) | (u64::from(self.op(offset + 4)) << 32)
    }

    pub(crate) fn interrupter(self, offset: usize) -> u64 {
        Self::at(
            RUNTIME_SLOT,
            self.runtime + layout::RT_INTERRUPTER0 + offset,
        )
    }

    #[cfg(any(test, feature = "xhci-smoke"))]
    pub(crate) fn ir(self, offset: usize) -> u32 {
        // SAFETY: interrupter 0 lies inside the mapped runtime page
        // (checked before mapping).
        unsafe { (self.interrupter(offset) as *const u32).read_volatile() }
    }

    pub(crate) fn ir_write(self, offset: usize, value: u32) {
        // SAFETY: as in `ir`.
        unsafe { (self.interrupter(offset) as *mut u32).write_volatile(value) }
    }

    pub(crate) fn ir_write64(self, offset: usize, value: u64) {
        self.ir_write(offset, value as u32);
        self.ir_write(offset + 4, (value >> 32) as u32);
    }

    #[cfg(any(test, feature = "xhci-smoke"))]
    pub(crate) fn ir_read64(self, offset: usize) -> u64 {
        u64::from(self.ir(offset)) | (u64::from(self.ir(offset + 4)) << 32)
    }

    pub(crate) fn ring_command_doorbell(self) {
        // Ring entries are ordinary stores to write-back memory; the fence
        // keeps them ahead of the uncached doorbell store.
        fence(Ordering::SeqCst);
        // SAFETY: doorbell 0 lies inside the mapped doorbell page.
        unsafe { (Self::at(DOORBELL_SLOT, self.doorbell) as *mut u32).write_volatile(0) }
    }

    /// Ring the doorbell of `slot` for endpoint `target` (DCI).
    pub(crate) fn ring_doorbell(self, slot: u8, target: u8) {
        fence(Ordering::SeqCst);
        let at = Self::at(DOORBELL_SLOT, self.doorbell + 4 * usize::from(slot));
        // SAFETY: `run` checked every enabled slot's doorbell lies inside
        // the mapped doorbell page.
        unsafe { (at as *mut u32).write_volatile(u32::from(target)) }
    }

    pub(crate) fn usbsts(self) -> u32 {
        self.op(layout::OP_USBSTS)
    }

    /// The running count of microframes (xHCI 5.5.1), 14 bits.
    #[cfg(any(feature = "usb-audio-smoke", bluetooth, protected_desktop))]
    pub(crate) fn mfindex(self) -> u16 {
        // SAFETY: the runtime page is mapped, and its two callers checked
        // that its first register lies in the same page.
        unsafe { (Self::at(RUNTIME_SLOT, self.runtime) as *const u32).read_volatile() as u16 & 0x3fff }
    }

    pub(crate) fn portsc(self, caps: &Capabilities, port: u8) -> u32 {
        Self::cap(caps.port_register(port))
    }

    pub(crate) fn portsc_write(self, caps: &Capabilities, port: u8, value: u32) {
        Self::cap_write(caps.port_register(port), value)
    }
}

pub(crate) fn wait(done: impl Fn() -> bool) -> bool {
    wait_for(WAIT_SPINS, done)
}

pub(crate) fn wait_for(spins: u64, done: impl Fn() -> bool) -> bool {
    for _ in 0..spins {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

pub(crate) fn stop_and_reset(regs: Regs) -> Result<(), &'static str> {
    let command = regs.op(layout::OP_USBCMD);
    regs.op_write(
        layout::OP_USBCMD,
        command & !(layout::USBCMD_RS | layout::USBCMD_INTE),
    );
    if !wait(|| regs.usbsts() & layout::USBSTS_HCH != 0) {
        return Err("halt_timeout");
    }
    regs.op_write(layout::OP_USBCMD, layout::USBCMD_HCRST);
    if !wait(|| {
        regs.op(layout::OP_USBCMD) & layout::USBCMD_HCRST == 0
            && regs.usbsts() & layout::USBSTS_CNR == 0
    }) {
        return Err("reset_timeout");
    }
    Ok(())
}

/// Halt and reset the controller and stop it mastering the bus, whatever
/// its driver reached.
pub(crate) fn quiesce(function: PciAddress, original_command: u16, regs: Option<Regs>) -> bool {
    let stopped = regs.is_none_or(|regs| stop_and_reset(regs).is_ok());
    let command = original_command & !COMMAND_BUS_MASTER;
    config_write_u16(function, PCI_COMMAND, command);
    stopped && (config_read_u32(function, PCI_COMMAND) as u16) == command
}

/// Kernel-owned frames for the controller's array, contexts and rings, reached
/// through the HHDM.
pub(crate) struct Frames<const N: usize> {
    pub(crate) phys: [u64; N],
    /// Where the controller finds each frame: its physical address, or the
    /// address a remapping unit translates to it.
    pub(crate) dma: [u64; N],
    count: usize,
    hhdm: u64,
}

impl<const N: usize> Frames<N> {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self {
            phys: [0; N],
            dma: [0; N],
            count: 0,
            hhdm,
        };
        while frames.count < N {
            let Some(frame) = pmm::allocate_frame() else {
                frames.release();
                return None;
            };
            frames.phys[frames.count] = frame;
            frames.dma[frames.count] = frame;
            frames.count += 1;
            frames.page(frames.count - 1).fill(0);
        }
        Some(frames)
    }

    pub(crate) fn page(&self, role: usize) -> &'static mut [u8; PAGE_BYTES] {
        // SAFETY: the frame was allocated for this driver and is mapped by
        // the HHDM; callers never hold two references to one role at once.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; PAGE_BYTES]) }
    }

    /// The controller's address of a TRB, as events name it.
    pub(crate) fn trb_address(&self, role: usize, index: u16) -> u64 {
        self.dma[role] + u64::from(index) * TRB_BYTES as u64
    }

    pub(crate) fn trb_entry(&self, role: usize, index: u16) -> u64 {
        self.hhdm + self.phys[role] + u64::from(index) * TRB_BYTES as u64
    }

    pub(crate) fn write_trb(&self, role: usize, index: u16, trb: Trb) {
        let entry = self.trb_entry(role, index) as *mut u32;
        let words = trb.words();
        // Control (with the cycle bit) last, so the controller never sees a
        // valid cycle bit over a half-written TRB.
        for (word_index, word) in words.iter().enumerate().take(3) {
            // SAFETY: the TRB lies inside this frame.
            unsafe { entry.add(word_index).write_volatile(*word) };
        }
        fence(Ordering::Release);
        // SAFETY: as above.
        unsafe { entry.add(3).write_volatile(words[3]) };
    }

    pub(crate) fn read_trb(&self, role: usize, index: u16) -> Trb {
        let entry = self.trb_entry(role, index) as *const u32;
        let mut words = [0u32; 4];
        // Control first: it carries the cycle bit that hands the TRB over.
        // SAFETY: the TRB lies inside this frame.
        words[3] = unsafe { entry.add(3).read_volatile() };
        fence(Ordering::Acquire);
        for (word_index, word) in words.iter_mut().enumerate().take(3) {
            // SAFETY: as above.
            *word = unsafe { entry.add(word_index).read_volatile() };
        }
        Trb::from_words(words)
    }

    pub(crate) fn write_words(&self, role: usize, index: u16, words: [u32; 4]) {
        self.write_trb(role, index, Trb::from_words(words));
    }

    pub(crate) fn write_u64(&self, role: usize, offset: usize, value: u64) {
        // SAFETY: the offset lies inside this frame (callers pass a slot
        // index below 256, so at most 2 KiB).
        unsafe { ((self.hhdm + self.phys[role] + offset as u64) as *mut u64).write_volatile(value) }
    }

    pub(crate) fn read_u32(&self, role: usize, index: usize) -> u32 {
        // SAFETY: callers read context dwords inside this frame.
        unsafe {
            ((self.hhdm + self.phys[role]) as *const u32)
                .add(index)
                .read_volatile()
        }
    }

    pub(crate) fn write_u32s(&self, role: usize, words: &[u32]) {
        let base = (self.hhdm + self.phys[role]) as *mut u32;
        for (index, word) in words.iter().enumerate() {
            // SAFETY: the input context is far smaller than a frame.
            unsafe { base.add(index).write_volatile(*word) };
        }
    }

    pub(crate) fn release(&mut self) -> bool {
        let mut released = true;
        while self.count > 0 {
            self.count -= 1;
            released &= pmm::free_frame(self.phys[self.count]).is_ok();
        }
        released
    }
}
