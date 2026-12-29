//! QEMU proof of WolfOS's native NVMe driver core.
//!
//! The BSP, with interrupts disabled, finds the single NVM Express function
//! (class 01:08:02) on bus 0, maps its register and doorbell pages, resets
//! the controller (firmware may have left it running), builds admin queues
//! in kernel-owned frames and enables it. It then identifies the controller
//! and namespace 1, creates one polled I/O queue pair and:
//!
//! - reads the first and the last page of the namespace and compares them
//!   with patterns the host validator wrote into the disk image,
//! - writes a pattern to the second page, flushes, and reads it back,
//! - submits four commands before one doorbell write and reaps their
//!   completions in whatever order they arrive,
//! - reads one LBA past the namespace and requires LBA Out of Range with no
//!   data transferred,
//! - reads enough times to wrap the I/O completion ring twice.
//!
//! It then deletes the I/O queues, performs a normal shutdown, disables the
//! controller, clears bus mastering, unmaps both pages and returns every
//! frame. After QEMU exits the validator checks the disk image itself: the
//! written page holds the pattern and nothing else changed.
//!
//! This is a proof flavor, not production binding: DMA goes to kernel frames
//! without an IOMMU domain, so `driver_security::native_binding_available`
//! stays false. Completions are polled; one command is in flight except in
//! the batch.
//!
//! The NVMe MSI-X flavor (`nvme_msix_ap_smoke`) reuses the queue, frame and
//! register code here, with completions reaped by an AP's interrupt handler.

// Shared with the MSI-X flavor, which does not use the polled proof itself.

use core::sync::atomic::{Ordering, fence};
// Only the polled session below maps the controller; the IOMMU and MSI-X
// proofs bring their own.
#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
use limine::memmap::Entry;

#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::nvme_layout::{
    self as layout, Command, Completion, LayoutError, NamespaceIdentity, PAGE_BYTES, QueuePair,
};
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
use crate::nvme_layout::ControllerIdentity;
use crate::patience::Patience;
use crate::pci::{PciAddress, config_read_u32};
#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
use crate::pci::{self, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::pmm;
#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
use crate::serial;

/// Register page and doorbell page; distinct from every other proof slot.
pub(crate) const REGISTER_SLOT: u64 = 0x0000_4000_0018_0000;
pub(crate) const DOORBELL_SLOT: u64 = REGISTER_SLOT + PAGE_BYTES as u64;
pub(crate) const NVME_CLASS: u32 = 0x01_08_02;
pub(crate) const PCI_COMMAND: u8 = 0x04;
pub(crate) const COMMAND_MEMORY: u16 = 1 << 1;
pub(crate) const COMMAND_BUS_MASTER: u16 = 1 << 2;
pub(crate) const COMMAND_INTX_DISABLE: u16 = 1 << 10;
pub(crate) const ADMIN_ENTRIES: u16 = 8;
pub(crate) const IO_ENTRIES: u16 = 16;
pub(crate) const IO_QID: u16 = 1;
pub(crate) const NSID: u32 = 1;
/// Pages the namespace must hold: first, written, and last.
pub(crate) const MIN_PAGES: u64 = 3;
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
const BATCH: usize = 4;
/// Reads that wrap the 16-entry I/O completion ring at least twice.
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub(crate) const RING_READS: usize = 2 * IO_ENTRIES as usize + 3;
/// Spins per wait. QEMU completes commands in its main loop, so the polling
/// CPU only waits for another host thread.
pub(crate) const WAIT_SPINS: u64 = 400_000_000;
pub(crate) const FATAL_CHECK_EVERY: u64 = 1 << 16;
#[cfg(not(nvme_desktop))]
pub(crate) const MARK: u8 = 0xee;

/// Frame roles.
pub(crate) const ASQ: usize = 0;
pub(crate) const ACQ: usize = 1;
pub(crate) const IOSQ: usize = 2;
pub(crate) const IOCQ: usize = 3;
pub(crate) const IDENTIFY: usize = 4;
pub(crate) const DATA_A: usize = 5;
pub(crate) const DATA_B: usize = 6;
#[cfg(any(
    test,
    feature = "nvme-driver-smoke",
    nvme_translated,
    feature = "nvme-msix-ap-smoke",
    feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke",
))]
pub(crate) const DATA_C: usize = 7;
#[cfg(not(nvme_desktop))]
pub(crate) const FRAMES: usize = 8;
/// The desktop has several commands under way: three more pages for reads and
/// three for writes, no page for both.
#[cfg(nvme_desktop)]
pub(crate) const MORE_IN: usize = 8;
#[cfg(nvme_desktop)]
pub(crate) const MORE_OUT: usize = 11;
#[cfg(nvme_desktop)]
pub(crate) const FRAMES: usize = 14;

#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_NVME_ERROR reason={}\n", reason));
    false
}

#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
fn none<T>(reason: &str) -> Option<T> {
    fail(reason);
    None
}

/// The controller's register page and doorbell page.
#[derive(Clone, Copy)]
pub(crate) struct Regs {
    pub(crate) stride: usize,
}

impl Regs {
    fn address(offset: usize) -> u64 {
        if offset < PAGE_BYTES {
            REGISTER_SLOT + offset as u64
        } else {
            DOORBELL_SLOT + (offset - PAGE_BYTES) as u64
        }
    }

    pub(crate) fn read32(offset: usize) -> u32 {
        // SAFETY: both slots are mapped uncached for the whole proof and
        // the offsets stay inside them (checked by `Capabilities::check`).
        unsafe { (Self::address(offset) as *const u32).read_volatile() }
    }

