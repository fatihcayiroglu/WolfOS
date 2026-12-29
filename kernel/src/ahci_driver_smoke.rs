//! QEMU proof of WolfOS's native AHCI driver core (ADR-0384).
//!
//! The BSP, with interrupts disabled, finds the single AHCI function (class
//! 01:06:01) on bus 0, maps the first page of its ABAR (BAR5), sets AHCI
//! mode and resets the HBA, which stops every port firmware left running.
//! It finds the one port with a SATA disk, by link state and by the
//! signature the device sends once FIS receive is on, gives that port a
//! command list, a received-FIS area and command tables in kernel frames,
//! and starts it. Commands are polled on PxCI. It then:
//!
//! - identifies the disk (ATA IDENTIFY DEVICE),
//! - reads the first and the last 4 KiB of the disk and compares them with
//!   patterns the host validator wrote into the image,
//! - writes a pattern to the second 4 KiB, flushes the write cache and
//!   reads it back,
//! - issues four reads in four command slots with one PxCI write and waits
//!   for all of them,
//! - reads one sector past the end and requires the device to refuse it
//!   with no data moved, then recovers the port as AHCI section 6.2.2
//!   describes (stop, clear errors, restart),
//! - reads enough times to use every command slot it set up twice over.
//!
//! It then stops the port, turns bus mastering off, unmaps the page and
//! returns every frame. After QEMU exits the validator checks the image
//! itself: the written page holds the pattern and nothing else changed.
//!
//! This is a proof flavor, not production binding: DMA goes to kernel frames
//! without an IOMMU domain, so `driver_security::native_binding_available`
//! stays false. The same driver runs behind a VT-d domain in
//! `ahci-iommu-smoke` (ADR-0395), where every address it gives the HBA is
//! an I/O virtual address the remapping unit translates.

use core::sync::atomic::{Ordering, fence};

#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke"))]
use limine::memmap::Entry;

use crate::ahci_layout::{self as layout, Capabilities, Identity};
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke"))]
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::patience::Patience;
use crate::pci::{PciAddress, config_read_u32};
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke"))]
use crate::pci::{self, config_snapshot};
use crate::qemu_pci_write::config_write_u16;
use crate::{pmm, serial};
#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
use wolfos_model::disk_pattern;

/// ABAR's first page; distinct from every other proof slot.
pub(crate) const ABAR_SLOT: u64 = 0x0000_4000_0019_0000;
const PAGE_BYTES: usize = 4096;
pub(crate) const AHCI_CLASS: u32 = 0x01_06_01;
pub(crate) const PCI_COMMAND: u8 = 0x04;
pub(crate) const COMMAND_MEMORY: u16 = 1 << 1;
pub(crate) const COMMAND_BUS_MASTER: u16 = 1 << 2;
pub(crate) const COMMAND_INTX_DISABLE: u16 = 1 << 10;
/// BAR5 in configuration space.
pub(crate) const ABAR: usize = 0x24;
/// Spins per wait. QEMU completes commands in its main loop, so the polling
/// CPU only waits for another host thread.
const WAIT_SPINS: u64 = 100_000_000;
#[cfg(not(ahci_desktop))]
const MARK: u8 = 0xee;
/// A table per slot, 256 bytes apart in one frame: at most 16 slots.
const TABLE_STRIDE: usize = 256;
const MAX_SLOTS: u32 = (PAGE_BYTES / TABLE_STRIDE) as u32;
const SECTOR: usize = layout::SECTOR_BYTES as usize;
#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
const SECTORS_PER_PAGE: u16 = (PAGE_BYTES / SECTOR) as u16;
const BATCH: u32 = 4;
#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop)), feature = "ahci-fault-smoke"))]
const TAG_FIRST: &[u8; 16] = b"WOLFOS-AHCI-HEAD";
#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
const TAG_LAST: &[u8; 16] = b"WOLFOS-AHCI-TAIL";
#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
const TAG_WRITE: &[u8; 16] = b"WOLFOS-AHCI-WROT";

/// Frame roles.
const LIST: usize = 0;
const TABLES: usize = 1;
const IDENTIFY: usize = 2;
const DATA_A: usize = 3;
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", ahci_translated))]
const DATA_B: usize = 4;
const DATA_C: usize = 5;
#[cfg(not(ahci_desktop))]
pub(crate) const FRAMES: usize = 6;
/// The desktop has several commands under way: three more pages for reads and
/// three for writes, no page for both.
#[cfg(ahci_desktop)]
const MORE_IN: usize = 6;
#[cfg(ahci_desktop)]
const MORE_OUT: usize = 9;
#[cfg(ahci_desktop)]
pub(crate) const FRAMES: usize = 12;

#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke"))]
fn fail(reason: &str) -> bool {
    serial::write_fmt(format_args!("WOLFOS_AHCI_ERROR reason={}\n", reason));
    false
}

fn read32(offset: usize) -> u32 {
    // SAFETY: ABAR's first page is mapped uncached for the whole proof, and
    // every offset is an HBA register or a register of a port that
    // `port_within` placed inside that page.
    unsafe { ((ABAR_SLOT + offset as u64) as *const u32).read_volatile() }
}

fn write32(offset: usize, value: u32) {
    // SAFETY: as in `read32`.
    unsafe { ((ABAR_SLOT + offset as u64) as *mut u32).write_volatile(value) }
}

/// Wait until `done` holds for the register at `offset`; its last value.
fn wait(offset: usize, done: impl Fn(u32) -> bool) -> Result<u32, u32> {
    let mut value = read32(offset);
    let mut patience = Patience::new(WAIT_SPINS / 64);
    while patience.more() {
        if done(value) {
            return Ok(value);
        }
        core::hint::spin_loop();
        value = read32(offset);
    }
    if done(value) { Ok(value) } else { Err(value) }
}

/// Kernel-owned frames for the command list, tables and buffers.
pub(crate) struct Frames {
    pub(crate) phys: [u64; FRAMES],
    /// The address the HBA is given for each frame: the physical address,
    /// or its I/O virtual address behind an IOMMU domain.
    pub(crate) dma: [u64; FRAMES],
    count: usize,
    hhdm: u64,
}

impl Frames {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self { phys: [0; FRAMES], dma: [0; FRAMES], count: 0, hhdm };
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

