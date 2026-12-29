//! The NVMe driver core behind a remapping unit: what the shared
//! translation proofs need from it, behind Intel VT-d (`vtd_driver_proof`)
//! or AMD-Vi (`amdvi_driver_proof`, ADR-0399). The unchanged
//! driver proof runs on translated addresses (reset, identify, a polled I/O
//! queue, reads, a write the host later finds in the disk image, flush, a
//! batch, an out-of-range read and two completion ring wraps); the probes
//! run on its live I/O queue. The desktop flavor runs WolfDesktop with its
//! files on the namespace in the driver proof's place (ADR-0434).

use crate::nvme_driver_smoke::{
    self as nvme, ACQ, ASQ, DATA_A, DATA_B, DATA_C, DOORBELL_SLOT, IDENTIFY, IOCQ, IOSQ, NSID,
    Queue, REGISTER_SLOT, Regs,
};
#[cfg(nvme_desktop)]
pub(crate) use desktop::{check_read, report};
#[cfg(all(nvme_desktop, not(protected_desktop)))]
pub(crate) use desktop::{Evidence, run};
#[cfg(protected_desktop)]
pub(crate) use desktop::serve;
#[cfg(not(nvme_desktop))]
pub(crate) use crate::nvme_driver_smoke::Evidence;
pub(crate) use crate::nvme_driver_smoke::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, FRAMES, Frames,
    PCI_COMMAND, quiesce,
};
use crate::nvme_layout as layout;
#[cfg(not(nvme_desktop))]
use crate::serial;

#[cfg(not(protected_desktop))]
pub(crate) const TAG: &str = "NVME";
pub(crate) const NAME: &str = "nvme";
pub(crate) const CLASS: u32 = nvme::NVME_CLASS;
/// The remapping unit's register page, after the NVMe proofs' four slots.
#[cfg(not(protected_desktop))]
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
    #[cfg(nvme_desktop)]
    {
        let mut more = 0;
        while more < wolfos_model::write_behind::LANES - 1 {
            access[nvme::MORE_IN + more] = (false, true);
            access[nvme::MORE_OUT + more] = (true, false);
            more += 1;
        }
    }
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
#[cfg(not(nvme_desktop))]
pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    nvme::check_pattern(frames, role, 0, layout::TAG_FIRST, "read_mismatch")
}

/// The driver proof, with `probes` on its live I/O queue.
#[cfg(not(nvme_desktop))]
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    nvme::run_with(frames, controller_was_enabled, |queue, regs, frames, blocks| {
        probes(&mut Io { queue, regs, blocks }, frames)
    })
}

#[cfg(not(nvme_desktop))]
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

#[cfg(nvme_desktop)]
mod desktop {
    use super::{DATA_A, DATA_C, Frames, Io, NSID, Regs, layout, nvme};
    use crate::nvme_driver_smoke::PolledController;
    use crate::desktop_disk::{BLOCK, Command, Drive, Failure, LANES};
    use crate::patience::Patience;
    #[cfg(not(protected_desktop))]
    use crate::desktop_disk;
    use crate::serial;

    pub(crate) struct Evidence {
        blocks: u64,
        admin_commands: u64,
        io_commands: u64,
    }