    pub(crate) fn write32(offset: usize, value: u32) {
        // SAFETY: as in `read32`.
        unsafe { (Self::address(offset) as *mut u32).write_volatile(value) }
    }

    pub(crate) fn read64(offset: usize) -> u64 {
        u64::from(Self::read32(offset)) | (u64::from(Self::read32(offset + 4)) << 32)
    }

    pub(crate) fn write64(offset: usize, value: u64) {
        Self::write32(offset, value as u32);
        Self::write32(offset + 4, (value >> 32) as u32);
    }

    pub(crate) fn csts() -> u32 {
        Self::read32(layout::REG_CSTS)
    }

    pub(crate) fn ring_submission(self, qid: u16, tail: u16) {
        // Entries are ordinary stores to write-back memory; the fence keeps
        // them ahead of the uncached doorbell store.
        fence(Ordering::SeqCst);
        Self::write32(
            layout::submission_doorbell(qid, self.stride),
            u32::from(tail),
        );
    }

    pub(crate) fn ring_completion(self, qid: u16, head: u16) {
        Self::write32(
            layout::completion_doorbell(qid, self.stride),
            u32::from(head),
        );
    }
}

/// Wait for `done` on CSTS; None if the controller reports a fatal status
/// first or the wait runs out.
pub(crate) fn wait_status(done: impl Fn(u32) -> bool) -> Option<u32> {
    let mut patience = Patience::new(WAIT_SPINS / 64);
    while patience.more() {
        let csts = Regs::csts();
        if done(csts) {
            return Some(csts);
        }
        if layout::fatal(csts) {
            return None;
        }
        core::hint::spin_loop();
    }
    None
}

/// Kernel-owned frames for queues and buffers, reached through the HHDM.
pub(crate) struct Frames {
    pub(crate) phys: [u64; FRAMES],
    /// The address the controller uses for each frame. Equal to `phys`
    /// unless an IOMMU domain translates the function's DMA.
    pub(crate) dma: [u64; FRAMES],
    count: usize,
    pub(crate) hhdm: u64,
}

impl Frames {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self {
            phys: [0; FRAMES],
            dma: [0; FRAMES],
            count: 0,
            hhdm,
        };
        while frames.count < FRAMES {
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
        // SAFETY: the frame was allocated for this proof and is mapped by
        // the HHDM; callers never hold two references to one role at once.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; PAGE_BYTES]) }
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

/// One submission/completion queue pair in its two frames.
pub(crate) struct Queue {
    pub(crate) qid: u16,
    sq: u64,
    cq: u64,
    pub(crate) pair: QueuePair,
    next_cid: u16,
    pub(crate) commands: u64,
    /// Called by `execute` after each completion with the number of
    /// commands submitted so far. A proof that also takes this queue's
    /// interrupt uses it to wait for each command's message before the
    /// next command can raise another. `None` for polled-only queues.
    pub(crate) settle: Option<fn(u64) -> Result<(), &'static str>>,
}

impl Queue {
    pub(crate) fn new(qid: u16, frames: &Frames, sq: usize, cq: usize, entries: u16) -> Self {
        Self {
            qid,
            sq: frames.hhdm + frames.phys[sq],
            cq: frames.hhdm + frames.phys[cq],
            pair: QueuePair::new(entries),
            next_cid: 1,
            commands: 0,
            settle: None,
        }
    }

    pub(crate) fn cid(&mut self) -> u16 {
        let cid = self.next_cid;
        self.next_cid = self.next_cid.wrapping_add(1).max(1);
        cid
    }

    /// Place one command; the doorbell is written by `ring`.
    pub(crate) fn push(&mut self, command: Command) -> Result<u16, &'static str> {
        let (slot, tail) = self.pair.submit().ok_or("queue_full")?;
        let entry = (self.sq + u64::from(slot) * layout::SQ_ENTRY_BYTES as u64) as *mut u32;
        for (index, dword) in command.0.iter().enumerate() {
            // SAFETY: `slot` is inside the queue frame this queue owns.
            unsafe { entry.add(index).write_volatile(*dword) };
        }
        self.commands += 1;
        Ok(tail)
    }

    /// A completion entry is waiting at the head, not yet reaped: after a
    /// time-out, the device finished the command late.
    #[cfg(feature = "nvme-fault-smoke")]
    pub(crate) fn pending(&self) -> bool {
        let entry = self.cq + u64::from(self.pair.cq_head) * layout::CQ_ENTRY_BYTES as u64;
        // SAFETY: the entry is inside the completion frame.
        let dw3 = unsafe { ((entry + 12) as *const u32).read_volatile() };
        self.pair.is_new(dw3 & (1 << 16) != 0)
    }

    /// The next completion, if there is one, its slot handed back.
    pub(crate) fn take(&mut self, regs: Regs) -> Result<Option<Completion>, &'static str> {
        let entry = self.cq + u64::from(self.pair.cq_head) * layout::CQ_ENTRY_BYTES as u64;
        // SAFETY: the entry is inside the completion frame.
        let dw3 = unsafe { ((entry + 12) as *const u32).read_volatile() };
        if !self.pair.is_new(dw3 & (1 << 16) != 0) {
            return Ok(None);
        }
        fence(Ordering::Acquire);
        let mut bytes = [0u8; layout::CQ_ENTRY_BYTES];
        for (index, chunk) in bytes.chunks_exact_mut(4).enumerate() {
            // SAFETY: as above.
            let dword = unsafe { ((entry + 4 * index as u64) as *const u32).read_volatile() };
            chunk.copy_from_slice(&dword.to_le_bytes());
        }
        let completion = Completion::parse(&bytes);
        if completion.sq_id != self.qid {
            return Err("completion_for_other_queue");
        }
        let head = self.pair.consume(completion).ok_or("completion_sq_head_out_of_range")?;
        regs.ring_completion(self.qid, head);
        Ok(Some(completion))
    }