    /// One byte of it, for what the HBA writes at any time.
    #[cfg(ahci_desktop)]
    fn at(&self, role: usize, offset: usize) -> *mut u8 {
        assert!(offset < PAGE_BYTES);
        (self.hhdm + self.phys[role] + offset as u64) as *mut u8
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

/// One port, started, with its command list and tables in `frames`.
pub(crate) struct Port<'a> {
    port: usize,
    /// Command slots with a table: the driver proof uses every one.
    #[cfg(any(feature = "ahci-driver-smoke", ahci_translated))]
    slots: u32,
    frames: &'a Frames,
    commands: u32,
}

/// Why a command did not complete.
#[derive(Clone, Copy)]
struct Refusal {
    is: u32,
    tfd: u32,
    moved: u32,
}

impl Port<'_> {
    fn register(&self, register: usize) -> usize {
        layout::port_register(self.port, register)
    }

    /// Write slot `slot`'s header and table for `command` at `lba` for
    /// `count` sectors, its data at `buffer` (`bytes` long, 0 for none).
    fn prepare(&self, slot: u32, command: u8, lba: u64, count: u16, buffer: u64, bytes: u32) -> Result<(), &'static str> {
        let write = command == layout::ATA_WRITE_DMA_EXT;
        #[cfg(ahci_desktop)]
        let write = write || command == layout::ATA_WRITE_DMA_FUA_EXT;
        let table_offset = slot as usize * TABLE_STRIDE;
        let table = self.frames.dma[TABLES] + table_offset as u64;
        let tables = self.frames.page(TABLES);
        let entry = &mut tables[table_offset..table_offset + TABLE_STRIDE];
        entry.fill(0);
        entry[..20].copy_from_slice(&layout::command_fis(command, lba, count));
        let prds = if bytes == 0 {
            0
        } else {
            let prd = layout::prd(buffer, bytes).map_err(|_| "bad_prd")?;
            entry[layout::TABLE_PRDT..layout::TABLE_PRDT + layout::PRD_BYTES].copy_from_slice(&prd);
            1
        };
        let header = layout::header(table, prds, write);
        let at = slot as usize * layout::HEADER_BYTES;
        self.frames.page(LIST)[at..at + layout::HEADER_BYTES].copy_from_slice(&header);
        Ok(())
    }

    fn moved(&self, slot: u32) -> u32 {
        let at = slot as usize * layout::HEADER_BYTES;
        layout::transferred(&self.frames.page(LIST)[at..at + layout::HEADER_BYTES])
    }

    /// Issue the prepared commands in `mask` with one PxCI write and wait
    /// until every one completes or the port reports an error.
    fn issue(&mut self, mask: u32) -> Result<(), Refusal> {
        self.start_issue(mask);
        let mut done = None;
        let mut patience = Patience::new(WAIT_SPINS / 64);
        while patience.more() {
            done = self.look(mask);
            if done.is_some() {
                break;
            }
            #[cfg(protected_desktop)]
            crate::desktop_session::keep_sounding();
            core::hint::spin_loop();
        }
        self.end(mask, done == Some(true))
    }

    fn start_issue(&mut self, mask: u32) {
        // The headers and tables are ordinary stores to write-back memory;
        // the fence keeps them ahead of the uncached PxCI store.
        fence(Ordering::SeqCst);
        write32(self.register(layout::PX_CI), mask);
        self.commands += mask.count_ones();
    }

    /// Whether the commands in `mask` completed, or `None` while they may.
    fn look(&self, mask: u32) -> Option<bool> {
        if read32(self.register(layout::PX_IS)) & layout::IS_FATAL != 0 {
            return Some(false);
        }
        (read32(self.register(layout::PX_CI)) & mask == 0).then_some(true)
    }

    /// Close the books on the commands in `mask`.
    fn end(&mut self, mask: u32, done: bool) -> Result<(), Refusal> {
        fence(Ordering::SeqCst);
        let is = self.register(layout::PX_IS);
        let status = read32(is);
        if done && status & layout::IS_FATAL == 0 {
            // Completion interrupts are off; clear what the commands set.
            write32(is, status);
            return Ok(());
        }
        if !done && status & layout::IS_FATAL == 0 {
            // No completion and no error in time: stop the command engine,
            // so the HBA drops the command and its buffers before anything
            // reuses them (AHCI 1.3.1 10.4.1). The port stays stopped; the
            // session's teardown resets the HBA.
            let _ = self.stop();
        }
        Err(Refusal { is: status, tfd: read32(self.register(layout::PX_TFD)), moved: self.moved(mask.trailing_zeros()) })
    }

    /// One command in slot `slot`, `count` sectors of `role` at `offset`.
    fn one(&mut self, slot: u32, command: u8, lba: u64, count: u16, data: Option<(usize, usize)>) -> Result<(), Refusal> {
        let (buffer, bytes) = match data {
            // IDENTIFY DEVICE returns one 512-byte block whatever the count.
            Some((role, offset)) if command == layout::ATA_IDENTIFY => (self.frames.dma[role] + offset as u64, layout::SECTOR_BYTES),
            Some((role, offset)) => (self.frames.dma[role] + offset as u64, u32::from(count) * layout::SECTOR_BYTES),
            None => (0, 0),
        };
        self.prepare(slot, command, lba, count, buffer, bytes)
            .map_err(|_| Refusal { is: 0, tfd: 0, moved: 0 })?;
        self.issue(1 << slot)
    }

    /// One command that must complete; a refusal is printed with the
    /// port's interrupt status, task file and bytes moved.
    fn require(&mut self, slot: u32, command: u8, lba: u64, count: u16, data: Option<(usize, usize)>, reason: &'static str) -> Result<(), &'static str> {
        self.one(slot, command, lba, count, data).map_err(|refusal| {
            serial::write_fmt(format_args!(
                "WOLFOS_AHCI_COMMAND_REFUSED command={:#04x} lba={} is={:#010x} tfd={:#06x} moved={}\n",
                command, lba, refusal.is, refusal.tfd, refusal.moved,
            ));
            reason
        })
    }

    /// Stop the command engine and FIS receive (AHCI 10.1.2).
    fn stop(&self) -> Result<(), &'static str> {
        let cmd = self.register(layout::PX_CMD);
        write32(cmd, read32(cmd) & !layout::CMD_ST);
        wait(cmd, |v| v & layout::CMD_CR == 0).map_err(|_| "command_engine_did_not_stop")?;
        write32(cmd, read32(cmd) & !layout::CMD_FRE);
        wait(cmd, |v| !layout::engines_running(v)).map_err(|_| "fis_receive_did_not_stop")?;
        Ok(())
    }

    /// Clear the port's error and interrupt status, wait for the device to
    /// be idle and start the command engine.
    fn start(&self) -> Result<(), &'static str> {
        write32(self.register(layout::PX_SERR), u32::MAX);
        write32(self.register(layout::PX_IS), u32::MAX);
        wait(self.register(layout::PX_TFD), layout::idle).map_err(|_| "device_busy")?;
        let cmd = self.register(layout::PX_CMD);
        write32(cmd, read32(cmd) | layout::CMD_ST);
        Ok(())
    }
}

