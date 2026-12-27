//! The NVMe driver core behind a remapping unit: what the shared
//! translation proofs need from it, behind Intel VT-d (`vtd_driver_proof`)
//! or AMD-Vi (`amdvi_driver_proof`, ADR-0399). The unchanged
//! driver proof runs on translated addresses (reset, identify, a polled I/O
//! queue, reads, a write the host later finds in the disk image, flush, a
//! batch, an out-of-range read and two completion ring wraps); the probes
//! run on its live I/O queue.

use crate::nvme_driver_smoke::{
    self as nvme, ACQ, ASQ, DATA_A, DATA_B, DATA_C, DOORBELL_SLOT, IDENTIFY, IOCQ, IOSQ, NSID,
    Queue, REGISTER_SLOT, Regs,
};
pub(crate) use crate::nvme_driver_smoke::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, Evidence, FRAMES, Frames,
    PCI_COMMAND, quiesce,
};
use crate::nvme_layout as layout;
use crate::serial;

pub(crate) const TAG: &str = "NVME";
pub(crate) const NAME: &str = "nvme";
pub(crate) const CLASS: u32 = nvme::NVME_CLASS;
/// The remapping unit's register page, after the NVMe proofs' four slots.
pub(crate) const IOMMU_SLOT: u64 = REGISTER_SLOT + 4 * layout::PAGE_BYTES as u64;
/// The frame a good read lands in after the bypass probe, and the read
/// target the proof revokes.
pub(crate) const READ_TARGET: usize = DATA_A;
pub(crate) const REVOKED: usize = DATA_B;

/// Least access each frame role needs: (device reads, device writes).
pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = {
    let mut access = [(false, false); FRAMES];
    access[ASQ] = (true, false);
    access[ACQ] = (false, true);
    access[IOSQ] = (true, false);
    access[IOCQ] = (false, true);
    access[IDENTIFY] = (false, true);
    access[DATA_A] = (false, true);
    access[DATA_B] = (false, true);
    access[DATA_C] = (true, true);
    access
};

/// BAR0's register and doorbell pages, by (slot, physical address).
pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    let bar_low = dword(0x10);
    if bar_low & 0x7 != 0b100 {
        return Err("bar0_not_64bit_memory");
    }
    let bar0 = u64::from(bar_low & !0xf) | u64::from(dword(0x14)) << 32;
    if bar0 == 0 || bar0 % layout::PAGE_BYTES as u64 != 0 {
        return Err("bar0_not_assigned");
    }
    Ok(([(REGISTER_SLOT, bar0), (DOORBELL_SLOT, bar0 + layout::PAGE_BYTES as u64), (0, 0), (0, 0)], 2))
}

/// The live I/O queue, for the probes.
pub(crate) struct Io<'q> {
    queue: &'q mut Queue,
    regs: Regs,
    blocks: u32,
}

impl Io<'_> {
    /// Read one page at LBA 0 into the device address `target`; the
    /// completion's status.
    pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
        let blocks = self.blocks;
        Ok(self
            .queue
            .execute(self.regs, |cid| layout::transfer(layout::NVM_READ, cid, NSID, target, 0, blocks))?
            .status)
    }
}

/// What a good read of LBA 0 leaves in `role`.
pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    nvme::check_pattern(frames, role, 0, layout::TAG_FIRST, "read_mismatch")
}

/// The driver proof, with `probes` on its live I/O queue.
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    nvme::run_with(frames, controller_was_enabled, |queue, regs, frames, blocks| {
        probes(&mut Io { queue, regs, blocks }, frames)
    })
}

pub(crate) fn report(evidence: &Evidence, controller_was_enabled: bool, (read_only, write_only, read_write): (usize, usize, usize)) {
    serial::write_fmt(format_args!(
        "WOLFOS_NVME_IOMMU_DRIVER_OK version={:#010x} serial=\"{}\" blocks={} block_bytes={} tail_lba={} write_lba={} out_of_range_status={:#x} io_wraps={} admin_commands={} io_commands={} shutdown={} controller_was_enabled={} mapped={} read_only={} write_only={} read_write={} faults_during_io=0\n",
        evidence.version,
        nvme::text(&evidence.controller.serial, &mut [0u8; 40]),
        evidence.namespace.size_blocks,
        evidence.namespace.block_bytes,
        evidence.tail_lba,
        evidence.write_lba,
        evidence.out_of_range_status,
        evidence.io_wraps,
        evidence.admin_commands,
        evidence.io_commands,
        u8::from(evidence.shutdown),
        u8::from(controller_was_enabled),
        FRAMES,
        read_only,
        write_only,
        read_write,
    ));
}