    /// Wait for the next completion and hand its slot back.
    pub(crate) fn reap(&mut self, regs: Regs) -> Result<Completion, &'static str> {
        let (mut patience, mut spin) = (Patience::new(WAIT_SPINS), 0u64);
        while patience.more() {
            if let Some(completion) = self.take(regs)? {
                return Ok(completion);
            }
            if spin % FATAL_CHECK_EVERY == 0 && layout::fatal(Regs::csts()) {
                return Err("controller_fatal_status");
            }
            spin += 1;
            #[cfg(protected_desktop)]
            crate::desktop_session::keep_sounding();
            core::hint::spin_loop();
        }
        Err("command_timeout")
    }

    /// Submit one command and wait for its completion.
    pub(crate) fn execute(
        &mut self,
        regs: Regs,
        build: impl FnOnce(u16) -> Command,
    ) -> Result<Completion, &'static str> {
        let cid = self.cid();
        let tail = self.push(build(cid))?;
        regs.ring_submission(self.qid, tail);
        let completion = self.reap(regs)?;
        if completion.cid != cid {
            return Err("completion_for_other_command");
        }
        if let Some(settle) = self.settle {
            settle(self.commands)?;
        }
        Ok(completion)
    }

    pub(crate) fn require(
        &mut self,
        regs: Regs,
        what: &'static str,
        build: impl FnOnce(u16) -> Command,
    ) -> Result<(), &'static str> {
        if self.execute(regs, build)?.succeeded() {
            Ok(())
        } else {
            Err(what)
        }
    }
}

#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub(crate) struct Evidence {
    pub(crate) version: u32,
    pub(crate) controller: ControllerIdentity,
    pub(crate) namespace: NamespaceIdentity,
    /// Printed by the polled proof's namespace line.
    #[cfg(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke"))]
    pub(crate) blocks_per_page: u32,
    pub(crate) tail_lba: u64,
    pub(crate) write_lba: u64,
    pub(crate) out_of_range_status: u16,
    pub(crate) admin_commands: u64,
    pub(crate) io_commands: u64,
    pub(crate) io_wraps: u32,
    pub(crate) shutdown: bool,
}

pub(crate) fn layout_error(error: LayoutError) -> &'static str {
    error.reason()
}

/// Read one page at `lba` into `role` and compare it with the pattern for
/// `tag` and the LBA.
#[allow(clippy::too_many_arguments)]
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
fn read_and_check(
    io: &mut Queue,
    regs: Regs,
    frames: &Frames,
    role: usize,
    lba: u64,
    blocks: u32,
    tag: &[u8; 16],
    what: &'static str,
) -> Result<(), &'static str> {
    frames.page(role).fill(MARK);
    io.require(regs, what, |cid| {
        layout::transfer(layout::NVM_READ, cid, NSID, frames.dma[role], lba, blocks)
    })?;
    check_pattern(frames, role, lba, tag, what)
}

#[cfg(any(
    test,
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    all(nvme_translated, not(nvme_desktop)),
    feature = "nvme-msix-ap-smoke",
))]
pub(crate) fn check_pattern(
    frames: &Frames,
    role: usize,
    lba: u64,
    tag: &[u8; 16],
    what: &'static str,
) -> Result<(), &'static str> {
    let mut expected = [0u8; PAGE_BYTES];
    layout::pattern(tag, lba, &mut expected);
    if frames.page(role)[..] == expected[..] {
        Ok(())
    } else {
        Err(what)
    }
}

/// A reset, enabled and identified controller with its admin queue.
/// The version and identity are kept for the proofs that report them, and
/// the blocks per page for the proofs that size their own transfers; the
/// block-device proofs use the queues and namespace only.
pub(crate) struct Controller {
    pub(crate) regs: Regs,
    #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
    pub(crate) version: u32,
    pub(crate) admin: Queue,
    #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
    pub(crate) controller: ControllerIdentity,
    pub(crate) namespace: NamespaceIdentity,
    #[cfg(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke", all(nvme_translated, not(nvme_desktop)), feature = "nvme-msix-ap-smoke"))]
    pub(crate) blocks: u32,
}