/// Point port `port` at the command list and received-FIS area in
/// `frames` and turn FIS receive on, so the device's first FIS lands.
fn receive(port: usize, frames: &Frames, wide: bool) -> Result<(), &'static str> {
    let list = layout::dma_address(frames.dma[LIST], 1024, wide).map_err(|_| "list_address")?;
    let fis = layout::dma_address(frames.dma[LIST] + layout::LIST_BYTES as u64, layout::RECEIVED_FIS_BYTES as u64, wide)
        .map_err(|_| "fis_address")?;
    layout::dma_address(frames.dma[TABLES], 128, wide).map_err(|_| "table_address")?;
    for role in IDENTIFY..FRAMES {
        layout::dma_address(frames.dma[role], 2, wide).map_err(|_| "buffer_address")?;
    }
    let at = |register| layout::port_register(port, register);
    write32(at(layout::PX_IE), 0);
    write32(at(layout::PX_CLB), list as u32);
    write32(at(layout::PX_CLBU), (list >> 32) as u32);
    write32(at(layout::PX_FB), fis as u32);
    write32(at(layout::PX_FBU), (fis >> 32) as u32);
    write32(at(layout::PX_CMD), read32(at(layout::PX_CMD)) | layout::CMD_FRE);
    Ok(())
}

/// Turn FIS receive off again and take the port's addresses back.
fn forget(port: usize) -> Result<(), &'static str> {
    let at = |register| layout::port_register(port, register);
    write32(at(layout::PX_CMD), read32(at(layout::PX_CMD)) & !(layout::CMD_ST | layout::CMD_FRE));
    wait(at(layout::PX_CMD), |v| !layout::engines_running(v)).map_err(|_| "port_did_not_stop")?;
    for register in [layout::PX_CLB, layout::PX_CLBU, layout::PX_FB, layout::PX_FBU] {
        write32(at(register), 0);
    }
    Ok(())
}

/// The HBA and the disk the session found.
pub(crate) struct Found {
    version: u32,
    caps: Capabilities,
    implemented: u32,
    port: usize,
    atapi_ports: u32,
    pub(crate) identity: Identity,
}

/// AHCI mode, then an HBA reset (AHCI 10.4.3), which stops every port and
/// drops every command the HBA held; interrupts stay off.
fn reset_hba() -> Result<(), &'static str> {
    write32(layout::REG_GHC, layout::GHC_AE);
    write32(layout::REG_GHC, layout::GHC_AE | layout::GHC_HR);
    wait(layout::REG_GHC, |v| v & layout::GHC_HR == 0).map_err(|_| "hba_reset_timeout")?;
    write32(layout::REG_GHC, layout::GHC_AE);
    if read32(layout::REG_GHC) & (layout::GHC_AE | layout::GHC_IE) != layout::GHC_AE {
        return Err("ahci_mode_not_set");
    }
    write32(layout::REG_IS, u32::MAX);
    Ok(())
}

/// Set AHCI mode, reset the HBA, find the one SATA disk, start its port and
/// identify it; run `body` on it; stop the port whatever `body` reached.
fn run<T>(frames: &Frames, body: impl FnOnce(&mut Port, &Identity) -> Result<T, &'static str>) -> Result<(Found, T, u32), &'static str> {
    let caps = layout::capabilities(read32(layout::REG_CAP));
    if read32(layout::REG_CAP2) & layout::CAP2_BOH != 0 {
        return Err("bios_handoff_needed");
    }
    if read32(layout::REG_CAP) & layout::CAP_SSS != 0 {
        return Err("staggered_spin_up");
    }
    reset_hba()?;
    let version = read32(layout::REG_VS);
    let implemented = read32(layout::REG_PI);

    // The one SATA disk among the ports with a link.
    let (mut disk, mut atapi_ports) = (None, 0);
    for port in (0..layout::MAX_PORTS).filter(|&p| implemented & (1 << p) != 0) {
        if !layout::port_within(port, PAGE_BYTES)
            || wait(layout::port_register(port, layout::PX_SSTS), layout::link_up).is_err()
        {
            continue;
        }
        receive(port, frames, caps.wide)?;
        let signed = wait(layout::port_register(port, layout::PX_TFD), layout::idle).is_ok();
        let signature = read32(layout::port_register(port, layout::PX_SIG));
        forget(port)?;
        match (signed, signature) {
            (true, layout::SIG_ATA) if disk.is_none() => disk = Some(port),
            (true, layout::SIG_ATA) => return Err("more_than_one_disk"),
            (true, layout::SIG_ATAPI) => atapi_ports += 1,
            _ => {}
        }
    }
    let port = disk.ok_or("no_sata_disk")?;
    let slots = caps.slots.min(MAX_SLOTS);
    if slots < BATCH {
        return Err("too_few_command_slots");
    }
    let mut p = Port {
        port,
        #[cfg(any(feature = "ahci-driver-smoke", ahci_translated))]
        slots,
        frames,
        commands: 0,
    };
    receive(port, frames, caps.wide)?;
    let outcome = p.start().and_then(|()| {
        p.require(0, layout::ATA_IDENTIFY, 0, 0, Some((IDENTIFY, 0)), "identify_failed")?;
        let identity = layout::identify(&frames.page(IDENTIFY)[..SECTOR]).map_err(|_| "identify_unusable")?;
        let done = body(&mut p, &identity)?;
        Ok((identity, done))
    });
    let stopped = p.stop().and_then(|()| forget(port));
    let (identity, done) = outcome?;
    stopped?;
    Ok((Found { version, caps, implemented, port, atapi_ports, identity }, done, p.commands))
}

pub(crate) fn quiesce(function: PciAddress, original_command: u16) -> bool {
    let command = original_command & !COMMAND_BUS_MASTER;
    config_write_u16(function, PCI_COMMAND, command);
    (config_read_u32(function, PCI_COMMAND) as u16) == command
}

pub(crate) fn text<'a>(field: &'a [u8]) -> &'a str {
    core::str::from_utf8(layout::trimmed(field)).unwrap_or("?")
}

