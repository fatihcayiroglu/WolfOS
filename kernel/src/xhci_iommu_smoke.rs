//! The xHCI driver and its USB audio (ADR-0427) or Bluetooth (ADR-0430)
//! behind a remapping unit: what the shared translation proofs need from
//! them, behind Intel VT-d (`vtd_driver_proof`) or AMD-Vi
//! (`amdvi_driver_proof`). The whole proof of either runs on I/O virtual
//! addresses, the unplugging and the plug included. The probes then read the
//! device's configuration to addresses the domain denies.
use super::*;
pub(crate) use super::{
    COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, Evidence, FRAMES, Frames, PCI_COMMAND,
};

#[cfg(feature = "usb-audio-smoke")]
use super::audio as class;
#[cfg(bluetooth)]
use super::bluetooth as class;

pub(crate) const TAG: &str = if cfg!(bluetooth) { "BLUETOOTH" } else { "USB_AUDIO" };
pub(crate) const NAME: &str = "xhci";
pub(crate) const CLASS: u32 = XHCI_CLASS;
/// The unit's register pages, after the xHCI proof's own five slots.
pub(crate) const IOMMU_SLOT: u64 = REGISTER_SLOT + 5 * PAGE_BYTES as u64;
pub(crate) const READ_TARGET: usize = FRAMES - 2;
pub(crate) const REVOKED: usize = FRAMES - 1;
/// The status of a read that never completed.
const LOST: u16 = 0xffff;
/// Long enough for any control transfer; a refused one may never end.
const PROBE_SPINS: u64 = WAIT_SPINS / 10;

/// Least access each frame role needs: (device reads, device writes).
pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = {
    const READ: (bool, bool) = (true, false);
    const WRITE: (bool, bool) = (false, true);
    let mut access = [READ; FRAMES]; // DCBAA, ERST, input contexts and rings
    access[EVENTS] = WRITE;
    let mut index = 0;
    while index < MAX_RESET_PORTS {
        access[device_role(index, OUTPUT)] = (true, true);
        access[device_role(index, BUFFER)] = (true, true); // both directions of endpoint 0
        index += 1;
    }
    let mut role = 0;
    while role < FRAMES {
        if class::written(role) { access[role] = WRITE; }
        role += 1;
    }
    access[READ_TARGET] = WRITE;
    access[REVOKED] = WRITE;
    access
};

/// BAR0's register, runtime and doorbell pages, by (slot, physical address),
/// where QEMU's qemu-xhci has them; `run` checks that it does.
pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    let low = dword(0x10);
    if low & 0x7 != 0b100 {
        return Err("bar0_not_64bit_memory");
    }
    let bar0 = u64::from(low & !0xf) | u64::from(dword(0x14)) << 32;
    if bar0 == 0 || bar0 % PAGE_BYTES as u64 != 0 {
        return Err("bar0_not_assigned");
    }
    let page = PAGE_BYTES as u64;
    // This proof polls: MSI-X stays off, and no register written here may
    // lie on its table's page.
    let (_, table, pba) = msix_windows(config)?;
    if [table.page, pba.page].iter().any(|at| (bar0..bar0 + 3 * page).contains(at)) {
        return Err("msix_shares_a_register_page");
    }
    Ok(([(REGISTER_SLOT, bar0), (RUNTIME_SLOT, bar0 + page), (DOORBELL_SLOT, bar0 + 2 * page), (0, 0)], 3))
}

fn registers() -> Result<(Regs, Capabilities), &'static str> {
    let caps = layout::decode_capabilities(core::array::from_fn(|index| Regs::cap(4 * index)), WINDOW)
        .map_err(|error| error.reason())?;
    let runtime = caps.runtime + layout::RT_INTERRUPTER0;
    if caps.port_register(caps.ports) + layout::PORT_STRIDE > PAGE_BYTES
        || page_of(runtime) != PAGE_BYTES as u64
        || page_of(runtime + layout::INTERRUPTER_BYTES - 1) != PAGE_BYTES as u64
        || page_of(caps.doorbell) != 2 * PAGE_BYTES as u64
    {
        return Err("registers_on_unmapped_pages");
    }
    Ok((Regs { cap_length: caps.cap_length, runtime: caps.runtime, doorbell: caps.doorbell }, caps))
}

/// The device's configuration, as enumeration left it in its buffer.
fn configuration(frames: &Frames) -> Result<&'static [u8], &'static str> {
    let page: &'static [u8; PAGE_BYTES] = frames.page(device_role(0, BUFFER));
    let total = device::config_total_length(page).map_err(|error| error.reason())?;
    page.get(..usize::from(total)).ok_or("configuration_too_long")
}

/// The live controller and the device's endpoint 0, for the probes.
pub(crate) struct Io<'a, 'b> {
    controller: &'a mut Controller<'b>,
    slot: u8,
    ring: TransferRing,
    length: u16,
}