/// Reset whatever firmware left running, build the admin queues in
/// `frames`, enable the controller and identify it and namespace 1.
/// `mask_pin` masks pin-based vector 0 through INTMS for polled use; with
/// MSI-X enabled that register must not be written.
pub(crate) fn bring_up(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    mask_pin: bool,
    settle: Option<fn(u64) -> Result<(), &'static str>>,
) -> Result<Controller, &'static str> {
    let caps = layout::decode_capabilities(Regs::read64(layout::REG_CAP));
    caps.check(u32::from(IO_ENTRIES), IO_QID)
        .map_err(layout_error)?;
    let regs = Regs {
        stride: caps.doorbell_stride,
    };
    #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
    let version = Regs::read32(layout::REG_VS);

    // Reset whatever firmware left running before pointing the controller
    // at new queues.
    *controller_was_enabled = Regs::read32(layout::REG_CC) & layout::CC_EN != 0;
    Regs::write32(layout::REG_CC, 0);
    wait_status(|csts| !layout::ready(csts)).ok_or("reset_timeout")?;

    Regs::write32(
        layout::REG_AQA,
        layout::admin_queue_attributes(u32::from(ADMIN_ENTRIES)),
    );
    Regs::write64(layout::REG_ASQ, frames.dma[ASQ]);
    Regs::write64(layout::REG_ACQ, frames.dma[ACQ]);
    if Regs::read64(layout::REG_ASQ) != frames.dma[ASQ]
        || Regs::read64(layout::REG_ACQ) != frames.dma[ACQ]
    {
        return Err("admin_queue_readback");
    }
    if mask_pin {
        // Pin-based vector 0 stays masked: completions are polled.
        Regs::write32(layout::REG_INTMS, 1);
    }
    Regs::write32(layout::REG_CC, layout::enable_configuration());
    wait_status(layout::ready).ok_or("enable_timeout")?;

    let mut admin = Queue::new(0, frames, ASQ, ACQ, ADMIN_ENTRIES);
    admin.settle = settle;
    let identify = frames.dma[IDENTIFY];
    admin.require(regs, "identify_controller_failed", |cid| {
        layout::identify(cid, 0, layout::CNS_CONTROLLER, identify)
    })?;
    // Every flavor refuses a malformed identify page; only the reporting
    // proofs keep what it says.
    #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
    let controller = layout::parse_controller(frames.page(IDENTIFY)).map_err(layout_error)?;
    #[cfg(not(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop)))))]
    layout::parse_controller(frames.page(IDENTIFY)).map_err(layout_error)?;
    frames.page(IDENTIFY).fill(0);
    admin.require(regs, "identify_namespace_failed", |cid| {
        layout::identify(cid, NSID, layout::CNS_NAMESPACE, identify)
    })?;
    let namespace = layout::parse_namespace(frames.page(IDENTIFY)).map_err(layout_error)?;
    // Every flavor refuses a namespace whose blocks cannot fill the pages.
    #[cfg(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke", all(nvme_translated, not(nvme_desktop)), feature = "nvme-msix-ap-smoke"))]
    let blocks = namespace.blocks_per_page(MIN_PAGES).map_err(layout_error)?;
    #[cfg(not(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke", all(nvme_translated, not(nvme_desktop)), feature = "nvme-msix-ap-smoke")))]
    namespace.blocks_per_page(MIN_PAGES).map_err(layout_error)?;
    Ok(Controller {
        regs,
        #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
        version,
        admin,
        #[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
        controller,
        namespace,
        #[cfg(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke", all(nvme_translated, not(nvme_desktop)), feature = "nvme-msix-ap-smoke"))]
        blocks,
    })
}

/// Delete I/O queue `IO_QID` and perform a normal shutdown.
pub(crate) fn delete_io_and_shut_down(admin: &mut Queue, regs: Regs) -> Result<(), &'static str> {
    admin.require(regs, "delete_io_sq_failed", |cid| {
        layout::delete_io_sq(cid, IO_QID)
    })?;
    admin.require(regs, "delete_io_cq_failed", |cid| {
        layout::delete_io_cq(cid, IO_QID)
    })?;
    Regs::write32(
        layout::REG_CC,
        layout::enable_configuration() | layout::CC_SHN_NORMAL,
    );
    if wait_status(layout::shutdown_complete).is_some() {
        Ok(())
    } else {
        Err("shutdown_timeout")
    }
}

/// A reset, enabled and identified controller with one polled I/O queue,
/// for the proofs that use the namespace as a block device.
#[cfg(any(nvme_desktop, feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke"))]
pub(crate) struct PolledController {
    pub(crate) regs: Regs,
    pub(crate) namespace: NamespaceIdentity,
    pub(crate) admin: Queue,
    pub(crate) io: Queue,
}

/// [`bring_up`] with pin-based vector 0 masked, then I/O queue `IO_QID`
/// created for polled completions.
#[cfg(any(nvme_desktop, feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke"))]
pub(crate) fn bring_up_polled(
    frames: &Frames,
    controller_was_enabled: &mut bool,
) -> Result<PolledController, &'static str> {
    let Controller {
        regs,
        mut admin,
        namespace,
        ..
    } = bring_up(frames, controller_was_enabled, true, None)?;
    let (iocq, iosq) = (frames.dma[IOCQ], frames.dma[IOSQ]);
    admin.require(regs, "create_io_cq_failed", |cid| {
        layout::create_io_cq(cid, IO_QID, u32::from(IO_ENTRIES), iocq, false, 0)
    })?;
    admin.require(regs, "create_io_sq_failed", |cid| {
        layout::create_io_sq(cid, IO_QID, u32::from(IO_ENTRIES), iosq, IO_QID)
    })?;
    let io = Queue::new(IO_QID, frames, IOSQ, IOCQ, IO_ENTRIES);
    Ok(PolledController {
        regs,
        namespace,
        admin,
        io,
    })
}

#[cfg(any(feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke", nvme_desktop))]
impl PolledController {
    /// Delete the I/O queues and perform a normal shutdown.
    pub(crate) fn shut_down(&mut self) -> Result<(), &'static str> {
        delete_io_and_shut_down(&mut self.admin, self.regs)
    }
}

#[cfg(any(test, feature = "nvme-driver-smoke"))]
fn run(frames: &Frames, controller_was_enabled: &mut bool) -> Result<Evidence, &'static str> {
    run_with(frames, controller_was_enabled, |_, _, _, _| Ok(()))
}