/// Find and map QEMU's single AHCI function, run `body` on its one SATA
/// disk, then stop the port, clear bus mastering, return the frames and
/// unmap ABAR whatever `body` reached. What `body` produced, what was found
/// and how many commands ran, or None after printing why.
///
/// BSP only, interrupts disabled, after the APs park.
#[cfg(any(feature = "ahci-driver-smoke", feature = "ahci-wolffs-smoke", feature = "ahci-fault-smoke"))]
pub(crate) fn session<T>(
    hhdm: u64,
    entries: &[&Entry],
    body: impl FnOnce(&mut Port, &Identity) -> Result<T, &'static str>,
) -> Option<(Found, T, u32)> {
    x86_64::instructions::interrupts::disable();
    let Some(function) = pci::qemu_single_class_on_bus0(AHCI_CLASS) else {
        fail("no_single_ahci_function");
        return None;
    };
    let config = config_snapshot(function);
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    let (vendor, device) = (dword(0) as u16, (dword(0) >> 16) as u16);
    let original_command = dword(4) as u16;
    let bar = dword(ABAR);
    // A 32-bit memory BAR, assigned and page aligned.
    let abar = u64::from(bar & !0xf);
    let refused = if bar & 0x7 != 0 {
        Some("abar_not_32bit_memory")
    } else if abar == 0 || abar % PAGE_BYTES as u64 != 0 {
        Some("abar_not_assigned")
    } else {
        None
    };
    if let Some(reason) = refused {
        fail(reason);
        return None;
    }
    // SAFETY: only the BSP changes the page tables; the APs and this CPU's
    // interrupt handlers never touch them, and no other mapper is live.
    let Some(mut mapper) = (unsafe { crate::paging::live_mapper(hhdm) }) else {
        fail("invalid_cr3_or_hhdm");
        return None;
    };
    if let Err(reason) = map_device_page(&mut mapper, hhdm, entries, ABAR_SLOT, abar) {
        fail(reason);
        return None;
    }
    let frames_before = pmm::statistics().allocated_frames;
    let Some(mut frames) = Frames::allocate(hhdm) else {
        let _ = unmap_device_page(&mut mapper, ABAR_SLOT, abar);
        fail("frame_allocation_failed");
        return None;
    };
    serial::write_fmt(format_args!(
        "WOLFOS_AHCI_BEGIN bdf={:02x}:{:02x}.{} vendor={:#06x} device={:#06x} abar={:#x} bus_master_was_on={}\n",
        function.bus,
        function.device,
        function.function,
        vendor,
        device,
        abar,
        u8::from(original_command & COMMAND_BUS_MASTER != 0),
    ));
    // Memory decoding and bus mastering on, INTx off, for the proof only.
    config_write_u16(function, PCI_COMMAND, original_command | COMMAND_MEMORY | COMMAND_BUS_MASTER | COMMAND_INTX_DISABLE);
    let outcome = run(&frames, body);
    let quiesced = quiesce(function, original_command);
    // Frames go back only once the device can no longer master the bus;
    // otherwise they are kept, as a device still running may write them.
    let returned = quiesced && frames.release() && pmm::statistics().allocated_frames == frames_before;
    let unmapped = unmap_device_page(&mut mapper, ABAR_SLOT, abar);
    let reason = match (&outcome, quiesced, returned, unmapped) {
        (Err(reason), ..) => *reason,
        (Ok(_), false, ..) => "bus_master_not_cleared",
        (Ok(_), true, false, _) => "frames_not_returned",
        (Ok(_), true, true, false) => "unmap_failed",
        (Ok(_), true, true, true) => {
            let found = outcome.ok()?;
            let id = &found.0.identity;
            serial::write_fmt(format_args!(
                "WOLFOS_AHCI_HBA version={:#010x} ports={} slots={} s64a={} implemented={:#x} disk_port={} atapi_ports={}\n",
                found.0.version,
                found.0.caps.ports,
                found.0.caps.slots,
                u8::from(found.0.caps.wide),
                found.0.implemented,
                found.0.port,
                found.0.atapi_ports,
            ));
            serial::write_fmt(format_args!(
                "WOLFOS_AHCI_IDENTIFY serial=\"{}\" model=\"{}\" firmware=\"{}\" sectors={} sector_bytes={}\n",
                text(&id.serial),
                text(&id.model),
                text(&id.firmware),
                id.sectors,
                id.sector_bytes,
            ));
            return Some(found);
        }
    };
    fail(reason);
    None
}

/// One sector of the disk through one polled command: the block device
/// WolfFS runs on (ADR-0385).
#[cfg(feature = "ahci-wolffs-smoke")]
impl Port<'_> {
    pub(crate) fn read_sector(&mut self, lba: u64, block: &mut [u8]) -> Result<(), &'static str> {
        let page = self.frames.page(DATA_A);
        page[..SECTOR].fill(MARK);
        self.require(0, layout::ATA_READ_DMA_EXT, lba, 1, Some((DATA_A, 0)), "read_failed")?;
        block.copy_from_slice(&self.frames.page(DATA_A)[..SECTOR]);
        Ok(())
    }

    pub(crate) fn write_sector(&mut self, lba: u64, block: &[u8]) -> Result<(), &'static str> {
        self.frames.page(DATA_C)[..SECTOR].copy_from_slice(block);
        self.require(1, layout::ATA_WRITE_DMA_EXT, lba, 1, Some((DATA_C, 0)), "write_failed")
    }

    pub(crate) fn flush(&mut self) -> Result<(), &'static str> {
        self.require(2, layout::ATA_FLUSH_CACHE_EXT, 0, 0, None, "flush_failed")
    }

    /// A page the device never transfers into, for the caller's work.
    pub(crate) fn spare(&self) -> &'static mut [u8; PAGE_BYTES] {
        self.frames.page(DATA_B)
    }

    /// The rest of the identify page once IDENTIFY DEVICE is read.
    pub(crate) fn scratch(&self) -> &'static mut [u8] {
        &mut self.frames.page(IDENTIFY)[SECTOR..2 * SECTOR]
    }
}

#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
fn check_page(page: &[u8; PAGE_BYTES], tag: &[u8; 16], lba: u64, scratch: &mut [u8; PAGE_BYTES]) -> bool {
    disk_pattern::fill(tag, lba, scratch);
    page == scratch
}

#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
struct Exercised {
    tail_lba: u64,
    write_lba: u64,
    refused: Refusal,
    slot_reads: u32,
    slots_used: u32,
}