impl Io<'_, '_> {
    /// Read the configuration to the device address `target`; 0, or the
    /// completion code of a failure. Endpoint 0 goes on whatever happens.
    pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let (role, slot, length) = (device_role(0, RING), self.slot, self.length);
        let frames = self.controller.frames;
        let first = self.ring.reserve(3).map_err(reason)?;
        let cycle = self.ring.cycle;
        let packet = device::get_descriptor(device::DESCRIPTOR_CONFIGURATION, 0, length);
        frames.write_words(role, first, device::setup_stage(&packet, cycle));
        frames.write_words(role, first + 1, device::data_stage(target, length, true, cycle).map_err(reason)?);
        frames.write_words(role, first + 2, device::status_stage(Some(true), cycle));
        self.controller.regs.ring_doorbell(slot, device::EP0_DCI);
        let status = frames.trb_address(role, first + 2);
        let code = match self.controller.next_trb_within(PROBE_SPINS) {
            Ok(trb) => {
                let event = device::parse_transfer_event(trb.words()).ok_or("unexpected_event_during_transfer")?;
                if (event.slot, event.endpoint) != (slot, device::EP0_DCI) {
                    return Err("transfer_event_for_other_endpoint");
                }
                if event.code == device::CC_SUCCESS {
                    return if event.trb == status { Ok(0) } else { Err("transfer_event_mismatch") };
                }
                u16::from(event.code)
            }
            Err("event_timeout") => LOST,
            Err(why) => return Err(why),
        };
        // Halted, or waiting for a transfer the controller gave up: stop or
        // reset the endpoint, and go on after this transfer.
        let state = device::endpoint_state(frames.read_u32(device_role(0, OUTPUT), device::CONTEXT_BYTES / 4));
        let next = frames.trb_address(role, self.ring.enqueue);
        let halt = |cycle| if state == device::EP_STATE_RUNNING {
            device::stop_endpoint(slot, device::EP0_DCI, cycle)
        } else {
            device::reset_endpoint(slot, device::EP0_DCI, cycle)
        };
        self.command(halt)?;
        self.command(|c| device::set_dequeue(slot, device::EP0_DCI, next, cycle, c))?;
        Ok(code)
    }

    /// A command that must succeed; events of the stopped transfer may come first.
    fn command(&mut self, build: impl FnOnce(bool) -> Result<[u32; 4], device::DeviceError>) -> Result<(), &'static str> {
        let address = self.controller.place(|cycle| build(cycle).map(Trb::from_words).map_err(|error| error.reason()))?;
        loop {
            let trb = self.controller.next_trb()?;
            match layout::parse_event(&trb) {
                Event::CommandCompletion { command, code, .. } if command == address => {
                    return if code == layout::CC_SUCCESS { Ok(()) } else { Err("endpoint0_not_recovered") };
                }
                _ if device::parse_transfer_event(trb.words()).is_some_and(|event| event.slot == self.slot) => {}
                _ => return Err("unexpected_event"),
            }
        }
    }
}

/// `role` holds the configuration and, after it, what was there before.
pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    fence(Ordering::Acquire);
    let whole = configuration(frames)?;
    let (read, rest) = frames.page(role).split_at(whole.len());
    if read == whole && rest.iter().all(|&byte| byte == rest[0]) { Ok(()) } else { Err("read_mismatch") }
}

/// The whole proof, then `probes` on the device plugged in last.
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_, '_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let (regs, caps) = registers()?;
    super::run(frames, regs, caps, None, controller_was_enabled, |controller, port, max_slots| {
        // Rings start anew: nothing the last device left may be read as a TRB.
        for frame in 0..DEVICE_FRAMES { frames.page(device_role(0, frame)).fill(0); }
        fence(Ordering::SeqCst);
        let new = introduce(controller, 0, port, max_slots)?;
        let mut io = Io { controller, slot: new.slot, ring: new.ring, length: new.whole.len() as u16 };
        for role in [READ_TARGET, REVOKED] {
            if io.read(frames.dma[role])? != 0 { return Err("read_before_probes_failed"); }
            check_read(frames, role)?;
        }
        probes(&mut io, frames)?;
        io.command(|cycle| Ok(layout::disable_slot(new.slot, cycle).map_err(|_| device::DeviceError::SlotOutOfRange)?.words()))?;
        frames.write_u64(DCBAA, 8 * usize::from(new.slot), 0);
        Ok(())
    })
}

pub(crate) fn quiesce(function: PciAddress, original_command: u16) -> bool {
    registers().is_ok_and(|(regs, _)| super::quiesce(function, original_command, Some(regs)))
}

pub(crate) fn report(evidence: &Evidence, controller_was_enabled: bool, (read_only, write_only, read_write): (usize, usize, usize)) {
    super::report(evidence);
    serial::write_fmt(format_args!(
        "WOLFOS_{TAG}_IOMMU_DRIVER_OK controller_was_enabled={} mapped={FRAMES} read_only={read_only} write_only={write_only} read_write={read_write} faults_during_io=0\n",
        u8::from(controller_was_enabled),
    ));
}