/// The polled proof. `extra` runs on the live I/O queue after every other
/// check passed and before the queues are deleted; it gets the queue, the
/// doorbells, the frames and the blocks per page.
#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub(crate) fn run_with(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    extra: impl FnOnce(&mut Queue, Regs, &Frames, u32) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let Controller {
        regs,
        version,
        mut admin,
        controller,
        namespace,
        blocks,
    } = bring_up(frames, controller_was_enabled, true, None)?;
    let (iocq, iosq) = (frames.dma[IOCQ], frames.dma[IOSQ]);
    admin.require(regs, "create_io_cq_failed", |cid| {
        layout::create_io_cq(cid, IO_QID, u32::from(IO_ENTRIES), iocq, false, 0)
    })?;
    admin.require(regs, "create_io_sq_failed", |cid| {
        layout::create_io_sq(cid, IO_QID, u32::from(IO_ENTRIES), iosq, IO_QID)
    })?;
    let mut io = Queue::new(IO_QID, frames, IOSQ, IOCQ, IO_ENTRIES);

    let per_page = u64::from(blocks);
    let tail_lba = namespace.size_blocks - per_page;
    let write_lba = per_page;
    read_and_check(
        &mut io,
        regs,
        frames,
        DATA_A,
        0,
        blocks,
        layout::TAG_FIRST,
        "first_page_mismatch",
    )?;
    read_and_check(
        &mut io,
        regs,
        frames,
        DATA_B,
        tail_lba,
        blocks,
        layout::TAG_LAST,
        "last_page_mismatch",
    )?;

    // Write, flush, then read back into a different frame.
    layout::pattern(layout::TAG_WRITE, write_lba, frames.page(DATA_C));
    io.require(regs, "write_failed", |cid| {
        layout::transfer(
            layout::NVM_WRITE,
            cid,
            NSID,
            frames.dma[DATA_C],
            write_lba,
            blocks,
        )
    })?;
    io.require(regs, "flush_failed", |cid| layout::flush(cid, NSID))?;
    read_and_check(
        &mut io,
        regs,
        frames,
        DATA_A,
        write_lba,
        blocks,
        layout::TAG_WRITE,
        "write_readback_mismatch",
    )?;

    // Four commands behind one doorbell write; completions in any order.
    frames.page(DATA_A).fill(MARK);
    frames.page(DATA_B).fill(MARK);
    frames.page(DATA_C).fill(MARK);
    let batch: [(u16, Command); BATCH] = {
        let a = io.cid();
        let b = io.cid();
        let f = io.cid();
        let c = io.cid();
        [
            (
                a,
                layout::transfer(layout::NVM_READ, a, NSID, frames.dma[DATA_A], 0, blocks),
            ),
            (
                b,
                layout::transfer(
                    layout::NVM_READ,
                    b,
                    NSID,
                    frames.dma[DATA_B],
                    tail_lba,
                    blocks,
                ),
            ),
            (f, layout::flush(f, NSID)),
            (
                c,
                layout::transfer(
                    layout::NVM_READ,
                    c,
                    NSID,
                    frames.dma[DATA_C],
                    write_lba,
                    blocks,
                ),
            ),
        ]
    };
    let mut tail = 0;
    for (_, command) in batch {
        tail = io.push(command)?;
    }
    regs.ring_submission(IO_QID, tail);
    let mut seen = [false; BATCH];
    for _ in 0..BATCH {
        let completion = io.reap(regs)?;
        let index = batch
            .iter()
            .position(|(cid, _)| *cid == completion.cid)
            .ok_or("batch_completion_unknown_cid")?;
        if core::mem::replace(&mut seen[index], true) {
            return Err("batch_completion_repeated");
        }
        if !completion.succeeded() {
            return Err("batch_command_failed");
        }
    }
    check_pattern(
        frames,
        DATA_A,
        0,
        layout::TAG_FIRST,
        "batch_first_page_mismatch",
    )?;
    check_pattern(
        frames,
        DATA_B,
        tail_lba,
        layout::TAG_LAST,
        "batch_last_page_mismatch",
    )?;
    check_pattern(
        frames,
        DATA_C,
        write_lba,
        layout::TAG_WRITE,
        "batch_written_page_mismatch",
    )?;

    // Past the end: refused, and nothing lands in the buffer.
    frames.page(DATA_B).fill(MARK);
    let refused = io.execute(regs, |cid| {
        layout::transfer(
            layout::NVM_READ,
            cid,
            NSID,
            frames.dma[DATA_B],
            namespace.size_blocks,
            blocks,
        )
    })?;
    if refused.status != layout::STATUS_LBA_OUT_OF_RANGE {
        return Err("out_of_range_not_refused");
    }
    if frames.page(DATA_B).iter().any(|byte| *byte != MARK) {
        return Err("out_of_range_transferred_data");
    }

    for _ in 0..RING_READS {
        read_and_check(
            &mut io,
            regs,
            frames,
            DATA_A,
            0,
            blocks,
            layout::TAG_FIRST,
            "ring_read_mismatch",
        )?;
    }
    if io.pair.wraps < 2 {
        return Err("io_ring_did_not_wrap");
    }
    extra(&mut io, regs, frames, blocks)?;

    delete_io_and_shut_down(&mut admin, regs)?;
    let shutdown = true;
    Ok(Evidence {
        version,
        controller,
        namespace,
        #[cfg(any(test, feature = "nvme-driver-smoke", feature = "nvme-fault-smoke"))]
        blocks_per_page: blocks,
        tail_lba,
        write_lba,
        out_of_range_status: refused.status,
        admin_commands: admin.commands,
        io_commands: io.commands,
        io_wraps: io.pair.wraps,
        shutdown,
    })
}

/// Disable the controller and stop it mastering the bus, whatever `run`
/// reached.
pub(crate) fn quiesce(function: PciAddress, original_command: u16) -> bool {
    Regs::write32(layout::REG_CC, 0);
    let disabled = wait_status(|csts| !layout::ready(csts)).is_some();
    let command = original_command & !COMMAND_BUS_MASTER;
    config_write_u16(function, PCI_COMMAND, command);
    disabled && (config_read_u32(function, PCI_COMMAND) as u16) == command
}