#[cfg(any(feature = "ahci-driver-smoke", all(ahci_translated, not(ahci_desktop))))]
fn exercise(p: &mut Port, identity: &Identity) -> Result<Exercised, &'static str> {
    let frames = p.frames;
    let per_page = u64::from(SECTORS_PER_PAGE);
    if identity.sectors < 3 * per_page {
        return Err("disk_too_small");
    }
    let scratch = frames.page(DATA_B);

    // The first and the last 4 KiB.
    let tail_lba = identity.sectors - per_page;
    for (lba, tag, reason) in [(0, TAG_FIRST, "first_page_mismatch"), (tail_lba, TAG_LAST, "last_page_mismatch")] {
        frames.page(DATA_A).fill(MARK);
        p.require(0, layout::ATA_READ_DMA_EXT, lba, SECTORS_PER_PAGE, Some((DATA_A, 0)), "read_failed")?;
        if !check_page(frames.page(DATA_A), tag, lba, scratch) {
            return Err(reason);
        }
    }

    // Write the second 4 KiB, flush, read it back.
    let write_lba = per_page;
    disk_pattern::fill(TAG_WRITE, write_lba, frames.page(DATA_C));
    p.require(1, layout::ATA_WRITE_DMA_EXT, write_lba, SECTORS_PER_PAGE, Some((DATA_C, 0)), "write_failed")?;
    p.require(2, layout::ATA_FLUSH_CACHE_EXT, 0, 0, None, "flush_failed")?;
    frames.page(DATA_A).fill(MARK);
    p.require(3, layout::ATA_READ_DMA_EXT, write_lba, SECTORS_PER_PAGE, Some((DATA_A, 0)), "readback_failed")?;
    if frames.page(DATA_A) != frames.page(DATA_C) {
        return Err("readback_mismatch");
    }

    // Four reads, one sector each into its own part of DATA_A, in four
    // slots issued with one PxCI write.
    frames.page(DATA_A).fill(MARK);
    for slot in 0..BATCH {
        let at = slot as usize * SECTOR;
        p.prepare(slot, layout::ATA_READ_DMA_EXT, u64::from(slot), 1, frames.dma[DATA_A] + at as u64, layout::SECTOR_BYTES)?;
    }
    p.issue((1 << BATCH) - 1).map_err(|_| "batch_failed")?;
    disk_pattern::fill(TAG_FIRST, 0, scratch);
    let batch_bytes = BATCH as usize * SECTOR;
    if frames.page(DATA_A)[..batch_bytes] != scratch[..batch_bytes] || frames.page(DATA_A)[batch_bytes..].iter().any(|&b| b != MARK) {
        return Err("batch_mismatch");
    }

    // A sector past the end: refused, nothing moved, then the port is
    // recovered (AHCI 6.2.2.1).
    frames.page(DATA_C).fill(MARK);
    let refused = match p.one(0, layout::ATA_READ_DMA_EXT, identity.sectors, 1, Some((DATA_C, 0))) {
        Ok(()) => return Err("out_of_range_read_accepted"),
        Err(refusal) => refusal,
    };
    let (status, _) = layout::task_file(refused.tfd);
    if refused.is & layout::IS_TFES == 0 || status & layout::STS_ERR == 0 {
        return Err("out_of_range_not_a_device_error");
    }
    if refused.moved != 0 || frames.page(DATA_C).iter().any(|&b| b != MARK) {
        return Err("out_of_range_moved_data");
    }
    p.stop()?;
    write32(p.register(layout::PX_CMD), read32(p.register(layout::PX_CMD)) | layout::CMD_FRE);
    p.start()?;

    // Every slot set up, twice over, after the recovery.
    let slot_reads = 2 * p.slots + 3;
    let mut used = 0u32;
    for n in 0..slot_reads {
        let slot = n % p.slots;
        let lba = u64::from(n % SECTORS_PER_PAGE as u32);
        frames.page(DATA_A)[..SECTOR].fill(MARK);
        p.require(slot, layout::ATA_READ_DMA_EXT, lba, 1, Some((DATA_A, 0)), "slot_read_failed")?;
        let at = lba as usize * SECTOR;
        if frames.page(DATA_A)[..SECTOR] != scratch[at..at + SECTOR] {
            return Err("slot_read_mismatch");
        }
        used |= 1 << slot;
    }
    Ok(Exercised { tail_lba, write_lba, refused, slot_reads, slots_used: used.count_ones() })
}

/// BSP only, interrupts disabled, after the APs park.
#[cfg(feature = "ahci-driver-smoke")]
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((_, done, commands)) = session(hhdm, entries, exercise) else {
        return false;
    };
    let (status, error) = layout::task_file(done.refused.tfd);
    serial::write_fmt(format_args!(
        "WOLFOS_AHCI_OK hba_reset=1 read_first=1 read_last=1 tail_lba={} write_lba={} flush=1 write_readback=1 batch_depth={} out_of_range_status={:#04x} out_of_range_error={:#04x} out_of_range_dma=0 recovered=1 slot_reads={} slots_used={} commands={} stopped=1 bus_master_left=0 frames_returned=1 unmapped=1\n",
        done.tail_lba,
        done.write_lba,
        BATCH,
        status,
        error,
        done.slot_reads,
        done.slots_used,
        commands,
    ));
    true
}

/// The driver behind a VT-d domain (ADR-0395): the shared translation proof
/// (`vtd_driver_proof`) maps the frames, maps ABAR, turns bus mastering on
/// and off and checks the unit; this is the driver's part of it.
#[cfg(ahci_translated)]
pub(crate) mod translated {
    use super::{
        DATA_A, DATA_B, DATA_C, FRAMES, Found, Frames, IDENTIFY, LIST, PAGE_BYTES, Port, TABLES, layout,
        read32, run, write32,
    };
    #[cfg(not(ahci_desktop))]
    use super::{Exercised, MARK, TAG_FIRST, check_page, exercise};
    #[cfg(not(ahci_desktop))]
    use crate::serial;
    #[cfg(ahci_desktop)]
    pub(crate) use desktop::{check_read, report};
    #[cfg(all(ahci_desktop, not(protected_desktop)))]
    pub(crate) use desktop::{Evidence, run_translated};
    #[cfg(protected_desktop)]
    pub(crate) use desktop::serve;

    /// Sectors a probe's page takes.
    const SECTORS_PER_PAGE: u16 = (PAGE_BYTES / super::SECTOR) as u16;

    pub(crate) use super::AHCI_CLASS as CLASS;

    /// Least access each frame role needs: (device reads, device writes).
    /// The command list frame holds the headers the HBA reads and writes
    /// back (PRDBC) and the FIS area it writes; the tables are only read.
    pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = {
        let mut access = [(false, false); FRAMES];
        access[LIST] = (true, true);
        access[TABLES] = (true, false);
        access[IDENTIFY] = (false, true);
        access[DATA_A] = (false, true);
        access[DATA_B] = (false, true);
        access[DATA_C] = (true, true);
        #[cfg(ahci_desktop)]
        {
            let mut more = 0;
            while more < wolfos_model::write_behind::LANES - 1 {
                access[super::MORE_IN + more] = (false, true);
                access[super::MORE_OUT + more] = (true, false);
                more += 1;
            }
        }
        access
    };
    /// The frame a good read lands in after the bypass probe, and the read
    /// target the proof revokes: DATA_B is only the CPU's scratch page in
    /// the driver proof, so it is free for the probe.
    pub(crate) const READ_TARGET: usize = DATA_A;
    pub(crate) const REVOKED: usize = DATA_B;