    struct Namespace<'a> {
        controller: &'a mut PolledController,
        frames: &'a Frames,
        under_way: [Option<UnderWay>; 2 * LANES + 1],
    }

    /// A command the controller has, and how long it has had it.
    struct UnderWay {
        cid: u16,
        patience: Patience,
    }

    const _: () = assert!(nvme::MORE_OUT - nvme::MORE_IN == LANES - 1 && 2 * LANES + 1 < nvme::IO_ENTRIES as usize);

    /// The page a lane reads into, and the one it writes from.
    const fn page_in(lane: usize) -> usize {
        if lane == 0 { DATA_A } else { nvme::MORE_IN + lane - 1 }
    }
    const fn page_out(lane: usize) -> usize {
        if lane == 0 { DATA_C } else { nvme::MORE_OUT + lane - 1 }
    }

    impl Namespace<'_> {
        /// `at` is the command's place in `under_way`.
        fn start(&mut self, at: usize, build: impl FnOnce(u16) -> layout::Command) -> Result<(), Failure> {
            let (io, regs) = (&mut self.controller.io, self.controller.regs);
            let cid = io.cid();
            let tail = io.push(build(cid)).map_err(Failure::Broken)?;
            regs.ring_submission(io.qid, tail);
            self.under_way[at] = Some(UnderWay { cid, patience: Patience::new(nvme::WAIT_SPINS) });
            Ok(())
        }

        /// A command that has ended: its place, and whether it did what was asked.
        fn look(&mut self) -> Result<Option<(usize, bool)>, &'static str> {
            if let Some(completion) = self.controller.io.take(self.controller.regs)? {
                let at = self.under_way.iter().position(|command| command.as_ref().is_some_and(|command| command.cid == completion.cid));
                let at = at.ok_or("completion_for_other_command")?;
                self.under_way[at] = None;
                return Ok(Some((at, completion.succeeded())));
            }
            if layout::fatal(Regs::csts()) {
                return Err("controller_fatal_status");
            }
            let mut patient = true;
            for command in self.under_way.iter_mut().flatten() {
                patient &= command.patience.still();
            }
            if patient { Ok(None) } else { Err("command_timeout") }
        }
    }

    impl Drive for Namespace<'_> {
        fn blocks(&self) -> u64 {
            self.controller.namespace.size_blocks
        }
        fn lanes(&self) -> usize {
            LANES
        }
        fn start_read(&mut self, lane: usize, lba: u64, count: usize) -> Result<(), Failure> {
            let buffer = self.frames.dma[page_in(lane)];
            self.start(lane, |cid| layout::transfer(layout::NVM_READ, cid, NSID, buffer, lba, count as u32))
        }
        fn take(&mut self, lane: usize, blocks: &mut [u8]) {
            blocks.copy_from_slice(&self.frames.page(page_in(lane))[..blocks.len()]);
        }
        fn start_write(&mut self, lane: usize, lba: u64, blocks: &[u8], through: bool) -> Result<(), Failure> {
            self.frames.page(page_out(lane))[..blocks.len()].copy_from_slice(blocks);
            let buffer = self.frames.dma[page_out(lane)];
            self.start(LANES + lane, |cid| {
                let write = layout::transfer(layout::NVM_WRITE, cid, NSID, buffer, lba, (blocks.len() / BLOCK) as u32);
                if through { layout::through(write) } else { write }
            })
        }
        fn writes_through(&self) -> bool {
            true
        }
        fn start_flush(&mut self) -> Result<(), Failure> {
            self.start(2 * LANES, |cid| layout::flush(cid, NSID))
        }
        fn finished(&mut self) -> Option<(Command, Result<(), Failure>)> {
            let (at, ended) = match self.look() {
                Ok(ended) => ended.map(|(at, well)| (at, if well { Ok(()) } else { Err(Failure::Refused) }))?,
                // Which one it says it of makes no difference.
                Err(why) => (2 * LANES, Err(Failure::Broken(why))),
            };
            let command = match at {
                0..LANES => Command::Read(at),
                at if at < 2 * LANES => Command::Write(at - LANES),
                _ => Command::Flush,
            };
            Some((command, ended))
        }
        /// A controller reset: once it says it is not ready it has dropped
        /// every command and touches no page any more.
        fn restart(&mut self) -> Result<(), &'static str> {
            Regs::write32(layout::REG_CC, 0);
            let mut patience = Patience::new(nvme::WAIT_SPINS / 64);
            while layout::ready(Regs::csts()) {
                if !patience.more() {
                    return Err("reset_timeout");
                }
                core::hint::spin_loop();
            }
            for role in [super::ASQ, super::ACQ, super::IOSQ, super::IOCQ, super::IDENTIFY] {
                self.frames.page(role).fill(0);
            }
            self.under_way = [const { None }; 2 * LANES + 1];
            let mut again = nvme::bring_up_polled(self.frames, &mut false)?;
            if again.namespace.size_blocks != self.controller.namespace.size_blocks || again.namespace.block_bytes as usize != BLOCK {
                return Err("other_namespace_after_reset");
            }
            again.admin.commands += self.controller.admin.commands;
            again.io.commands += self.controller.io.commands;
            *self.controller = again;
            serial::write_line("WOLFOS_DISK_RESTARTED bus=nvme");
            Ok(())
        }
        #[cfg(protected_desktop)]
        fn waiting(&mut self) {
            crate::desktop_session::keep_sounding();
        }
    }

    /// The first page as the disk gave it before the probes, in DATA_C.
    pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
        if frames.page(role) == frames.page(DATA_C) { Ok(()) } else { Err("read_mismatch") }
    }

    /// WolfDesktop with its files on the namespace, then `probes`.
    #[cfg(not(protected_desktop))]
    pub(crate) fn run(
        frames: &Frames,
        controller_was_enabled: &mut bool,
        probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
    ) -> Result<Evidence, &'static str> {
        serve(frames, controller_was_enabled, |drive| desktop_disk::alone("nvme", drive), probes)
    }

    /// `desktop` with the namespace, then `probes` on the live I/O queue.
    /// The disk's own contents are read, never assumed.
    pub(crate) fn serve(
        frames: &Frames,
        controller_was_enabled: &mut bool,
        desktop: impl FnOnce(&mut dyn Drive) -> Result<(), &'static str>,
        probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
    ) -> Result<Evidence, &'static str> {
        let mut controller = nvme::bring_up_polled(frames, controller_was_enabled)?;
        let namespace = controller.namespace;
        if namespace.block_bytes as usize != BLOCK {
            return Err("namespace_blocks_not_512_bytes");
        }
        desktop(&mut Namespace { controller: &mut controller, frames, under_way: [const { None }; 2 * LANES + 1] })?;
        let regs = controller.regs;
        let mut io = Io { queue: &mut controller.io, regs, blocks: (layout::PAGE_BYTES / BLOCK) as u32 };
        if io.read(frames.dma[DATA_C])? != 0 {
            return Err("reference_read_failed");
        }
        probes(&mut io, frames)?;
        controller.shut_down()?;
        Ok(Evidence {
            blocks: namespace.size_blocks,
            admin_commands: controller.admin.commands,
            io_commands: controller.io.commands,
        })
    }

    pub(crate) fn report(evidence: &Evidence, controller_was_enabled: bool, (read_only, write_only, read_write): (usize, usize, usize)) {
        serial::write_fmt(format_args!(
            "WOLFOS_NVME_IOMMU_DESKTOP_OK blocks={} admin_commands={} io_commands={} shutdown=1 controller_was_enabled={} mapped={} read_only={read_only} write_only={write_only} read_write={read_write} faults_during_io=0\n",
            evidence.blocks, evidence.admin_commands, evidence.io_commands, u8::from(controller_was_enabled), super::FRAMES,
        ));
    }
}