#[cfg(any(test, feature = "nvme-driver-smoke", all(nvme_translated, not(nvme_desktop))))]
pub(crate) fn text<'a>(field: &[u8], out: &'a mut [u8; 40]) -> &'a str {
    let len = layout::text_field(field, out);
    core::str::from_utf8(&out[..len]).unwrap_or("?")
}

/// Find, map and enable QEMU's single NVMe function, run `body` with the
/// controller's frames, then disable it, clear bus mastering, return the
/// frames and unmap the pages whatever `body` reached. Returns what `body`
/// produced and whether firmware had left the controller enabled, or None
/// after printing why.
///
/// BSP only, interrupts disabled, after the APs park.
#[cfg(any(
    test,
    feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke",
    feature = "nvme-driver-smoke", feature = "nvme-fault-smoke",
    feature = "nvme-wolffs-smoke",
))]
pub(crate) fn session<T>(
    hhdm: u64,
    entries: &[&Entry],
    body: impl FnOnce(&Frames, &mut bool) -> Result<T, &'static str>,
) -> Option<(T, bool)> {
    x86_64::instructions::interrupts::disable();
    let Some(function) = pci::qemu_single_class_on_bus0(NVME_CLASS) else {
        return none("no_single_nvme_function");
    };
    let config = config_snapshot(function);
    let dword = |at: usize| {
        u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]])
    };
    let (vendor, device) = (dword(0) as u16, (dword(0) >> 16) as u16);
    let original_command = dword(4) as u16;
    let bar_low = dword(0x10);
    // A 64-bit memory BAR, assigned and page aligned.
    if bar_low & 0x7 != 0b100 {
        return none("bar0_not_64bit_memory");
    }
    let bar0 = u64::from(bar_low & !0xf) | (u64::from(dword(0x14)) << 32);
    if bar0 == 0 || bar0 % PAGE_BYTES as u64 != 0 {
        return none("bar0_not_assigned");
    }
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        return none("invalid_cr3_or_hhdm");
    };
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, REGISTER_SLOT, bar0) {
        return none(reason);
    }
    if let Err(reason) = map_device_page(
        &mut mapper,
        hhdm,
        entries,
        DOORBELL_SLOT,
        bar0 + PAGE_BYTES as u64,
    ) {
        let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
        return none(reason);
    }
    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        let _ = unmap_device_page(&mut mapper, DOORBELL_SLOT, bar0 + PAGE_BYTES as u64);
        let _ = unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);
        return none("frame_allocation_failed");
    };

    serial::write_fmt(format_args!(
        "WOLFOS_NVME_BEGIN bdf={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} bar0={:#x} bus_master_was_on={}\n",
        function.bus,
        function.device,
        function.function,
        vendor,
        device,
        bar0,
        u8::from(original_command & COMMAND_BUS_MASTER != 0),
    ));

    // Memory decoding and bus mastering on, INTx off, for the proof only.
    config_write_u16(
        function,
        PCI_COMMAND,
        original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE,
    );
    let mut controller_was_enabled = false;
    let outcome = body(&frames, &mut controller_was_enabled);
    let quiesced = quiesce(function, original_command);
    // Frames go back only once the device can no longer master the bus;
    // otherwise they are kept, as a device still running may write them.
    let returned = quiesced && frames.release() && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_device_page(&mut mapper, DOORBELL_SLOT, bar0 + PAGE_BYTES as u64)
        & unmap_device_page(&mut mapper, REGISTER_SLOT, bar0);

    let evidence = match outcome {
        Ok(evidence) => evidence,
        Err(reason) => return none(reason),
    };
    if !quiesced {
        return none("controller_not_quiesced");
    }
    if !returned {
        return none("frames_not_returned");
    }
    if !unmapped {
        return none("unmap_failed");
    }
    Some((evidence, controller_was_enabled))
}

/// BSP only, interrupts disabled, after the APs park.
#[cfg(any(test, feature = "nvme-driver-smoke"))]
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((evidence, controller_was_enabled)) = session(hhdm, entries, run) else {
        return false;
    };
    let (mut model, mut serial_number, mut firmware) = ([0u8; 40], [0u8; 40], [0u8; 40]);
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IDENTIFY version={:#010x} pci_vendor={:#06x} subsystem_vendor={:#06x} serial=\"{}\" model=\"{}\" firmware=\"{}\" namespaces={} mdts={}\n",
        evidence.version,
        evidence.controller.vendor,
        evidence.controller.subsystem_vendor,
        text(&evidence.controller.serial, &mut serial_number),
        text(&evidence.controller.model, &mut model),
        text(&evidence.controller.firmware, &mut firmware),
        evidence.controller.namespaces,
        evidence.controller.mdts,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_NAMESPACE nsid={} blocks={} block_bytes={} blocks_per_page={}\n",
        NSID,
        evidence.namespace.size_blocks,
        evidence.namespace.block_bytes,
        evidence.blocks_per_page,
    ));
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_OK controller_was_enabled={} read_first=1 read_last=1 tail_lba={} write_lba={} flush=1 write_readback=1 batch_depth={} out_of_range_status={:#x} out_of_range_dma=0 ring_reads={} io_wraps={} admin_commands={} io_commands={} shutdown={} disabled=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
        u8::from(controller_was_enabled),
        evidence.tail_lba,
        evidence.write_lba,
        BATCH,
        evidence.out_of_range_status,
        RING_READS,
        evidence.io_wraps,
        evidence.admin_commands,
        evidence.io_commands,
        u8::from(evidence.shutdown),
    ));
    true
}