    #[cfg(not(ahci_desktop))]
    pub(crate) struct Evidence {
        found: Found,
        done: Exercised,
        commands: u32,
    }

    /// The started port, for the probes.
    pub(crate) struct Io<'p, 'f> {
        port: &'p mut Port<'f>,
    }

    impl Io<'_, '_> {
        /// Read the first page of the disk into the device address `target`
        /// in slot 0. 0 when the command completed, otherwise the task file
        /// (the port is recovered so the next command can run).
        pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
            let bytes = u32::from(SECTORS_PER_PAGE) * layout::SECTOR_BYTES;
            self.port.prepare(0, layout::ATA_READ_DMA_EXT, 0, SECTORS_PER_PAGE, target, bytes)?;
            match self.port.issue(1) {
                Ok(()) => Ok(0),
                Err(refusal) => {
                    recover(self.port)?;
                    Ok((refusal.tfd as u16).max(1))
                }
            }
        }
    }

    /// Start the port again after an error (AHCI 6.2.2.1).
    fn recover(port: &Port) -> Result<(), &'static str> {
        port.stop()?;
        write32(port.register(layout::PX_CMD), read32(port.register(layout::PX_CMD)) | layout::CMD_FRE);
        port.start()
    }

    /// What a good read of the first page leaves in `role`.
    #[cfg(not(ahci_desktop))]
    pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
        let mut expected = [0u8; PAGE_BYTES];
        if check_page(frames.page(role), TAG_FIRST, 0, &mut expected) { Ok(()) } else { Err("read_mismatch") }
    }

    /// The whole driver proof on `frames`, then `probes` on the started
    /// port. An HBA reset stops whatever firmware left running, so
    /// `controller_was_enabled` reports the HBA's AHCI mode before it.
    #[cfg(not(ahci_desktop))]
    pub(crate) fn run_translated(
        frames: &Frames,
        controller_was_enabled: &mut bool,
        probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
    ) -> Result<Evidence, &'static str> {
        *controller_was_enabled = read32(layout::REG_GHC) & layout::GHC_AE != 0;
        let (found, done, commands) = run(frames, |port, identity| {
            let done = exercise(port, identity)?;
            let frames = port.frames;
            frames.page(DATA_A).fill(MARK);
            probes(&mut Io { port }, frames)?;
            Ok(done)
        })?;
        Ok(Evidence { found, done, commands })
    }

    #[cfg(not(ahci_desktop))]
    pub(crate) fn report(evidence: &Evidence, controller_was_enabled: bool, (read_only, write_only, read_write): (usize, usize, usize)) {
        let (status, error) = layout::task_file(evidence.done.refused.tfd);
        serial::write_fmt(format_args!(
            "WOLFOS_AHCI_IOMMU_DRIVER_OK version={:#010x} serial=\"{}\" sectors={} s64a={} disk_port={} implemented={:#x} atapi_ports={} tail_lba={} write_lba={} flush=1 write_readback=1 batch_depth={} out_of_range_status={:#04x} out_of_range_error={:#04x} recovered=1 slot_reads={} slots_used={} commands={} stopped=1 ahci_mode_was_on={} mapped={} read_only={} write_only={} read_write={} faults_during_io=0\n",
            evidence.found.version,
            super::text(&evidence.found.identity.serial),
            evidence.found.identity.sectors,
            u8::from(evidence.found.caps.wide),
            evidence.found.port,
            evidence.found.implemented,
            evidence.found.atapi_ports,
            evidence.done.tail_lba,
            evidence.done.write_lba,
            super::BATCH,
            status,
            error,
            evidence.done.slot_reads,
            evidence.done.slots_used,
            evidence.commands,
            u8::from(controller_was_enabled),
            FRAMES,
            read_only,
            write_only,
            read_write,
        ));
    }

    /// WolfDesktop with its files on the disk, in the driver proof's place
    /// (ADR-0434).
    #[cfg(ahci_desktop)]
    mod desktop {
        use super::super::{SECTOR};
        use super::{DATA_A, DATA_C, FRAMES, Found, Frames, Io, Port, layout, read32, recover, run};
        #[cfg(not(protected_desktop))]
        use crate::desktop_disk;
        use super::super::{Identity, IDENTIFY, fence, Ordering, receive, wait, write32};
        use crate::desktop_disk::{BLOCK, Command, Drive, Failure, LANES};
        use crate::patience::Patience;
        use crate::serial;

        const _: () = assert!(SECTOR == BLOCK);

        pub(crate) struct Evidence {
            found: Found,
            commands: u32,
        }

        struct Sata<'p, 'f> {
            port: &'p mut Port<'f>,
            identity: Identity,
            /// How long the command in each slot has been under way.
            under_way: [Option<Patience>; SLOTS],
            /// Commands that went when another failed.
            cancelled: u32,
            /// One command at a time until it is known which one fails.
            alone: bool,
            word: layout::Word,
        }

        /// Reads have the first slots, writes the next, the flush the last.
        const SLOTS: usize = 2 * LANES + 1;
        const _: () = assert!(super::super::MORE_OUT - super::super::MORE_IN == LANES - 1 && SLOTS <= super::super::MAX_SLOTS as usize);

        const fn command(slot: usize) -> Command {
            match slot {
                0..LANES => Command::Read(slot),
                slot if slot < 2 * LANES => Command::Write(slot - LANES),
                _ => Command::Flush,
            }
        }

        /// The page a lane reads into, and the one it writes from.
        const fn page_in(lane: usize) -> usize {
            if lane == 0 { DATA_A } else { super::super::MORE_IN + lane - 1 }
        }
        const fn page_out(lane: usize) -> usize {
            if lane == 0 { DATA_C } else { super::super::MORE_OUT + lane - 1 }
        }

        impl Sata<'_, '_> {
            fn start(&mut self, slot: usize, command: u8, lba: u64, role: usize, bytes: usize) -> Result<(), Failure> {
                let buffer = if bytes == 0 { 0 } else { self.port.frames.dma[role] };
                self.port.prepare(slot as u32, command, lba, (bytes / BLOCK) as u16, buffer, bytes as u32).map_err(Failure::Broken)?;
                self.port.start_issue(1 << slot);
                self.under_way[slot] = Some(Patience::new(super::super::WAIT_SPINS / 64));
                Ok(())
            }

            fn mask(&self) -> u32 {
                self.under_way.iter().enumerate().fold(0, |mask, (slot, command)| mask | u32::from(command.is_some()) << slot)
            }

            /// A slot whose command has ended, and how.
            fn look(&mut self) -> Result<Option<(usize, Result<(), Failure>)>, &'static str> {
                if self.cancelled != 0 {
                    let slot = self.cancelled.trailing_zeros() as usize;
                    self.cancelled &= self.cancelled - 1;
                    return Ok(Some((slot, Err(Failure::Cancelled))));
                }
                let at = self.port.frames.at(super::super::LIST, layout::LIST_BYTES + layout::RECEIVED_D2H);
                // SAFETY: a byte of the driver's own list page, which the HBA
                // writes meanwhile and nothing else has a reference to.
                let came = unsafe { at.read_volatile() } == layout::FIS_D2H;
                if came {
                    // SAFETY: as above. A word that comes right now may go
                    // with it: what it tells of is found a tick later.
                    unsafe { at.write_volatile(0) };
                }
                if !self.word.due(came, crate::user_app::ticks()) {
                    return Ok(None);
                }
                let mask = self.mask();
                // The error last: if there is none, what was no longer issued
                // ended well. If there is one nothing is known of any.
                let issued = read32(self.port.register(layout::PX_CI));
                let status = read32(self.port.register(layout::PX_IS));
                fence(Ordering::SeqCst);
                let done = mask & !issued;
                self.word.asked(done != 0);
                if done != 0 && status & layout::IS_FATAL == 0 {
                    // Completion interrupts are off; clear what the commands set.
                    write32(self.port.register(layout::PX_IS), status);
                    let slot = done.trailing_zeros() as usize;
                    self.under_way[slot] = None;
                    return Ok(Some((slot, Ok(()))));
                }
                if status & layout::IS_FATAL == 0 {
                    let mut patient = true;
                    for command in self.under_way.iter_mut().flatten() {
                        patient &= command.still();
                    }
                    return if patient { Ok(None) } else { Err("command_not_completed") };
                }
                // The disk drops all it had. Which one failed is known only
                // if it was alone.
                let tfd = read32(self.port.register(layout::PX_TFD));
                let (state, error) = layout::task_file(tfd);
                serial::write_fmt(format_args!(
                    "WOLFOS_AHCI_COMMAND_REFUSED is={status:#010x} status={state:#04x} error={error:#04x}\n"
                ));
                self.alone = !mask.is_power_of_two();
                if self.alone && status & layout::IS_TFES != 0 {
                    // None of the others may come late to a page used again.
                    self.restart()?;
                    self.cancelled = mask;
                    return self.look();
                }
                if status & layout::IS_TFES == 0 || state & layout::STS_ERR == 0 {
                    return Err("command_not_completed");
                }
                recover(self.port)?;
                self.under_way = [const { None }; SLOTS];
                Ok(Some((mask.trailing_zeros() as usize, Err(Failure::Refused))))
            }
        }

        impl Drive for Sata<'_, '_> {
            fn blocks(&self) -> u64 {
                self.identity.sectors
            }
            fn lanes(&self) -> usize {
                if self.alone { 0 } else { LANES }
            }
            fn start_read(&mut self, lane: usize, lba: u64, count: usize) -> Result<(), Failure> {
                self.start(lane, layout::ATA_READ_DMA_EXT, lba, page_in(lane), count * BLOCK)
            }
            fn take(&mut self, lane: usize, blocks: &mut [u8]) {
                blocks.copy_from_slice(&self.port.frames.page(page_in(lane))[..blocks.len()]);
            }
            fn start_write(&mut self, lane: usize, lba: u64, blocks: &[u8], through: bool) -> Result<(), Failure> {
                self.port.frames.page(page_out(lane))[..blocks.len()].copy_from_slice(blocks);
                let command = if through { layout::ATA_WRITE_DMA_FUA_EXT } else { layout::ATA_WRITE_DMA_EXT };
                self.start(LANES + lane, command, lba, page_out(lane), blocks.len())
            }
            fn writes_through(&self) -> bool {
                self.identity.writes_through
            }
            fn start_flush(&mut self) -> Result<(), Failure> {
                self.start(2 * LANES, layout::ATA_FLUSH_CACHE_EXT, 0, 0, 0)
            }
            fn finished(&mut self) -> Option<(Command, Result<(), Failure>)> {
                match self.look() {
                    Ok(ended) => ended.map(|(slot, outcome)| (command(slot), outcome)),
                    // Which one it says it of makes no difference.
                    Err(why) => Some((Command::Flush, Err(Failure::Broken(why)))),
                }
            }
            /// An HBA reset, which drops every command, and the port brought
            /// up again. It must have the same disk.
            fn restart(&mut self) -> Result<(), &'static str> {
                (self.under_way, self.cancelled) = ([const { None }; SLOTS], 0);
                super::super::reset_hba()?;
                wait(self.port.register(layout::PX_SSTS), layout::link_up).map_err(|_| "link_down_after_reset")?;
                receive(self.port.port, self.port.frames, layout::capabilities(read32(layout::REG_CAP)).wide)?;
                self.port.start()?;
                self.port.require(0, layout::ATA_IDENTIFY, 0, 0, Some((IDENTIFY, 0)), "identify_after_reset_failed")?;
                let again = layout::identify(&self.port.frames.page(IDENTIFY)[..SECTOR]).map_err(|_| "identify_after_reset_unusable")?;
                if (again.serial, again.sectors) != (self.identity.serial, self.identity.sectors) {
                    return Err("other_disk_after_reset");
                }
                serial::write_line("WOLFOS_DISK_RESTARTED bus=ahci");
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

        /// WolfDesktop with its files on the disk, then `probes`.
        #[cfg(not(protected_desktop))]
        pub(crate) fn run_translated(
            frames: &Frames,
            controller_was_enabled: &mut bool,
            probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
        ) -> Result<Evidence, &'static str> {
            serve(frames, controller_was_enabled, |drive| desktop_disk::alone("ahci", drive), probes)
        }

        /// `desktop` with the disk, then `probes` on the started port.
        pub(crate) fn serve(
            frames: &Frames,
            controller_was_enabled: &mut bool,
            desktop: impl FnOnce(&mut dyn Drive) -> Result<(), &'static str>,
            probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
        ) -> Result<Evidence, &'static str> {
            *controller_was_enabled = read32(layout::REG_GHC) & layout::GHC_AE != 0;
            let (found, (), commands) = run(frames, |port, identity| {
                if (port.slots as usize) < SLOTS {
                    return Err("too_few_command_slots");
                }
                desktop(&mut Sata { port, identity: *identity, under_way: [const { None }; SLOTS], cancelled: 0, alone: false, word: layout::Word::NEW })?;
                let mut io = Io { port };
                if io.read(frames.dma[DATA_C])? != 0 {
                    return Err("reference_read_failed");
                }
                probes(&mut io, frames)
            })?;
            Ok(Evidence { found, commands })
        }

        pub(crate) fn report(evidence: &Evidence, controller_was_enabled: bool, (read_only, write_only, read_write): (usize, usize, usize)) {
            serial::write_fmt(format_args!(
                "WOLFOS_AHCI_IOMMU_DESKTOP_OK version={:#010x} serial=\"{}\" s64a={} implemented={:#x} atapi_ports={} blocks={} disk_port={} io_commands={} stopped=1 ahci_mode_was_on={} mapped={} read_only={read_only} write_only={write_only} read_write={read_write} faults_during_io=0\n",
                evidence.found.version,
                super::super::text(&evidence.found.identity.serial),
                u8::from(evidence.found.caps.wide),
                evidence.found.implemented,
                evidence.found.atapi_ports,
                evidence.found.identity.sectors, evidence.found.port, evidence.commands, u8::from(controller_was_enabled), FRAMES,
            ));
        }
    }
}

/// The driver's error paths, driven by faults the host injects into the
/// disk (ADR-0397): a sector whose every read fails, and a read the host
/// holds back until the driver has given up on it.
#[cfg(feature = "ahci-fault-smoke")]
mod faults {
    use super::{DATA_A, DATA_C, IDENTIFY, MARK, Port, Refusal, SECTOR, TAG_FIRST, layout, read32, receive, reset_hba, wait, write32};
    use crate::ahci_layout::Identity;
    use crate::serial;
    use wolfos_model::disk_pattern;

    /// The sector the host's rule fails every read of.
    pub(super) const MEDIA_LBA: u64 = 1024;
    /// Spins the driver waits for a held-back command to land after the
    /// host lets it go, before resetting the HBA.
    const SETTLE_SPINS: u32 = 50_000_000;

    pub(super) struct Faulted {
        pub(super) media: Refusal,
        pub(super) timeout: Refusal,
        /// The command engine stopped when the driver gave up.
        pub(super) stopped: bool,
        /// The held-back read reached the buffer after the driver gave up.
        pub(super) late_dma: bool,
        pub(super) reads_after: u32,
    }

    /// The first sector, which the host patterned, read into DATA_A.
    fn good_read(p: &mut Port, reason: &'static str) -> Result<(), &'static str> {
        p.frames.page(DATA_A).fill(MARK);
        p.require(0, layout::ATA_READ_DMA_EXT, 0, 1, Some((DATA_A, 0)), reason)?;
        let mut expected = [0u8; 4096];
        disk_pattern::fill(TAG_FIRST, 0, &mut expected);
        if p.frames.page(DATA_A)[..SECTOR] != expected[..SECTOR] {
            return Err("read_after_recovery_mismatch");
        }
        Ok(())
    }

    /// Stop the port after a device error and start it again (AHCI
    /// 6.2.2.1).
    fn restart(p: &mut Port) -> Result<(), &'static str> {
        p.stop()?;
        write32(p.register(layout::PX_CMD), read32(p.register(layout::PX_CMD)) | layout::CMD_FRE);
        p.start()
    }