/// The namespace as a block device for the boot volume proof: one polled
/// read per block into a kernel frame. Writes are refused and counted, so
/// the proof shows that nothing tried to change the disk.
#[cfg(feature = "nvme-boot-volume-smoke")]
pub(crate) struct Volume<'a> {
    controller: &'a mut PolledController,
    frames: &'a Frames,
    pub(crate) reads: u64,
    pub(crate) writes_refused: u64,
}

#[cfg(feature = "nvme-boot-volume-smoke")]
impl<'a> Volume<'a> {
    pub(crate) fn new(controller: &'a mut PolledController, frames: &'a Frames) -> Self {
        Self {
            controller,
            frames,
            reads: 0,
            writes_refused: 0,
        }
    }
}

#[cfg(any(feature = "nvme-boot-volume-smoke", feature = "nvme-update-smoke", feature = "nvme-wolffs-smoke"))]
impl Frames {
    /// A page the device never transfers into, for the caller's scratch.
    pub(crate) fn scratch(&self) -> &'static mut [u8; PAGE_BYTES] {
        self.page(DATA_B)
    }
}

#[cfg(feature = "nvme-boot-volume-smoke")]
impl crate::boot_volume::BlockDevice for Volume<'_> {
    fn block_size(&self) -> usize {
        self.controller.namespace.block_bytes as usize
    }

    fn blocks(&self) -> u64 {
        self.controller.namespace.size_blocks
    }

    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), crate::boot_volume::IoError> {
        use crate::boot_volume::IoError;
        let size = self.block_size();
        if block.len() != size || size > PAGE_BYTES || lba >= self.blocks() {
            return Err(IoError);
        }
        let page = self.frames.page(DATA_A);
        page.fill(MARK);
        let (regs, buffer) = (self.controller.regs, self.frames.dma[DATA_A]);
        self.controller
            .io
            .require(regs, "read_failed", |cid| {
                layout::transfer(layout::NVM_READ, cid, NSID, buffer, lba, 1)
            })
            .map_err(|_| IoError)?;
        block.copy_from_slice(&page[..size]);
        self.reads += 1;
        Ok(())
    }

    fn write(&mut self, _lba: u64, _block: &[u8]) -> Result<(), crate::boot_volume::IoError> {
        self.writes_refused += 1;
        Err(crate::boot_volume::IoError)
    }

    fn flush(&mut self) -> Result<(), crate::boot_volume::IoError> {
        self.writes_refused += 1;
        Err(crate::boot_volume::IoError)
    }
}

/// The namespace as a writable block device for the WolfFS proof: one
/// polled command per block through a kernel frame, and a real NVMe Flush.
#[cfg(any(feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke"))]
pub(crate) struct Writable<'a> {
    controller: &'a mut PolledController,
    frames: &'a Frames,
    pub(crate) reads: u64,
    pub(crate) writes: u64,
    pub(crate) flushes: u64,
}

#[cfg(any(feature = "nvme-wolffs-smoke", feature = "nvme-update-smoke"))]
impl<'a> Writable<'a> {
    pub(crate) fn new(controller: &'a mut PolledController, frames: &'a Frames) -> Self {
        Self {
            controller,
            frames,
            reads: 0,
            writes: 0,
            flushes: 0,
        }
    }

    pub(crate) fn block_bytes(&self) -> usize {
        self.controller.namespace.block_bytes as usize
    }

    pub(crate) fn blocks(&self) -> u64 {
        self.controller.namespace.size_blocks
    }

    fn fits(&self, lba: u64, len: usize) -> bool {
        let size = self.block_bytes();
        len == size && size <= PAGE_BYTES && lba < self.blocks()
    }

    pub(crate) fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), &'static str> {
        if !self.fits(lba, block.len()) {
            return Err("read_shape");
        }
        let page = self.frames.page(DATA_A);
        page.fill(MARK);
        let (regs, buffer) = (self.controller.regs, self.frames.dma[DATA_A]);
        self.controller.io.require(regs, "read_failed", |cid| {
            layout::transfer(layout::NVM_READ, cid, NSID, buffer, lba, 1)
        })?;
        block.copy_from_slice(&page[..block.len()]);
        self.reads += 1;
        Ok(())
    }

    pub(crate) fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), &'static str> {
        if !self.fits(lba, block.len()) {
            return Err("write_shape");
        }
        let page = self.frames.page(DATA_C);
        page.fill(MARK);
        page[..block.len()].copy_from_slice(block);
        let (regs, buffer) = (self.controller.regs, self.frames.dma[DATA_C]);
        self.controller.io.require(regs, "write_failed", |cid| {
            layout::transfer(layout::NVM_WRITE, cid, NSID, buffer, lba, 1)
        })?;
        self.writes += 1;
        Ok(())
    }

    pub(crate) fn flush(&mut self) -> Result<(), &'static str> {
        let regs = self.controller.regs;
        self.controller
            .io
            .require(regs, "flush_failed", |cid| layout::flush(cid, NSID))?;
        self.flushes += 1;
        Ok(())
    }
}

/// The driver's error paths, driven by faults the host injects into the
/// namespace (ADR-0397): blocks whose every read fails, and a read the
/// host holds back until the driver has given up on it.
#[cfg(feature = "nvme-fault-smoke")]
mod faults {
    use super::{
        ACQ, ASQ, Controller, DATA_A, DATA_B, Frames, IDENTIFY, IO_ENTRIES, IO_QID, IOCQ, IOSQ,
        MARK, NSID, Queue, Regs, bring_up, check_pattern, delete_io_and_shut_down, layout,
        wait_status,
    };
    use crate::serial;