    pub(super) fn exercise(p: &mut Port, _identity: &Identity) -> Result<Faulted, &'static str> {
        // A media error: the device reports it, nothing moves, and the
        // port is recovered for the next command.
        p.frames.page(DATA_C).fill(MARK);
        let media = match p.one(0, layout::ATA_READ_DMA_EXT, MEDIA_LBA, 1, Some((DATA_C, 0))) {
            Ok(()) => return Err("media_error_not_reported"),
            Err(refusal) => refusal,
        };
        let (status, _) = layout::task_file(media.tfd);
        if media.is & layout::IS_TFES == 0 || status & layout::STS_ERR == 0 {
            return Err("media_error_not_a_device_error");
        }
        if p.frames.page(DATA_C).iter().any(|&b| b != MARK) {
            return Err("media_error_moved_data");
        }
        restart(p)?;
        good_read(p, "read_after_media_error_failed")?;

        // A command that never completes: the host holds the read back.
        // The driver gives up, stops the command engine, and must not
        // touch the buffer until the HBA is reset.
        serial::await_host("WOLFOS_AHCI_FAULT stage=hold", b'H')?;
        p.frames.page(DATA_A).fill(MARK);
        let timeout = match p.one(0, layout::ATA_READ_DMA_EXT, 0, 1, Some((DATA_A, 0))) {
            Ok(()) => return Err("held_read_completed"),
            Err(refusal) => refusal,
        };
        if timeout.is & layout::IS_FATAL != 0 {
            return Err("held_read_reported_an_error");
        }
        let stopped = read32(p.register(layout::PX_CMD)) & layout::CMD_CR == 0;
        serial::await_host("WOLFOS_AHCI_FAULT stage=timed_out", b'L')?;
        // The host has let the read go. Whatever it does now lands in a
        // buffer the driver has not reused.
        for _ in 0..SETTLE_SPINS {
            core::hint::spin_loop();
        }
        let late_dma = p.frames.page(DATA_A).iter().any(|&b| b != MARK);
        // Recovery: reset the HBA, bring the port up again, identify the
        // disk and read from it.
        reset_hba()?;
        wait(p.register(layout::PX_SSTS), layout::link_up).map_err(|_| "link_down_after_reset")?;
        receive(p.port, p.frames, layout::capabilities(read32(layout::REG_CAP)).wide)?;
        p.start()?;
        p.require(0, layout::ATA_IDENTIFY, 0, 0, Some((IDENTIFY, 0)), "identify_after_reset_failed")?;
        layout::identify(&p.frames.page(IDENTIFY)[..SECTOR]).map_err(|_| "identify_after_reset_unusable")?;
        let mut reads_after = 0;
        for _ in 0..4 {
            good_read(p, "read_after_reset_failed")?;
            reads_after += 1;
        }
        Ok(Faulted { media, timeout, stopped, late_dma, reads_after })
    }
}

/// BSP only, interrupts disabled, after the APs park.
#[cfg(feature = "ahci-fault-smoke")]
pub fn verify_faults(hhdm: u64, entries: &[&Entry]) -> bool {
    let Some((_, done, commands)) = session(hhdm, entries, faults::exercise) else {
        return false;
    };
    let (media_status, media_error) = layout::task_file(done.media.tfd);
    serial::write_fmt(format_args!(
        "WOLFOS_AHCI_FAULT_OK media_lba={} media_status={:#04x} media_error={:#04x} media_moved={} recovered=1 timeout_is={:#010x} timeout_tfd={:#06x} engine_stopped={} late_dma={} reset=1 identify_again=1 reads_after={} commands={} bus_master_left=0 frames_returned=1 unmapped=1\n",
        faults::MEDIA_LBA,
        media_status,
        media_error,
        done.media.moved,
        done.timeout.is,
        done.timeout.tfd,
        u8::from(done.stopped),
        u8::from(done.late_dma),
        done.reads_after,
        commands,
    ));
    true
}