    /// The first block of the page whose every read the host fails.
    pub(super) const MEDIA_LBA: u64 = 1024;
    /// Spins the driver waits, after the host lets a held read go, for it
    /// to land, before resetting the controller.
    const SETTLE_SPINS: u32 = 50_000_000;

    pub(super) struct Faulted {
        pub(super) media_status: u16,
        /// The held read's completion entry was posted after the driver
        /// gave up on it.
        pub(super) late_completion: bool,
        /// The held read reached its buffer after the driver gave up.
        pub(super) late_dma: bool,
        pub(super) reads_after: u32,
        pub(super) io_commands: u64,
        pub(super) namespace_blocks: u64,
    }

    /// I/O queue `IO_QID`, polled.
    fn io_queue(frames: &Frames, regs: Regs, admin: &mut Queue) -> Result<Queue, &'static str> {
        let (iocq, iosq) = (frames.dma[IOCQ], frames.dma[IOSQ]);
        admin.require(regs, "create_io_cq_failed", |cid| {
            layout::create_io_cq(cid, IO_QID, u32::from(IO_ENTRIES), iocq, false, 0)
        })?;
        admin.require(regs, "create_io_sq_failed", |cid| {
            layout::create_io_sq(cid, IO_QID, u32::from(IO_ENTRIES), iosq, IO_QID)
        })?;
        Ok(Queue::new(IO_QID, frames, IOSQ, IOCQ, IO_ENTRIES))
    }

    fn read(io: &mut Queue, regs: Regs, frames: &Frames, role: usize, lba: u64, blocks: u32) -> Result<layout::Completion, &'static str> {
        let target = frames.dma[role];
        io.execute(regs, |cid| layout::transfer(layout::NVM_READ, cid, NSID, target, lba, blocks))
    }

    /// The first page, which the host patterned, read into DATA_A.
    fn good_read(io: &mut Queue, regs: Regs, frames: &Frames, blocks: u32, what: &'static str) -> Result<(), &'static str> {
        frames.page(DATA_A).fill(MARK);
        if !read(io, regs, frames, DATA_A, 0, blocks)?.succeeded() {
            return Err(what);
        }
        check_pattern(frames, DATA_A, 0, layout::TAG_FIRST, "read_after_recovery_mismatch")
    }

    pub(super) fn exercise(frames: &Frames, controller_was_enabled: &mut bool) -> Result<Faulted, &'static str> {
        let Controller { regs, mut admin, blocks, namespace, .. } = bring_up(frames, controller_was_enabled, true, None)?;
        let mut io = io_queue(frames, regs, &mut admin)?;

        // A media error: the controller reports it, nothing reaches the
        // buffer, and the next read works.
        frames.page(DATA_B).fill(MARK);
        let media = read(&mut io, regs, frames, DATA_B, MEDIA_LBA, blocks)?;
        if media.succeeded() {
            return Err("media_error_not_reported");
        }
        if frames.page(DATA_B).iter().any(|&b| b != MARK) {
            return Err("media_error_moved_data");
        }
        good_read(&mut io, regs, frames, blocks, "read_after_media_error_failed")?;

        // A read that never completes: the host holds it back. The driver
        // gives up and leaves the queues and the buffer alone until the
        // controller is reset.
        serial::await_host("WOLFOS_NVME_FAULT stage=hold", b'H')?;
        frames.page(DATA_B).fill(MARK);
        match read(&mut io, regs, frames, DATA_B, 0, blocks) {
            Err("command_timeout") => {}
            Err(other) => return Err(other),
            Ok(_) => return Err("held_read_completed"),
        }
        let io_commands = io.commands;
        serial::await_host("WOLFOS_NVME_FAULT stage=timed_out", b'L')?;
        for _ in 0..SETTLE_SPINS {
            core::hint::spin_loop();
        }
        let late_dma = frames.page(DATA_B).iter().any(|&b| b != MARK);
        let late_completion = io.pending();

        // Recovery: a controller reset (NVMe 3.7.2) ends every command;
        // the queues start empty again, so their old entries are cleared
        // before the controller is enabled and the queues made again.
        Regs::write32(layout::REG_CC, 0);
        wait_status(|csts| !layout::ready(csts)).ok_or("reset_timeout")?;
        for role in [ASQ, ACQ, IOSQ, IOCQ, IDENTIFY] {
            frames.page(role).fill(0);
        }
        let mut was_enabled = false;
        let Controller { regs, mut admin, blocks, .. } = bring_up(frames, &mut was_enabled, true, None)?;
        let mut io = io_queue(frames, regs, &mut admin)?;
        let mut reads_after = 0;
        for _ in 0..4 {
            good_read(&mut io, regs, frames, blocks, "read_after_reset_failed")?;
            reads_after += 1;
        }
        delete_io_and_shut_down(&mut admin, regs)?;
        Ok(Faulted { media_status: media.status, late_completion, late_dma, reads_after, io_commands: io_commands + io.commands, namespace_blocks: namespace.size_blocks })
    }
}

/// BSP only, interrupts disabled, after the APs park.
#[cfg(feature = "nvme-fault-smoke")]
pub fn verify_faults(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((done, _)) = session(hhdm, entries, faults::exercise) else {
        return false;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_FAULT_OK namespace_blocks={} media_lba={} media_status={:#05x} media_dma=0 recovered=1 timed_out=1 late_completion={} late_dma={} reset=1 reads_after={} io_commands={} shutdown=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
        done.namespace_blocks,
        faults::MEDIA_LBA,
        done.media_status,
        u8::from(done.late_completion),
        u8::from(done.late_dma),
        done.reads_after,
        done.io_commands,
    ));
    true
}
