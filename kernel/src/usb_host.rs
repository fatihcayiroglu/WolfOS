//! The desktop's USB host (ADR-0474): keyboards, mice, tablets, one disk and
//! one sound device (ADR-0476) on the xHCI controller's ports or behind USB 2 hubs, which may come and go at any time.
//!
//! Everything is done from the desktop's own loop, at each tick of the clock,
//! or when the controller interrupts and once a second if that is all there
//! is to wait for (ADR-0508). A port's device is given time to settle, reset if it needs that, addressed,
//! read and configured. One that fails is reset and tried again twice and
//! then left alone until it is unplugged; the others go on. A controller that
//! stops answering is reset with all its devices, a few times at most, and
//! then left stopped: the desktop runs on without it.
//!
//! The controller reaches only this module's frames, through the remapping
//! unit (ADR-0200). What a device says is parsed by `xhci_device`,
//! `hid_report` and `usb_storage`, which refuse what does not fit.
//!
//! A touchpad that tells of fingers is asked to, and `touchpad` in the model
//! makes out what they mean (ADR-0477).
//!
//! A Bluetooth adapter's keyboards and mice are `bluetooth`'s (ADR-0484), a
//! camera's pictures `camera`'s (ADR-0486), a network `network`'s (ADR-0548).
//!
//! Not here: SuperSpeed hubs, and more than a device's first interface, but
//! for sound, whose interfaces are one function, and a camera, which may have
//! a microphone.

use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering, fence};

use wolfos_model::audio_service::{self, Direction, StreamStats};
use wolfos_model::touchpad::{Frames as Touches, Touchpad};
use wolfos_model::touchscreen::Touchscreen;
use wolfos_model::usb_audio;
use wolfos_model::usb_input::{self, Queue, Repeat};
use wolfos_model::usb_ledger::{self, Entry, Name, State, What, class_name};
use wolfos_model::usb_video;

use crate::desktop_disk::{BLOCK, Command, Drive, Failure};
use crate::hid_report::{self, PointerLayout, touchpad};
use crate::device_bell::{self, Watch};
use crate::device_watch;
use crate::pci::PciAddress;
use crate::usb_audio_stream::{self as sound, Driver as _, Engine, LANES, Place, Roles};
use crate::usb_boot_hid::{BootDiff, Outcome};
use crate::usb_storage::{self as storage, Data, Status};
use crate::xhci_device::{self as device, ConfigSummary, DeviceError, TransferRing};
use crate::xhci_layout::{self as layout, Capabilities, CommandRing, Event, EventRing, PAGE_BYTES, Trb};
use crate::xhci_regs::{
    self as registers, DOORBELL_SLOT, REGISTER_SLOT, RUNTIME_SLOT, Regs, WINDOW, page_of, stop_and_reset, wait,
};
use crate::serial;

pub(crate) mod bluetooth;
pub(crate) mod camera;
pub(crate) mod network;

pub(crate) use crate::xhci_regs::{COMMAND_BUS_MASTER, COMMAND_INTX_DISABLE, COMMAND_MEMORY, PCI_COMMAND};
pub(crate) const NAME: &str = "xhci";
pub(crate) const CLASS: u32 = registers::XHCI_CLASS;

/// Devices at once, hubs among them, and root ports looked at.
const DEVICES: usize = 8;
const PORTS: usize = 16;
/// Hubs at once and the ports of each, which come after the root ports.
const HUBS: usize = 3;
const HUB_PORTS: usize = 8;
const SPOTS: usize = PORTS + HUBS * HUB_PORTS;

/// Frame roles: the controller's own, a shared input context, each device's,
/// the disk's, the sound's, and the two the refusals aim at.
const DCBAA: usize = 0;
const COMMANDS: usize = 1;
const EVENTS: usize = 2;
/// The event ring's second page, which follows the first for the controller.
const MORE_EVENTS: usize = 3;
const ERST: usize = 4;
const INPUT: usize = 5;
const FIRST_DEVICE: usize = 6;
const DEVICE_FRAMES: usize = 4;
/// Of a device: its context, endpoint 0's ring, its interrupt endpoint's
/// ring, and what it sends: control data, then reports at `REPORT_AT`.
const OUTPUT: usize = 0;
const CONTROL: usize = 1;
const REPORTS: usize = 2;
const HEARD: usize = 3;
const FIRST_DISK: usize = FIRST_DEVICE + DEVICES * DEVICE_FRAMES;
const BULK_IN: usize = FIRST_DISK;
const BULK_OUT: usize = FIRST_DISK + 1;
/// What goes to the disk and what comes from it: the wrapper of a command and
/// its status, and up to a page of blocks each way.
const WRAPPER: usize = FIRST_DISK + 2;
const STATUS: usize = FIRST_DISK + 3;
const TO_DISK: usize = FIRST_DISK + 4;
const FROM_DISK: usize = FIRST_DISK + 5;
const FIRST_SOUND: usize = FIRST_DISK + 6;
const SOUND: Roles = Roles::from(FIRST_SOUND);
/// The Bluetooth adapter's.
const FIRST_RADIO: usize = FIRST_SOUND + sound::FRAMES;
/// The camera's.
const FIRST_CAMERA: usize = FIRST_RADIO + bluetooth::FRAMES;
/// The network's.
const FIRST_NETWORK: usize = FIRST_CAMERA + camera::FRAMES;
pub(crate) const READ_TARGET: usize = FIRST_NETWORK + network::FRAMES;
pub(crate) const REVOKED: usize = READ_TARGET + 1;
pub(crate) const FRAMES: usize = REVOKED + 1;

pub(crate) type Frames = registers::Frames<FRAMES>;

const fn role(index: usize, frame: usize) -> usize {
    FIRST_DEVICE + index * DEVICE_FRAMES + frame
}

/// Least access each frame role needs: (device reads, device writes).
pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = {
    const READ: (bool, bool) = (true, false);
    const WRITE: (bool, bool) = (false, true);
    let mut access = [READ; FRAMES];
    access[EVENTS] = WRITE;
    access[MORE_EVENTS] = WRITE;
    let mut index = 0;
    while index < DEVICES {
        access[role(index, OUTPUT)] = (true, true);
        access[role(index, HEARD)] = WRITE;
        index += 1;
    }
    access[STATUS] = WRITE;
    access[FROM_DISK] = WRITE;
    let mut role = FIRST_SOUND;
    while role < READ_TARGET {
        if match role {
            ..FIRST_RADIO => SOUND.written(role),
            ..FIRST_CAMERA => bluetooth::written(role - FIRST_RADIO),
            ..FIRST_NETWORK => camera::written(role - FIRST_CAMERA),
            _ => network::written(role - FIRST_NETWORK),
        } {
            access[role] = WRITE;
        }
        role += 1;
    }
    access[READ_TARGET] = WRITE;
    access[REVOKED] = WRITE;
    access
};

const REPORT_AT: usize = 2048;
const REPORT_BYTES: u16 = 64;
/// What a request tells a device, in the page of the input context, which
/// is far shorter.
const TOLD_AT: usize = PAGE_BYTES - 128;
const COMMAND_ENTRIES: u16 = 32;
/// Room for all that sound and a camera have under way.
const EVENT_ENTRIES: u16 = 512;
const RING_ENTRIES: u16 = (PAGE_BYTES / 16) as u16;
const REPORT_ENTRIES: u16 = 16;

/// Milliseconds: for a device's contacts to settle (USB 2.0, 7.1.7.3), for a
/// port to finish its reset, for one transfer or command, and for a disk's
/// command, which may have to start a motor.
const SETTLE: u64 = 100;
const RESET: u64 = 500;
const TRANSFER: u64 = 500;
const DISK: u64 = 5000;
/// How long the desktop waits at its start for what is plugged in.
const FIRST_LOOK: u64 = 1500;
/// Tries for one device, and for the controller.
const TRIES: u8 = 3;
/// A quarter of a millisecond between two interrupts, in steps of 250 ns.
const APART: u32 = 1000;
const RESTARTS: u8 = 3;
/// Clock reads without the controller's clock moving that say it stopped.
const FROZEN: u32 = 2_000_000;

type Done<T> = Result<T, Why>;

/// Whose fault it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// The device's: the others go on.
    Device(&'static str),
    /// The controller's: nothing more may be asked of it before a reset.
    Controller(&'static str),
}

impl From<&'static str> for Why {
    fn from(why: &'static str) -> Self {
        Self::Device(why)
    }
}

impl From<DeviceError> for Why {
    fn from(error: DeviceError) -> Self {
        Self::Device(error.reason())
    }
}

impl From<layout::LayoutError> for Why {
    fn from(error: layout::LayoutError) -> Self {
        Self::Controller(error.reason())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Port {
    Empty,
    /// A hub's port that was given power, which is good only then.
    Dark { until: u64 },
    /// Something is there; it is looked at when its contacts have settled.
    Settling { until: u64, tries: u8 },
    Resetting { until: u64, tries: u8 },
    InUse { device: usize, tries: u8 },
    /// Failed too often, or nothing here can use it.
    LeftAlone,
}

enum Kind {
    Keyboard { diff: BootDiff, repeat: Repeat },
    Pointer { layout: PointerLayout, buttons: u8 },
    /// Fingers, followed (ADR-0477).
    Touchpad { layout: touchpad::Layout, touches: Touches, pad: Touchpad },
    /// Fingers on a screen (ADR-0485).
    Touchscreen { layout: touchpad::Layout, touches: Touches, screen: Touchscreen },
    Hub { number: usize },
    Disk { blocks: u64, input: Pipe, output: Pipe, tag: u32 },
    /// What it plays and records is the host's `sound`.
    Sound,
    /// What it reaches is the host's `radio`.
    Bluetooth,
    /// What it shows is the host's `camera`; its microphone may be `sound`.
    Camera { sound: bool },
    /// What it carries is the host's `net`.
    Network,
}

impl Kind {
    const fn name(&self) -> &'static str {
        match self {
            Self::Keyboard { .. } => "keyboard",
            Self::Pointer { layout, .. } if layout.absolute => "tablet",
            Self::Pointer { .. } => "mouse",
            Self::Touchpad { .. } => "touchpad",
            Self::Touchscreen { .. } => "touchscreen",
            Self::Hub { .. } => "hub",
            Self::Disk { .. } => "disk",
            Self::Sound => "sound",
            Self::Bluetooth => "Bluetooth",
            Self::Camera { .. } => "camera",
            Self::Network => "network",
        }
    }
}

#[derive(Clone, Copy)]
struct Pipe {
    dci: u8,
    role: usize,
    ring: TransferRing,
}

/// The disk's endpoints, in and out, and the tag of its last command.
type Pipes = (Pipe, Pipe, u32);

/// What a command to the disk waits for.
#[derive(Clone, Copy)]
enum Stage {
    Wrapper,
    Data,
    Status,
}

/// One SCSI command on its way through the bulk endpoints.
#[derive(Clone, Copy)]
struct Scsi {
    slot: u8,
    command: storage::Command,
    stage: Stage,
    /// The transfer under way, and how long it is.
    dci: u8,
    trb: u64,
    length: u16,
    /// Bytes of data that went through.
    moved: u16,
}

impl Scsi {
    /// Whether this event ends its transfer, well or not.
    fn ends(&self, event: &device::TransferEvent) -> bool {
        event.slot == self.slot
            && event.endpoint == self.dci
            && (event.trb == self.trb || !matches!(event.code, device::CC_SUCCESS | device::CC_SHORT_PACKET))
    }
}

/// A command the volume started and has not heard of yet.
struct Started {
    spot: usize,
    scsi: Scsi,
    /// The event its transfer ended with, once it is there.
    heard: Option<device::TransferEvent>,
    until: u64,
}

struct Device {
    way: Way,
    slot: u8,
    control: TransferRing,
    /// The interrupt endpoint, and the transfer waiting on it.
    reports: Option<(Pipe, u16)>,
    waiting: u64,
    kind: Option<Kind>,
}

/// Where a device is: the port it is in, and how the controller gets there.
#[derive(Clone, Copy)]
struct Way {
    spot: usize,
    root: u8,
    /// The ports of the hubs on the way (xHCI 8.9).
    route: u32,
    speed: u32,
    /// The high-speed hub, by its slot and port, that translates for a slower
    /// device.
    translator: Option<(u8, u8)>,
}

impl Way {
    /// The same as WolfDeviceManager names it.
    const fn port(&self) -> usb_ledger::Port {
        usb_ledger::Port { root: self.root, route: self.route }
    }

    /// These in an input context's slot context.
    fn mark(&self, context: &mut [u32]) -> Done<()> {
        device::route_context(context, self.route)?;
        if let Some(translator) = self.translator {
            device::translator_context(context, translator)?;
        }
        Ok(())
    }
}

/// `10` for a root port, `10.2` for port 2 of the hub in it.
impl core::fmt::Display for Way {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.root)?;
        let mut route = self.route;
        while route != 0 {
            write!(f, ".{}", route & 0xf)?;
            route >>= 4;
        }
        Ok(())
    }
}

/// Something is in a port, used or not.
fn came(entry: Entry) {
    device_watch::usb(|ledger| ledger.put(entry));
    device_watch::news(entry, true);
}

/// What a port says of itself now.
struct Now {
    connected: bool,
    enabled: bool,
    resetting: bool,
    /// Something was unplugged or plugged in since it was last asked.
    swapped: bool,
    speed: u32,
}

/// What the desktop is told in all, for its log.
#[derive(Clone, Copy, Default)]
struct Counts {
    plugged: u32,
    unplugged: u32,
    refused: u32,
    reports: u64,
    restarts: u8,
}

pub(crate) struct Host<'a> {
    regs: Regs,
    caps: Capabilities,
    map: layout::PortMap,
    frames: &'a Frames,
    commands: CommandRing,
    events: EventRing,
    spots: [Port; SPOTS],
    devices: [Option<Device>; DEVICES],
    /// Ports to look at again, a bit each.
    look: u64,
    /// Microframes since the start, and the controller's count when last read.
    clock: u64,
    counted: u16,
    frozen: u32,
    input: Queue,
    sound: &'a mut Engine,
    radio: &'a mut bluetooth::Radio,
    camera: &'a mut camera::Camera,
    net: network::Net,
    /// Changes with every sound device that comes or goes.
    sounds: u64,
    started: Option<Started>,
    counts: Counts,
    /// Why it was given up.
    stopped: Option<&'static str>,
    /// What the device being introduced said so far: its numbers and class.
    seen: Option<((u16, u16), u8)>,
    /// The port of the disk the desktop's files are on.
    lent: Option<usize>,
    /// The controller's interrupts, and whether they are asked for now.
    watch: Watch,
    listening: bool,
}

fn opened() -> Result<(Regs, Capabilities), &'static str> {
    let caps = layout::decode_capabilities(core::array::from_fn(|index| Regs::cap(4 * index)), WINDOW)
        .map_err(|error| error.reason())?;
    let runtime = caps.runtime + layout::RT_INTERRUPTER0;
    if caps.port_register(caps.ports) + layout::PORT_STRIDE > PAGE_BYTES
        || page_of(caps.runtime) != PAGE_BYTES as u64
        || page_of(runtime + layout::INTERRUPTER_BYTES - 1) != PAGE_BYTES as u64
        || page_of(caps.doorbell) != 2 * PAGE_BYTES as u64
        || page_of(caps.doorbell + 4 * DEVICES) != 2 * PAGE_BYTES as u64
    {
        return Err("registers_on_unmapped_pages");
    }
    if caps.context_bytes != device::CONTEXT_BYTES {
        return Err("64_byte_contexts_unsupported");
    }
    if usize::from(caps.ports) > PORTS || usize::from(caps.slots) < DEVICES {
        return Err("ports_or_slots_unsupported");
    }
    Ok((Regs { cap_length: caps.cap_length, runtime: caps.runtime, doorbell: caps.doorbell }, caps))
}

/// BAR0's register, runtime and doorbell pages, by (slot, physical address),
/// where QEMU's qemu-xhci has them; `opened` checks that it does.
pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    let low = dword(0x10);
    if low & 0x7 != 0b100 {
        return Err("bar0_not_64bit_memory");
    }
    let page = PAGE_BYTES as u64;
    let bar0 = u64::from(low & !0xf) | u64::from(dword(0x14)) << 32;
    if bar0 == 0 || bar0 % page != 0 {
        return Err("bar0_not_assigned");
    }
    Ok(([(REGISTER_SLOT, bar0), (RUNTIME_SLOT, bar0 + page), (DOORBELL_SLOT, bar0 + 2 * page), (0, 0)], 3))
}

pub(crate) fn quiesce(function: PciAddress, original_command: u16) -> bool {
    registers::quiesce(function, original_command, opened().ok().map(|(regs, _)| regs))
}

/// The event ring, on two pages next to each other as the controller sees them.
fn event_ring(caps: &Capabilities, frames: &Frames) -> Result<EventRing, &'static str> {
    if frames.dma[MORE_EVENTS] != frames.dma[EVENTS] + PAGE_BYTES as u64 {
        return Err("event_pages_apart");
    }
    let error = |error: layout::LayoutError| error.reason();
    EventRing::new(caps.reachable(frames.dma[EVENTS]).map_err(error)?, EVENT_ENTRIES, 2).map_err(error)
}

impl<'a> Host<'a> {
    fn new(
        frames: &'a Frames,
        sound: &'a mut Engine,
        radio: &'a mut bluetooth::Radio,
        camera: &'a mut camera::Camera,
    ) -> Result<Self, &'static str> {
        let (regs, caps) = opened()?;
        let error = |error: layout::LayoutError| error.reason();
        caps.require_no_scratchpad().map_err(error)?;
        let map = layout::walk_protocols(caps.xecp, PAGE_BYTES, caps.ports, Regs::cap).map_err(error)?;
        if !map.covers(caps.ports) {
            return Err("ports_without_protocol");
        }
        // Firmware that has the controller gives it up first.
        if let Some(at) = map.legacy_support {
            Regs::cap_write(at, Regs::cap(at) | layout::LEGSUP_OS_OWNED);
            if !wait(|| Regs::cap(at) & layout::LEGSUP_BIOS_OWNED == 0) {
                return Err("bios_handoff_timeout");
            }
        }
        Ok(Self {
            regs,
            caps,
            map,
            frames,
            commands: CommandRing::new(COMMAND_ENTRIES).map_err(error)?,
            events: event_ring(&caps, frames)?,
            spots: [Port::Empty; SPOTS],
            devices: [const { None }; DEVICES],
            look: 0,
            clock: 0,
            counted: 0,
            frozen: 0,
            input: Queue::new(),
            sound,
            radio,
            camera,
            net: network::Net::new(),
            sounds: 0,
            started: None,
            counts: Counts::default(),
            stopped: None,
            seen: None,
            lent: None,
            watch: Watch::new(device_bell::Of::Usb),
            listening: false,
        })
    }

    /// Reset the controller and start it with empty rings. Every device is
    /// new to it afterwards.
    fn start(&mut self) -> Result<(), &'static str> {
        let error = |error: layout::LayoutError| error.reason();
        let (regs, caps, frames) = (self.regs, self.caps, self.frames);
        stop_and_reset(regs)?;
        if regs.op(layout::OP_PAGESIZE) & 1 == 0 {
            return Err("4k_pages_unsupported");
        }
        // Halted: nothing of the last session may be read as a TRB.
        for role in 0..READ_TARGET {
            frames.page(role).fill(0);
        }
        fence(Ordering::SeqCst);
        regs.op_write(layout::OP_CONFIG, layout::max_slots_enabled(caps.slots, DEVICES as u8));
        regs.op_write64(
            layout::OP_DCBAAP,
            layout::dcbaap(caps.reachable(frames.dma[DCBAA]).map_err(error)?).map_err(error)?,
        );
        self.commands = CommandRing::new(COMMAND_ENTRIES).map_err(error)?;
        let commands = caps.reachable(frames.dma[COMMANDS]).map_err(error)?;
        regs.op_write64(layout::OP_CRCR, layout::crcr(commands, self.commands.cycle).map_err(error)?);
        self.events = event_ring(&caps, frames)?;
        frames.write_u32s(ERST, &layout::erst_entry(self.events.base, EVENT_ENTRIES, 2).map_err(error)?);
        fence(Ordering::SeqCst);
        // Interrupter 0; ERSTBA last, as the specification orders it.
        let rings = device_bell::armed(device_bell::Of::Usb);
        self.watch = Watch::new(device_bell::Of::Usb);
        self.listening = rings;
        regs.ir_write(layout::IR_IMAN, layout::IMAN_IP | if rings { layout::IMAN_IE } else { 0 });
        regs.ir_write(layout::IR_IMOD, APART);
        regs.ir_write(layout::IR_ERSTSZ, 1);
        regs.ir_write64(layout::IR_ERDP, self.events.erdp());
        regs.ir_write64(layout::IR_ERSTBA, caps.reachable(frames.dma[ERST]).map_err(error)?);
        regs.op_write(layout::OP_USBCMD, layout::USBCMD_RS | if rings { layout::USBCMD_INTE } else { 0 });
        if !wait(|| regs.usbsts() & layout::USBSTS_HCH == 0) {
            return Err("run_timeout");
        }
        if rings {
            // Its end shows that they arrive.
            let placement = self.commands.place();
            frames.write_trb(COMMANDS, placement.index, layout::noop_command(placement.cycle));
            regs.ring_command_doorbell();
        }
        self.counted = regs.mfindex();
        self.frozen = 0;
        self.look = (1 << caps.ports) - 1;
        Ok(())
    }

    /// Milliseconds since the start by the controller's own count of
    /// microframes, which goes round every two seconds.
    fn now(&mut self) -> u64 {
        let count = self.regs.mfindex();
        let passed = count.wrapping_sub(self.counted) & 0x3fff;
        self.frozen = if passed == 0 { self.frozen.saturating_add(1) } else { 0 };
        self.counted = count;
        self.clock += u64::from(passed);
        self.clock / 8
    }

    /// The next event, if there is one, its entry handed back.
    fn event(&mut self) -> Option<Trb> {
        let at = self.events.dequeue;
        let trb = self.frames.read_trb(EVENTS + usize::from(at / RING_ENTRIES), at % RING_ENTRIES);
        if !self.events.is_new(&trb) {
            return None;
        }
        let at = self.events.consume();
        self.regs.ir_write64(layout::IR_ERDP, at);
        Some(trb)
    }

    /// Whether the controller itself is in trouble.
    fn healthy(&self) -> Done<()> {
        let status = self.regs.usbsts();
        if status & (layout::USBSTS_HSE | layout::USBSTS_HCE | layout::USBSTS_HCH) != 0 {
            return Err(Why::Controller("controller_error_status"));
        }
        if self.frozen > FROZEN {
            return Err(Why::Controller("controller_clock_stopped"));
        }
        Ok(())
    }

    /// Wait up to `limit` ms for the event `wanted` picks; every other one is
    /// dealt with on the way. None when it does not come.
    fn wait_for<T>(&mut self, limit: u64, wanted: impl Fn(&Trb) -> Option<T>) -> Done<Option<T>> {
        let until = self.now() + limit;
        loop {
            while let Some(trb) = self.event() {
                if let Some(found) = wanted(&trb) {
                    fence(Ordering::Acquire);
                    return Ok(Some(found));
                }
                self.take(&trb);
            }
            self.healthy()?;
            if self.now() >= until {
                return Ok(None);
            }
            core::hint::spin_loop();
        }
    }

    /// One command, done: its completion code and slot.
    fn command(&mut self, build: impl FnOnce(bool) -> Result<[u32; 4], Why>) -> Done<(u8, u8)> {
        let placement = self.commands.place();
        if let Some((index, cycle)) = placement.link {
            self.frames.write_trb(COMMANDS, index, layout::link(self.frames.dma[COMMANDS], cycle)?);
        }
        self.frames.write_words(COMMANDS, placement.index, build(placement.cycle)?);
        self.regs.ring_command_doorbell();
        let address = self.frames.trb_address(COMMANDS, placement.index);
        self.wait_for(TRANSFER, |trb| match layout::parse_event(trb) {
            Event::CommandCompletion { command, code, slot } if command == address => Some((code, slot)),
            _ => None,
        })?
        .ok_or(Why::Controller("command_timeout"))
    }

    fn succeed(&mut self, what: &'static str, build: impl FnOnce(bool) -> Result<[u32; 4], Why>) -> Done<u8> {
        match self.command(build)? {
            (layout::CC_SUCCESS, slot) => Ok(slot),
            _ => Err(Why::Device(what)),
        }
    }

    /// The event ending the transfer whose last TRB is at `trb`, or one of
    /// that endpoint's that says it failed.
    fn transferred(&mut self, slot: u8, dci: u8, trb: u64, limit: u64) -> Done<device::TransferEvent> {
        self.wait_for(limit, |event| {
            device::parse_transfer_event(event.words())
                .filter(|event| event.slot == slot && event.endpoint == dci)
                .filter(|event| event.trb == trb || !matches!(event.code, device::CC_SUCCESS | device::CC_SHORT_PACKET))
        })?
        .ok_or(Why::Device("transfer_timeout"))
    }

    /// One control request on endpoint 0 of device `index`, what it answers
    /// going to `to`, or what it is told coming from there; the completion code. The endpoint goes on whatever
    /// that is: a device may refuse a request and take the next.
    fn request(&mut self, index: usize, packet: device::SetupPacket, to: u64) -> Done<u8> {
        self.exchange(index, packet, to, true)
    }

    /// That; unless `exact`, an answer may be shorter and is none the worse.
    fn exchange(&mut self, index: usize, packet: device::SetupPacket, to: u64, exact: bool) -> Done<u8> {
        let ring_role = role(index, CONTROL);
        let base = self.caps.reachable(self.frames.dma[ring_role])?;
        // Both ways go the same page length at most; none is an answer to
        // nothing.
        let moves = packet.length > 0;
        let reads = packet.device_to_host();
        if reads && !moves {
            return Err(Why::Device("unsupported_control_transfer"));
        }
        let Some(one) = self.devices[index].as_mut() else { return Err(Why::Device("gone")) };
        let slot = one.slot;
        let mut status = 0;
        for stage in 0..3 {
            if stage == 1 && !moves {
                continue;
            }
            let (at, link) = one.control.next_wrapping()?;
            let cycle = one.control.cycle;
            self.frames.write_words(ring_role, at, match stage {
                0 => device::setup_stage(&packet, cycle),
                1 if exact => device::data_stage(to, packet.length, reads, cycle)?,
                1 => device::up_to(device::data_stage(to, packet.length, reads, cycle)?),
                _ => device::status_stage(moves.then_some(reads), cycle),
            });
            if let Some((at, cycle)) = link {
                self.frames.write_trb(ring_role, at, layout::link(base, cycle)?);
            }
            status = self.frames.trb_address(ring_role, at);
        }
        self.regs.ring_doorbell(slot, device::EP0_DCI);
        let done = self.transferred(slot, device::EP0_DCI, status, TRANSFER);
        let ended = |event: device::TransferEvent| {
            event.trb == status && (event.code == device::CC_SUCCESS || !exact && event.code == device::CC_SHORT_PACKET)
        };
        if !matches!(done, Ok(event) if ended(event)) && !matches!(done, Err(Why::Controller(_))) {
            self.resume_control(index)?;
        }
        Ok(done?.code)
    }

    /// Endpoint 0 is halted, or waits for a transfer the controller gave up:
    /// it goes on after it.
    fn resume_control(&mut self, index: usize) -> Done<()> {
        let Some(one) = &self.devices[index] else { return Err(Why::Device("gone")) };
        let (slot, cycle) = (one.slot, one.control.cycle);
        let next = self.frames.trb_address(role(index, CONTROL), one.control.enqueue);
        fence(Ordering::Acquire);
        let state = device::endpoint_state(self.frames.read_u32(role(index, OUTPUT), device::CONTEXT_BYTES / 4));
        self.succeed("endpoint0_not_recovered", |c| {
            Ok(if state == device::EP_STATE_RUNNING {
                device::stop_endpoint(slot, device::EP0_DCI, c)?
            } else {
                device::reset_endpoint(slot, device::EP0_DCI, c)?
            })
        })?;
        self.succeed("endpoint0_not_recovered", |c| Ok(device::set_dequeue(slot, device::EP0_DCI, next, cycle, c)?))?;
        Ok(())
    }

    fn tell(&mut self, index: usize, packet: device::SetupPacket) -> Done<()> {
        match self.request(index, packet, 0)? {
            device::CC_SUCCESS => Ok(()),
            _ => Err(Why::Device("request_refused")),
        }
    }

    fn ask(&mut self, index: usize, packet: device::SetupPacket) -> Done<&'a [u8]> {
        let heard = role(index, HEARD);
        // Of a device that sends no reports yet the whole page is free: a
        // camera's configuration can be long.
        let free = if self.devices[index].as_ref().is_some_and(|device| device.reports.is_none()) { PAGE_BYTES } else { REPORT_AT };
        if usize::from(packet.length) > free {
            return Err(Why::Device("descriptor_too_long"));
        }
        self.frames.page(heard)[..free].fill(0);
        let to = self.caps.reachable(self.frames.dma[heard])?;
        match self.request(index, packet, to)? {
            device::CC_SUCCESS => Ok(&self.frames.page(heard)[..usize::from(packet.length)]),
            device::CC_SHORT_PACKET => Err(Why::Device("short_descriptor")),
            _ => Err(Why::Device("request_refused")),
        }
    }

    /// An answer of at most so many bytes; what did not come is 0.
    fn ask_up_to(&mut self, index: usize, packet: device::SetupPacket) -> Done<&'a [u8]> {
        let (heard, length) = (role(index, HEARD), usize::from(packet.length));
        if length > REPORT_AT {
            return Err(Why::Device("descriptor_too_long"));
        }
        self.frames.page(heard)[..REPORT_AT].fill(0);
        let to = self.caps.reachable(self.frames.dma[heard])?;
        match self.exchange(index, packet, to, false)? {
            device::CC_SUCCESS | device::CC_SHORT_PACKET => Ok(&self.frames.page(heard)[..length]),
            _ => Err(Why::Device("request_refused")),
        }
    }

    /// The device on `port`, new in `index`: addressed, read and set up.
    fn introduce(&mut self, index: usize, way: Way) -> Done<()> {
        let speed = way.speed;
        self.seen = None;
        // The slot these frames had is gone: no old TRB may be taken as new.
        for frame in 0..DEVICE_FRAMES {
            self.frames.page(role(index, frame)).fill(0);
        }
        fence(Ordering::SeqCst);
        let slot = self.succeed("enable_slot_failed", |cycle| Ok(layout::enable_slot(cycle).words()))?;
        if slot == 0 || usize::from(slot) > DEVICES {
            return Err(Why::Controller("slot_out_of_range"));
        }
        self.devices[index] =
            Some(Device { way, slot, control: TransferRing::new(RING_ENTRIES), reports: None, waiting: 0, kind: None });
        let output = self.caps.reachable(self.frames.dma[role(index, OUTPUT)])?;
        self.frames.write_u64(DCBAA, 8 * usize::from(slot), output);
        let ring = self.caps.reachable(self.frames.dma[role(index, CONTROL)])?;
        let mut context = device::input_context(way.root, speed, ring, true)?;
        way.mark(&mut context)?;
        let input = self.context(&context)?;
        self.succeed("address_device_failed", |cycle| Ok(device::address_device(input, slot, false, cycle)?))?;

        let prefix = self.ask(index, device::get_descriptor(device::DESCRIPTOR_DEVICE, 0, 8))?;
        let max_packet0 = device::max_packet0_from_prefix(prefix)?;
        if device::ep0_packet_bytes(speed, max_packet0)? != device::default_max_packet0(speed)? {
            let input = self.context(&device::evaluate_ep0_input(max_packet0)?)?;
            self.succeed("evaluate_context_failed", |cycle| Ok(device::evaluate_context(input, slot, cycle)?))?;
        }
        let whole = self.ask(index, device::get_descriptor(device::DESCRIPTOR_DEVICE, 0, device::DEVICE_DESCRIPTOR_BYTES))?;
        let about = device::parse_device_descriptor(whole)?;
        self.seen = Some(((about.vendor, about.product), about.class));
        let header =
            self.ask(index, device::get_descriptor(device::DESCRIPTOR_CONFIGURATION, 0, device::CONFIG_HEADER_BYTES))?;
        let total = device::config_total_length(header)?;
        let whole = self.ask(index, device::get_descriptor(device::DESCRIPTOR_CONFIGURATION, 0, total))?;
        let config = device::parse_configuration(whole)?;
        self.seen = Some(((about.vendor, about.product), config.interface_class));
        let kind = match (config.interface_class, config.interface_subclass, config.interface_protocol) {
            (device::HID_CLASS, ..) => self.set_up_hid(index, &config)?,
            (device::HUB_CLASS, ..) if speed != layout::SPEED_SUPER => self.set_up_hub(index, &config)?,
            (device::MASS_STORAGE_CLASS, device::MASS_STORAGE_SCSI, device::MASS_STORAGE_BOT) => {
                let pair = device::bulk_pair(whole)?;
                self.set_up_disk(index, &config, pair)?
            }
            (usb_audio::CLASS, ..) => {
                let function = self.sound_function(whole, speed)?;
                self.set_up_sound(index, config.value, function)?
            }
            bluetooth::CLASS => {
                let pair = device::bulk_pair(whole)?;
                self.set_up_bluetooth(index, &config, pair)?
            }
            (usb_video::CLASS, ..) => self.set_up_camera(index, config.value, whole, speed)?,
            _ => self.set_up_network(index, about.configurations, whole)?,
        };
        serial::write_fmt(format_args!(
            "WOLFOS_USB_PLUGGED port={way} slot={slot} speed={} id={:04x}:{:04x} kind={}\n",
            layout::speed_name(speed), about.vendor, about.product, kind.name(),
        ));
        self.counts.plugged += 1;
        let ids = Some((about.vendor, about.product));
        let entry = Entry { port: way.port(), ids, kind: kind.name(), name: Name::default(), state: State::InUse };
        if let Some(device) = &mut self.devices[index] {
            device.kind = Some(kind);
        }
        let name = self.name(index, about.product_string)?;
        if !name.as_str().is_empty() {
            serial::write_fmt(format_args!("WOLFOS_USB_NAME port={way} name={}\n", name.as_str()));
        }
        came(Entry { name, ..entry });
        self.listen(index)
    }

    /// What the device calls itself. It works without telling.
    fn name(&mut self, index: usize, string: u8) -> Done<Name> {
        if string == 0 {
            return Ok(Name::default());
        }
        let mut read = |length| match self.ask(index, device::get_string(string, length)) {
            Err(Why::Device(_)) => Ok(None),
            read => read.map(Some),
        };
        let Some(&[length @ (4..), 3]) = read(2)? else { return Ok(Name::default()) };
        Ok(read(length.into())?.map_or(Name::default(), Name::from_descriptor))
    }

    fn context(&self, words: &[u32]) -> Done<u64> {
        self.frames.write_u32s(INPUT, words);
        fence(Ordering::SeqCst);
        Ok(self.caps.reachable(self.frames.dma[INPUT])?)
    }

    fn slot(&self, index: usize) -> Done<(u8, Way)> {
        self.devices[index].as_ref().map(|device| (device.slot, device.way)).ok_or(Why::Device("gone"))
    }

    /// The one interrupt endpoint of `config` in use, for reports of `length`
    /// bytes; `hub` has that many ports.
    fn set_up_reports(&mut self, index: usize, config: &ConfigSummary, length: u16, hub: Option<u8>) -> Done<()> {
        let (slot, way) = self.slot(index)?;
        if config.endpoint_address & 0x80 == 0 || !(1..=REPORT_BYTES).contains(&length) {
            return Err(Why::Device("report_endpoint_unsupported"));
        }
        let ring = self.caps.reachable(self.frames.dma[role(index, REPORTS)])?;
        let (mut context, dci) = device::configure_interrupt_input(way.root, way.speed, config, ring, true)?;
        way.mark(&mut context)?;
        if let Some(ports) = hub {
            device::hub_context(&mut context, ports)?;
        }
        let input = self.context(&context)?;
        self.succeed("configure_endpoint_failed", |cycle| Ok(device::configure_endpoint(input, slot, cycle)?))?;
        self.tell(index, device::set_configuration(config.value))?;
        if let Some(device) = &mut self.devices[index] {
            let pipe = Pipe { dci, role: role(index, REPORTS), ring: TransferRing::new(REPORT_ENTRIES) };
            device.reports = Some((pipe, length));
        }
        Ok(())
    }

    /// A USB 2 hub (USB 2.0, 11.24): its ports get power and are followed
    /// like the controller's own.
    fn set_up_hub(&mut self, index: usize, config: &ConfigSummary) -> Done<Kind> {
        let taken = |number| {
            self.devices.iter().flatten().any(|device| matches!(device.kind, Some(Kind::Hub { number: one }) if one == number))
        };
        let number = (0..HUBS).find(|&number| !taken(number)).ok_or(Why::Device("too_many_hubs"))?;
        let hub = device::parse_hub_descriptor(self.ask(index, device::get_hub_descriptor())?)?;
        if usize::from(hub.ports) > HUB_PORTS {
            return Err(Why::Device("hub_has_too_many_ports"));
        }
        self.set_up_reports(index, config, (u16::from(hub.ports) + 1).div_ceil(8), Some(hub.ports))?;
        for port in 1..=hub.ports {
            self.tell(index, device::hub_port_feature(true, device::PORT_POWER, port))?;
        }
        let until = self.now() + u64::from(hub.power_on_ms);
        for port in 0..usize::from(hub.ports) {
            self.spots[PORTS + number * HUB_PORTS + port] = Port::Dark { until };
        }
        Ok(Kind::Hub { number })
    }

    fn set_up_hid(&mut self, index: usize, config: &ConfigSummary) -> Done<Kind> {
        self.set_up_reports(index, config, config.endpoint_max_packet, None)?;
        let interface = config.interface_number;
        let bytes = self.ask(index, device::get_report_descriptor(interface, config.report_descriptor_length))?;
        let kind = if let Some(kind) = self.set_up_touchpad(index, config, bytes)? {
            kind
        } else if (config.interface_subclass, config.interface_protocol)
            == (device::HID_SUBCLASS_BOOT, device::HID_PROTOCOL_KEYBOARD)
        {
            if usize::from(config.endpoint_max_packet) < device::BOOT_KEYBOARD_REPORT_BYTES {
                return Err(Why::Device("boot_keyboard_endpoint_too_small"));
            }
            // The boot protocol is the same on every keyboard, whatever its
            // own reports are like.
            self.tell(index, device::hid_set_protocol(interface, true))?;
            Kind::Keyboard { diff: BootDiff::new(), repeat: Repeat::new() }
        } else {
            Kind::Pointer { layout: pointer_layout(bytes)?, buttons: 0 }
        };
        // Reports only when something changed. A device may refuse it: a
        // mouse need not know the request (HID 1.11, 7.2.4).
        let _ = self.request(index, device::hid_set_idle(interface, 0), 0)?;
        Ok(kind)
    }

    /// A touchpad or touch screen that can tell of fingers in reports that its
    /// endpoint holds is made to. One that refuses stays the mouse it is as well.
    #[inline(never)]
    fn set_up_touchpad(&mut self, index: usize, config: &ConfigSummary, descriptor: &[u8]) -> Done<Option<Kind>> {
        let layout = touchpad::layout(descriptor).map_err(|error| Why::Device(error.reason()))?;
        let Some(layout) = layout.filter(|layout| layout.bytes() <= usize::from(config.endpoint_max_packet)) else {
            return Ok(None);
        };
        if let Some((id, told, length)) = layout.mode()? {
            let to = self.told(&told[..length])?;
            let packet = device::hid_set_feature(config.interface_number, id, length as u16);
            if self.request(index, packet, to)? != device::CC_SUCCESS {
                return Ok(None);
            }
        }
        let touches = Touches::new();
        Ok(Some(if layout.screen {
            Kind::Touchscreen { layout, touches, screen: Touchscreen::new(layout.size()) }
        } else {
            Kind::Touchpad { layout, touches, pad: Touchpad::new() }
        }))
    }

    /// Put `bytes` where a request takes them from.
    fn told(&self, bytes: &[u8]) -> Done<u64> {
        let page = self.frames.page(INPUT);
        page[TOLD_AT..].get_mut(..bytes.len()).ok_or(Why::Device("request_too_long"))?.copy_from_slice(bytes);
        fence(Ordering::SeqCst);
        Ok(self.caps.reachable(self.frames.dma[INPUT])? + TOLD_AT as u64)
    }

    /// Something was typed: what touches a pad now may be a palm.
    fn typed(&mut self) {
        let now = self.clock / 8;
        for device in self.devices.iter_mut().flatten() {
            if let Some(Kind::Touchpad { pad, .. }) = &mut device.kind {
                pad.typed(now);
            }
        }
    }

    /// Put one transfer of `length` bytes on a ring that wraps.
    fn queue(&self, slot: u8, pipe: &mut Pipe, buffer: u64, length: u16) -> Done<u64> {
        let base = self.caps.reachable(self.frames.dma[pipe.role])?;
        let (at, link) = pipe.ring.next_wrapping()?;
        self.frames.write_words(pipe.role, at, device::normal_trb(buffer, length, pipe.ring.cycle)?);
        if let Some((link_at, cycle)) = link {
            self.frames.write_trb(pipe.role, link_at, layout::link(base, cycle)?);
        }
        self.regs.ring_doorbell(slot, pipe.dci);
        Ok(self.frames.trb_address(pipe.role, at))
    }

    /// Wait for the device's next report.
    fn listen(&mut self, index: usize) -> Done<()> {
        let to = self.caps.reachable(self.frames.dma[role(index, HEARD)])? + REPORT_AT as u64;
        let Some((slot, (mut pipe, length))) =
            self.devices[index].as_ref().and_then(|device| Some((device.slot, device.reports?)))
        else {
            return Ok(());
        };
        let waiting = self.queue(slot, &mut pipe, to, length)?;
        if let Some(device) = &mut self.devices[index] {
            (device.waiting, device.reports) = (waiting, Some((pipe, length)));
        }
        Ok(())
    }

    /// An event nobody waits for: a port that changed, or a report. One of a
    /// device that is gone means nothing any more.
    fn take(&mut self, trb: &Trb) {
        if let Event::PortStatusChange { port, .. } = layout::parse_event(trb) {
            if (1..=self.caps.ports).contains(&port) {
                self.look |= 1 << (port - 1);
            }
            return;
        }
        let Some(event) = device::parse_transfer_event(trb.words()) else { return };
        if let Some(started) = self.started.as_mut().filter(|started| started.scsi.ends(&event)) {
            started.heard = Some(event);
            return;
        }
        if self.camera.endpoint() == Some(event.endpoint)
            && let Some(index) = self.filming().filter(|&index| self.is_slot(index, event.slot))
        {
            if let Err(why) = self.take_camera(event.slot, &event) {
                self.trouble(index, why);
            }
            return;
        }
        if let Some(index) = self.sounding().filter(|&index| self.is_slot(index, event.slot)) {
            let done = self.sound.take(self.place(), &event).and_then(|()| self.feed());
            if let Err(why) = done {
                self.trouble(index, why);
            }
            return;
        }
        if let Some(index) = self.networking().filter(|&index| self.is_slot(index, event.slot))
            && self.carries(&event)
        {
            if let Err(why) = self.take_network(&event) {
                self.trouble(index, why);
            }
            return;
        }
        if let Some(index) = self.radioing().filter(|&index| self.is_slot(index, event.slot)) {
            if let Err(why) = self.take_radio(&event) {
                self.trouble(index, why);
            }
            return;
        }
        let Some(index) = self.devices.iter().position(|device| {
            device.as_ref().is_some_and(|device| {
                device.slot == event.slot && device.reports.is_some_and(|(pipe, _)| pipe.dci == event.endpoint)
            })
        }) else {
            return;
        };
        let heard = self.report(index, &event).and_then(|()| self.listen(index));
        if let Err(Why::Device(why) | Why::Controller(why)) = heard {
            self.trouble(index, why);
        }
    }

    fn report(&mut self, index: usize, event: &device::TransferEvent) -> Done<()> {
        let now = self.clock / 8;
        let Some(device) = &mut self.devices[index] else { return Ok(()) };
        let Some((_, length)) = device.reports else { return Ok(()) };
        if event.trb != device.waiting {
            return Err(Why::Device("report_out_of_order"));
        }
        let got = device::transferred(length, event.code, event.residual).ok_or(Why::Device("report_failed"))?;
        fence(Ordering::Acquire);
        let page = self.frames.page(role(index, HEARD));
        // A copy: what the device sends next may not change what is read.
        let mut report = [0u8; REPORT_BYTES as usize];
        report[..usize::from(got)].copy_from_slice(&page[REPORT_AT..REPORT_AT + usize::from(got)]);
        let report = &report[..usize::from(got)];
        self.counts.reports += 1;
        let mut typed = false;
        match &mut device.kind {
            Some(Kind::Keyboard { diff, repeat }) => {
                let keys = device::parse_boot_keyboard(report)?;
                if let Outcome::Changes(changes) = diff.feed(keys.modifiers, keys.keys) {
                    for key in changes.as_slice() {
                        // With a modifier held one still points.
                        typed |= key.down && key.usage < 0xe0;
                        repeat.key(key.usage, key.down, now);
                        self.input.push(usb_input::Event::Key { usage: key.usage, down: key.down });
                    }
                }
            }
            Some(Kind::Pointer { layout, buttons }) => {
                // A report of another kind, by its ID, is not the pointer's.
                let Some(state) = hid_report::decode_pointer(layout, report) else { return Ok(()) };
                *buttons = state.buttons as u8 & 0x7;
                let event = if layout.absolute {
                    let edge = |field: &hid_report::Field, at| {
                        usb_input::place(at, field.logical_min, field.logical_max).ok_or(Why::Device("no_range"))
                    };
                    usb_input::Event::Place { x: edge(&layout.x.0, state.x)?, y: edge(&layout.y.0, state.y)?, buttons: *buttons }
                } else {
                    usb_input::Event::Motion { dx: state.x, dy: state.y, buttons: *buttons }
                };
                self.input.push(event);
                if state.wheel != 0 {
                    // HID counts away from the user.
                    self.input.push(usb_input::Event::Wheel { steps: state.wheel.saturating_neg() });
                }
            }
            Some(Kind::Touchpad { layout, touches, pad }) => {
                let Some(report) = layout.read(report) else { return Ok(()) };
                if let Some(contacts) = touches.report(report.said, report.slots.into_iter().take(report.len)) {
                    pad.frame(now, contacts, report.pressed, &mut self.input);
                }
            }
            Some(Kind::Touchscreen { layout, touches, screen }) => {
                let Some(report) = layout.read(report) else { return Ok(()) };
                if let Some(contacts) = touches.report(report.said, report.slots.into_iter().take(report.len)) {
                    screen.frame(now, contacts, &mut self.input);
                }
            }
            Some(Kind::Hub { number }) => {
                // A bit for each port that changed, the first for the hub.
                let bits = report.iter().rev().fold(0u64, |bits, &byte| bits << 8 | u64::from(byte));
                if bits & 1 != 0 {
                    return Err(Why::Device("hub_power_or_current_changed"));
                }
                self.look |= (bits >> 1 & ((1 << HUB_PORTS) - 1)) << (PORTS + *number * HUB_PORTS);
            }
            Some(Kind::Network) => self.net.notice(report),
            _ => {}
        }
        if typed {
            self.typed();
        }
        Ok(())
    }

    /// Neither sound nor pictures of this device are to be used any more:
    /// its streams have ended.
    fn mute(&mut self, index: usize) {
        if self.filming() == Some(index) {
            self.camera.forget();
        }
        if self.networking() == Some(index) {
            self.net.forget();
        }
        if self.sounding() == Some(index) && self.sound.device.is_some() {
            self.sound.forget();
            self.sounds += 1;
        }
    }

    /// A device in use failed: its port is looked at anew.
    fn trouble(&mut self, index: usize, why: &'static str) {
        let Some(way) = self.devices[index].as_ref().map(|device| device.way) else { return };
        serial::write_fmt(format_args!("WOLFOS_USB_TROUBLE port={way} reason={why}\n"));
        device_watch::note(What::Usb(way.port()), why);
        self.mute(index);
        self.started.take_if(|started| started.spot == way.spot);
        // Its slot goes with the next look, never from inside a transfer.
        if let Some(device) = &mut self.devices[index] {
            device.reports = None;
        }
        self.look |= 1 << way.spot;
        self.spots[way.spot] = match self.spots[way.spot] {
            Port::InUse { tries, .. } if tries + 1 < TRIES => Port::Settling { until: 0, tries: tries + 1 },
            _ => {
                device_watch::usb(|ledger| if let Some(entry) = ledger.find(way.port()).copied() {
                    ledger.put(Entry { state: State::Failed(why), ..entry });
                });
                Port::LeftAlone
            }
        };
    }

    /// The controller is let go of while the desktop goes on: nothing of its
    /// devices is to be left in what outlives this host.
    #[inline(never)]
    fn empty(&mut self) {
        for spot in 0..PORTS {
            if let Some(way) = self.devices.iter().flatten().map(|device| device.way).find(|way| way.spot == spot) {
                if self.forget(spot).is_err() {
                    serial::write_fmt(format_args!("WOLFOS_USB_TROUBLE port={way} reason=not_let_go\n"));
                }
                device_watch::usb(|ledger| ledger.gone(way.port()));
            }
        }
    }

    /// Whatever device had the port is gone: what it held is let go.
    fn forget(&mut self, spot: usize) -> Done<()> {
        for index in 0..DEVICES {
            if self.is_spot(index, spot) {
                self.mute(index);
                self.started.take_if(|started| started.spot == spot);
            }
            let Some(device) = self.devices[index].take_if(|device| device.way.spot == spot) else { continue };
            let sound = matches!(device.kind, Some(Kind::Sound | Kind::Camera { sound: true }));
            let camera = matches!(device.kind, Some(Kind::Camera { .. }));
            let radio = matches!(device.kind, Some(Kind::Bluetooth));
            let network = matches!(device.kind, Some(Kind::Network));
            match device.kind {
                // What is behind a hub went with it.
                Some(Kind::Hub { number }) => {
                    device_watch::usb(|ledger| ledger.behind_gone(device.way.port()));
                    for spot in PORTS + number * HUB_PORTS..PORTS + (number + 1) * HUB_PORTS {
                        self.emptied(spot);
                        self.look &= !(1 << spot);
                        self.forget(spot)?;
                    }
                }
                Some(Kind::Keyboard { mut diff, .. }) => {
                    if let Outcome::Changes(changes) = diff.feed(0, [0; crate::usb_boot_hid::BOOT_KEYS]) {
                        for key in changes.as_slice() {
                            self.input.push(usb_input::Event::Key { usage: key.usage, down: false });
                        }
                    }
                }
                Some(Kind::Touchpad { mut pad, .. }) => pad.gone(&mut self.input),
                Some(Kind::Touchscreen { mut screen, .. }) => screen.gone(&mut self.input),
                Some(Kind::Bluetooth) => self.radio.end(&mut self.input),
                Some(Kind::Pointer { buttons: 1.., .. }) => {
                    self.input.push(usb_input::Event::Motion { dx: 0, dy: 0, buttons: 0 });
                }
                _ => {}
            }
            let slot = device.slot;
            let done = self.command(|cycle| Ok(layout::disable_slot(slot, cycle)?.words()))?;
            if done.0 != layout::CC_SUCCESS {
                // It may still use the slot's memory: only a reset ends that.
                return Err(Why::Controller("disable_slot_failed"));
            }
            self.frames.write_u64(DCBAA, 8 * usize::from(slot), 0);
            if sound {
                self.wipe_sound();
            }
            if radio {
                self.wipe_radio();
            }
            if camera {
                self.wipe_camera();
            }
            if network {
                self.wipe_network();
            }
        }
        Ok(())
    }

    fn change(&self, port: u8, bits: u32) {
        let value = layout::port_write(self.regs.portsc(&self.caps, port), bits);
        self.regs.portsc_write(&self.caps, port, value);
    }

    /// The hub a port belongs to, by its device, and its number there.
    fn hub_of(&self, spot: usize) -> Option<(usize, u8)> {
        let own = spot.checked_sub(PORTS)?;
        let index = self.devices.iter().position(|device| {
            matches!(device, Some(Device { kind: Some(Kind::Hub { number }), .. }) if *number == own / HUB_PORTS)
        })?;
        Some((index, (own % HUB_PORTS) as u8 + 1))
    }

    /// How to get to what is in a port and runs at `speed`.
    fn way(&self, spot: usize, speed: u32) -> Done<Way> {
        if spot < PORTS {
            return Ok(Way { spot, root: spot as u8 + 1, route: 0, speed, translator: None });
        }
        let (hub, port) = self.hub_of(spot).ok_or(Why::Device("hub_gone"))?;
        let (slot, over) = self.slot(hub)?;
        let translator = match (speed, over.speed) {
            (layout::SPEED_LOW | layout::SPEED_FULL, layout::SPEED_HIGH) => Some((slot, port)),
            _ => over.translator,
        };
        Ok(Way { spot, root: over.root, route: device::child_route(over.route, port)?, speed, translator })
    }

    /// Ask a port how it is; what changed is acknowledged.
    fn ask_port(&mut self, spot: usize) -> Done<Now> {
        if spot < PORTS {
            let port = spot as u8 + 1;
            let status = layout::port_status(self.regs.portsc(&self.caps, port));
            if status.changes != 0 {
                self.change(port, status.changes);
            }
            return Ok(Now {
                connected: status.connected,
                enabled: status.enabled && status.link_state == layout::PLS_U0,
                resetting: status.in_reset,
                swapped: status.changes & layout::PORTSC_CSC != 0,
                speed: status.speed,
            });
        }
        let (hub, port) = self.hub_of(spot).ok_or(Why::Device("hub_gone"))?;
        let (status, changed) = device::parse_hub_port_status(self.ask(hub, device::hub_port_status(port))?)?;
        // The features that clear a change follow its bit (USB 2.0, 11.24.2).
        for bit in (0..5u16).filter(|bit| changed & 1 << bit != 0) {
            self.tell(hub, device::hub_port_feature(false, 16 + bit, port))?;
        }
        Ok(Now {
            connected: status & device::PORT_STATUS_CONNECTION != 0,
            enabled: status & device::PORT_STATUS_ENABLE != 0,
            resetting: status & device::PORT_STATUS_RESET != 0,
            swapped: changed & 1 != 0,
            speed: device::hub_port_speed(status),
        })
    }

    fn reset_port(&mut self, spot: usize) -> Done<()> {
        if spot < PORTS {
            self.change(spot as u8 + 1, layout::PORTSC_PR);
            return Ok(());
        }
        let (hub, port) = self.hub_of(spot).ok_or(Why::Device("hub_gone"))?;
        self.tell(hub, device::hub_port_feature(true, device::PORT_RESET, port))
    }

    /// Nothing is in this port now.
    fn emptied(&mut self, spot: usize) {
        if let Port::InUse { device, .. } = core::mem::replace(&mut self.spots[spot], Port::Empty)
            && let Some(device) = &self.devices[device]
        {
            serial::write_fmt(format_args!("WOLFOS_USB_UNPLUGGED port={}\n", device.way));
            self.counts.unplugged += 1;
        }
        if let Ok(way) = self.way(spot, 0) {
            device_watch::usb_gone(way.port());
        }
    }

    /// Follow one port a step further. A hub that does not answer for its
    /// port is what failed then.
    fn follow(&mut self, spot: usize) -> Done<()> {
        match (self.step_port(spot), self.hub_of(spot)) {
            (Err(Why::Device(why)), Some((hub, _))) => {
                self.trouble(hub, why);
                Ok(())
            }
            (done, _) => done,
        }
    }

    fn step_port(&mut self, spot: usize) -> Done<()> {
        let bit = 1 << spot;
        let now = self.now();
        if let Port::Dark { until } = self.spots[spot] {
            if now < until {
                return Ok(());
            }
            self.spots[spot] = Port::Empty;
            self.look |= bit;
        }
        let looked = self.look & bit != 0;
        self.look &= !bit;
        if looked {
            let port = self.ask_port(spot)?;
            if !port.connected || port.swapped && self.spots[spot] != Port::Empty {
                self.emptied(spot);
            }
            // What the port says now, and its own events, come first.
            if !matches!(self.spots[spot], Port::InUse { .. }) {
                self.forget(spot)?;
            }
            if port.connected && self.spots[spot] == Port::Empty {
                self.spots[spot] = Port::Settling { until: now + SETTLE, tries: 0 };
            }
        }
        match self.spots[spot] {
            Port::Settling { until, tries } if now >= until => {
                // USB 3 links come up by themselves; a second try resets them too.
                if spot < PORTS && self.map.major_of(spot as u8 + 1) == Some(3) && tries == 0 {
                    let port = self.ask_port(spot)?;
                    if port.enabled {
                        return self.use_port(spot, port.speed, tries);
                    }
                }
                self.reset_port(spot)?;
                self.spots[spot] = Port::Resetting { until: now + RESET, tries };
            }
            Port::Resetting { until, tries } => {
                let port = self.ask_port(spot)?;
                if port.enabled && !port.resetting {
                    return self.use_port(spot, port.speed, tries);
                }
                if !port.connected {
                    self.spots[spot] = Port::Empty;
                } else if now >= until {
                    let way = self.way(spot, port.speed)?;
                    self.refused(way, tries, "port_reset_timeout");
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn refused(&mut self, port: Way, tries: u8, why: &'static str) {
        let again = tries + 1 < TRIES && why != NO_DRIVER && why != "too_many_devices";
        serial::write_fmt(format_args!("WOLFOS_USB_REFUSED port={port} reason={why} again={}\n", u8::from(again)));
        self.spots[port.spot] = if again {
            Port::Settling { until: self.clock / 8 + SETTLE, tries: tries + 1 }
        } else {
            self.counts.refused += 1;
            let (ids, class) = self.seen.take().map_or((None, 0), |(ids, class)| (Some(ids), class));
            let state = if why == NO_DRIVER { State::NoDriver } else { State::Failed(why) };
            came(Entry { port: port.port(), ids, kind: class_name(class), name: Name::default(), state });
            Port::LeftAlone
        };
        if why != NO_DRIVER {
            device_watch::note(What::Usb(port.port()), why);
        }
    }

    fn use_port(&mut self, spot: usize, speed: u32, tries: u8) -> Done<()> {
        let way = self.way(spot, speed)?;
        let Some(index) = self.devices.iter().position(Option::is_none) else {
            self.refused(way, tries, "too_many_devices");
            return Ok(());
        };
        self.spots[spot] = Port::InUse { device: index, tries };
        match self.introduce(index, way) {
            Ok(()) => {
                self.seen = None;
                Ok(())
            }
            Err(Why::Device(why)) => {
                // Unplugged meanwhile, the port's next look says so.
                self.forget(spot)?;
                self.refused(way, tries, why);
                Ok(())
            }
            Err(why) => Err(why),
        }
    }

    /// Whether something streams: it is looked after at each tick, and each
    /// of its transfers would interrupt.
    fn streams(&self) -> bool {
        self.camera.endpoint().is_some() || (0..LANES).any(|lane| self.sound.running(lane))
    }

    /// Whether `poll` has something to do before the controller tells of it.
    fn ticks(&self) -> bool {
        self.stopped.is_none()
            && (!self.watch.trusted()
                || !self.listening
                || self.busy()
                || self.radioing().is_some()
                || self.devices.iter().flatten().any(|device| match &device.kind {
                    Some(Kind::Keyboard { repeat, .. }) => repeat.running(),
                    Some(Kind::Touchscreen { screen, .. }) => screen.waits(),
                    _ => false,
                }))
    }

    /// Have the controller interrupt, or not. What came before it did is
    /// taken here.
    fn listen_to_it(&mut self, on: bool) {
        self.listening = on;
        self.regs.ir_write(layout::IR_IMAN, layout::IMAN_IP | if on { layout::IMAN_IE } else { 0 });
        while on && let Some(trb) = self.event() {
            self.take(&trb);
        }
    }

    /// Everything that is due. The desktop calls it 100 times a second, or
    /// less often while `ticks` says that it may.
    fn poll(&mut self) {
        if self.stopped.is_some() {
            return;
        }
        let Err(Why::Controller(why) | Why::Device(why)) = self.step() else { return };
        self.restart(why);
    }

    fn step(&mut self) -> Done<()> {
        let now = self.now();
        let (rings, mut found) = (self.watch.rings(), false);
        while let Some(trb) = self.event() {
            self.take(&trb);
            found = true;
        }
        if self.listening {
            self.watch.looked(rings, false, found);
        }
        // Polls are far apart: a clock that stands still here has stopped.
        self.healthy()?;
        if let Some(Started { spot, heard: None, until, .. }) = self.started
            && now >= until
            && let Some(index) = (0..DEVICES).find(|&index| self.is_spot(index, spot))
        {
            self.trouble(index, "transfer_timeout");
        }
        for device in self.devices.iter_mut().flatten() {
            match &mut device.kind {
                Some(Kind::Keyboard { repeat, .. }) => {
                    if let Some(usage) = repeat.due(now) {
                        self.input.push(usb_input::Event::Key { usage, down: true });
                    }
                }
                Some(Kind::Touchscreen { screen, .. }) => screen.tick(now, &mut self.input),
                _ => {}
            }
        }
        if let Some(index) = self.radioing() {
            match self.step_radio(index, now) {
                Err(Why::Device(why)) => self.trouble(index, why),
                done => done?,
            }
        }
        if let Some(index) = self.networking() {
            match self.step_network(index) {
                Err(Why::Device(why)) => self.trouble(index, why),
                done => done?,
            }
        }
        for spot in 0..SPOTS {
            self.follow(spot)?;
        }
        if let Some(index) = self.sounding()
            && let Err(why) = self.feed()
        {
            self.trouble(index, why);
        }
        let listen = device_bell::armed(device_bell::Of::Usb) && !self.streams();
        if listen != self.listening {
            self.listen_to_it(listen);
        }
        Ok(())
    }

    /// The controller failed: every device is forgotten, and found again
    /// after a reset, if that helps.
    fn restart(&mut self, why: &'static str) {
        self.counts.restarts += 1;
        device_watch::note(What::UsbController, why);
        device_watch::usb(|ledger| ledger.clear());
        self.started = None;
        let again = self.counts.restarts <= RESTARTS;
        serial::write_fmt(format_args!("WOLFOS_USB_CONTROLLER_FAILED reason={why} again={}\n", u8::from(again)));
        if let Some(index) = self.sounding() {
            self.mute(index);
        }
        self.camera.forget();
        self.net.forget();
        if self.radioing().is_some() {
            self.radio.end(&mut self.input);
        }
        for device in &mut self.devices {
            if let Some(Device { kind: Some(Kind::Keyboard { diff, .. }), .. }) = device
                && let Outcome::Changes(changes) = diff.feed(0, [0; crate::usb_boot_hid::BOOT_KEYS])
            {
                for key in changes.as_slice() {
                    self.input.push(usb_input::Event::Key { usage: key.usage, down: false });
                }
            }
            *device = None;
        }
        self.input.push(usb_input::Event::Motion { dx: 0, dy: 0, buttons: 0 });
        self.spots = [Port::Empty; SPOTS];
        let started = if again { self.start() } else { Err(why) };
        if started.is_ok() {
            self.wipe_sound();
            self.wipe_radio();
            self.wipe_camera();
            self.wipe_network();
        }
        if let Err(why) = started {
            if stop_and_reset(self.regs).is_ok() {
                self.wipe_sound();
                self.wipe_radio();
                self.wipe_camera();
                self.wipe_network();
            }
            self.stopped = Some(why);
            serial::write_fmt(format_args!("WOLFOS_USB_STOPPED reason={why}\n"));
        }
    }

    /// The port the user means, with something in it that may be let go: not
    /// the disk of the desktop's files, nor the hub before it.
    fn spot_at(&mut self, port: usb_ledger::Port) -> Result<usize, &'static str> {
        let at = |host: &Self, spot| host.way(spot, 0).map(|way| way.port()).ok();
        let spot = (0..SPOTS).find(|&spot| at(self, spot) == Some(port) && self.spots[spot] != Port::Empty).ok_or("nothing is in that port")?;
        match self.lent.and_then(|lent| at(self, lent)) {
            Some(lent) if lent == port || lent.behind(port) => Err("the desktop's files are on it"),
            _ => Ok(spot),
        }
    }

    /// Let go of what is in a port. With `again` it is looked at as if it had
    /// just been plugged in; without, not before it was pulled out.
    fn let_go(&mut self, port: usb_ledger::Port, again: bool) -> Result<(), &'static str> {
        if self.stopped.is_some() {
            return Err("the USB controller failed");
        }
        let spot = self.spot_at(port)?;
        if let Err(Why::Controller(why) | Why::Device(why)) = self.forget(spot) {
            self.restart(why);
            return Err(why);
        }
        self.look &= !(1 << spot);
        self.spots[spot] = if again { Port::Settling { until: self.now() + SETTLE, tries: 0 } } else { Port::LeftAlone };
        device_watch::usb(|ledger| if again {
            ledger.gone(port);
        } else if let Some(entry) = ledger.find(port).copied() {
            ledger.put(Entry { state: State::LetGo, ..entry });
        });
        serial::write_fmt(format_args!("WOLFOS_USB_LET_GO port={port} again={}\n", u8::from(again)));
        Ok(())
    }

    /// Whether some port still has a device on its way.
    fn busy(&self) -> bool {
        self.look != 0
            || self
                .spots
                .iter()
                .any(|port| matches!(port, Port::Dark { .. } | Port::Settling { .. } | Port::Resetting { .. }))
    }

    fn set_up_disk(
        &mut self,
        index: usize,
        config: &ConfigSummary,
        pair: (device::Bulk, device::Bulk),
    ) -> Done<Kind> {
        if self.disk().is_some() {
            return Err(Why::Device("another_disk_in_use"));
        }
        let (slot, way) = self.slot(index)?;
        for role in BULK_IN..=FROM_DISK {
            self.frames.page(role).fill(0);
        }
        let (into, out) = (self.caps.reachable(self.frames.dma[BULK_IN])?, self.caps.reachable(self.frames.dma[BULK_OUT])?);
        let (mut context, dci_in, dci_out) =
            device::configure_bulk_input(way.root, way.speed, pair, into, out, true)?;
        way.mark(&mut context)?;
        let input = self.context(&context)?;
        self.succeed("configure_endpoint_failed", |cycle| Ok(device::configure_endpoint(input, slot, cycle)?))?;
        self.tell(index, device::set_configuration(config.value))?;
        let pipe = |dci, role| Pipe { dci, role, ring: TransferRing::new(RING_ENTRIES) };
        let mut pipes = (pipe(dci_in, BULK_IN), pipe(dci_out, BULK_OUT), 0u32);
        let mut tries = 0;
        // It may first have something to say, such as that it was reset.
        while !matches!(self.scsi(slot, &mut pipes, storage::test_unit_ready())?, (Status::Passed { .. }, _)) {
            tries += 1;
            if tries == TRIES {
                return Err(Why::Device("disk_not_ready"));
            }
            self.scsi(slot, &mut pipes, storage::request_sense())?;
        }
        let whole = |(status, moved): (Status, u16), want: u16| {
            if status == (Status::Passed { residue: 0 }) && moved == want { Ok(()) } else { Err(Why::Device("disk_refused")) }
        };
        let data = |bytes: usize| &self.frames.page(FROM_DISK)[..bytes];
        whole(self.scsi(slot, &mut pipes, storage::inquiry())?, storage::INQUIRY_BYTES.into())?;
        let inquiry =
            storage::parse_inquiry(data(storage::INQUIRY_BYTES.into())).map_err(|_| Why::Device("inquiry_unreadable"))?;
        if inquiry.device_type != 0 {
            return Err(Why::Device("not_a_disk"));
        }
        whole(self.scsi(slot, &mut pipes, storage::read_capacity())?, storage::READ_CAPACITY_BYTES as u16)?;
        let (blocks, bytes) = storage::parse_capacity(data(storage::READ_CAPACITY_BYTES as usize))
            .map_err(|_| Why::Device("capacity_unreadable"))?;
        if bytes as usize != BLOCK || blocks == 0 {
            return Err(Why::Device("disk_blocks_not_512_bytes"));
        }
        Ok(Kind::Disk { blocks, input: pipes.0, output: pipes.1, tag: pipes.2 })
    }

    /// Put the transfer of `stage` on its endpoint.
    fn scsi_stage(&mut self, scsi: &mut Scsi, (input, output, _): &mut Pipes, stage: Stage) -> Done<()> {
        let data = u16::try_from(scsi.command.data.length())
            .ok()
            .filter(|&bytes| usize::from(bytes) <= PAGE_BYTES)
            .ok_or(Why::Device("scsi_data_too_long"))?;
        let (pipe, role, length) = match (stage, scsi.command.data) {
            (Stage::Wrapper, _) => (output, WRAPPER, storage::CBW_BYTES as u16),
            (Stage::Data, Data::In(_)) => (input, FROM_DISK, data),
            (Stage::Data, Data::Out(_)) => (output, TO_DISK, data),
            (Stage::Data, Data::None) | (Stage::Status, _) => (input, STATUS, storage::CSW_BYTES as u16),
        };
        let buffer = self.caps.reachable(self.frames.dma[role])?;
        (scsi.stage, scsi.dci, scsi.length) = (stage, pipe.dci, length);
        scsi.trb = self.queue(scsi.slot, pipe, buffer, length)?;
        Ok(())
    }

    /// Start one SCSI command: its wrapper goes out.
    fn scsi_start(&mut self, slot: u8, pipes: &mut Pipes, command: storage::Command) -> Done<Scsi> {
        pipes.2 = pipes.2.wrapping_add(1);
        self.frames.page(WRAPPER)[..storage::CBW_BYTES].copy_from_slice(&command.wrapper(pipes.2));
        let mut scsi = Scsi { slot, command, stage: Stage::Wrapper, dci: 0, trb: 0, length: 0, moved: 0 };
        self.scsi_stage(&mut scsi, pipes, Stage::Wrapper)?;
        Ok(scsi)
    }

    /// Its transfer has ended with `event`: go on to its data and its status.
    /// How the disk did it and how many bytes went, once that is known.
    fn scsi_next(
        &mut self,
        scsi: &mut Scsi,
        pipes: &mut Pipes,
        event: device::TransferEvent,
    ) -> Done<Option<(Status, u16)>> {
        let went = device::transferred(scsi.length, event.code, event.residual).ok_or(Why::Device("bulk_transfer_failed"))?;
        let next = match (scsi.stage, scsi.command.data) {
            (Stage::Wrapper, _) if went != scsi.length => return Err(Why::Device("cbw_short")),
            (Stage::Wrapper, Data::In(_) | Data::Out(_)) => Stage::Data,
            (Stage::Wrapper, Data::None) => Stage::Status,
            (Stage::Data, _) => {
                scsi.moved = went;
                Stage::Status
            }
            (Stage::Status, data) => {
                let said = &self.frames.page(STATUS)[..usize::from(went)];
                return match storage::status(said, pipes.2, data.length()) {
                    Err(_) => Err(Why::Device("csw_invalid")),
                    Ok(Status::PhaseError) => Err(Why::Device("scsi_phase_error")),
                    Ok(status) => Ok(Some((status, scsi.moved))),
                };
            }
        };
        self.scsi_stage(scsi, pipes, next)?;
        Ok(None)
    }

    /// One SCSI command, waited for.
    fn scsi(&mut self, slot: u8, pipes: &mut Pipes, command: storage::Command) -> Done<(Status, u16)> {
        let mut scsi = self.scsi_start(slot, pipes, command)?;
        loop {
            let event = self.transferred(slot, scsi.dci, scsi.trb, DISK)?;
            if let Some(done) = self.scsi_next(&mut scsi, pipes, event)? {
                return Ok(done);
            }
        }
    }

    /// The disk's place among the devices, and its blocks.
    fn disk(&self) -> Option<(usize, u64)> {
        self.devices.iter().enumerate().find_map(|(index, device)| match device.as_ref()?.kind.as_ref()? {
            Kind::Disk { blocks, .. } => Some((index, *blocks)),
            _ => None,
        })
    }

    /// The disk in `spot`, if it is still the one that is there.
    fn disk_in(&self, spot: usize) -> Result<usize, Failure> {
        self.disk().map(|(index, _)| index).filter(|&index| self.is_spot(index, spot)).ok_or(Failure::Broken("unplugged"))
    }

    /// `work` with the slot and the endpoints of the disk at `index`.
    fn piped<T>(&mut self, index: usize, work: impl FnOnce(&mut Self, u8, &mut Pipes) -> Done<T>) -> Done<T> {
        let Some(Device { slot, kind: Some(Kind::Disk { input, output, tag, .. }), .. }) = &self.devices[index] else {
            return Err(Why::Device("gone"));
        };
        let (slot, mut pipes) = (*slot, (*input, *output, *tag));
        let done = work(self, slot, &mut pipes);
        if let Some(Device { kind: Some(Kind::Disk { input, output, tag, .. }), .. }) = &mut self.devices[index] {
            (*input, *output, *tag) = pipes;
        }
        done
    }

    /// What a command came to, for the volume.
    fn judge(&mut self, index: usize, command: storage::Command, done: Done<(Status, u16)>) -> Result<(), Failure> {
        let why = match done {
            Ok((Status::Passed { residue: 0 }, moved)) if u32::from(moved) == command.data.length() => return Ok(()),
            // The sense data that explains it is taken, so that the next
            // command is not refused for it.
            Ok(_) => match self.piped(index, |host, slot, pipes| host.scsi(slot, pipes, storage::request_sense())) {
                Ok(_) => return Err(Failure::Refused),
                Err(why) => why,
            },
            Err(why) => why,
        };
        match why {
            Why::Device(why) => {
                self.trouble(index, why);
                Err(Failure::Broken(why))
            }
            Why::Controller(why) => {
                self.restart(why);
                Err(Failure::Broken(why))
            }
        }
    }

    /// Start one there; `disk_ended` tells how it went.
    fn disk_start(&mut self, spot: usize, command: storage::Command) -> Result<(), Failure> {
        let index = self.disk_in(spot)?;
        if self.started.is_some() {
            return Err(Failure::Broken("two_commands_at_once"));
        }
        let until = self.now() + DISK;
        match self.piped(index, |host, slot, pipes| host.scsi_start(slot, pipes, command)) {
            Ok(scsi) => {
                self.started = Some(Started { spot, scsi, heard: None, until });
                Ok(())
            }
            Err(why) => self.judge(index, command, Err(why)),
        }
    }

    /// Take the command that was started on, as far as it goes without
    /// waiting. None while it is under way.
    fn disk_ended(&mut self, spot: usize) -> Option<Result<(), Failure>> {
        while let Some(trb) = self.event() {
            self.take(&trb);
        }
        // Without it the device is gone, or in trouble that was logged.
        let gone = Failure::Broken("unplugged");
        let Some(started) = &mut self.started else { return Some(Err(gone)) };
        let event = started.heard.take()?;
        fence(Ordering::Acquire);
        let mut scsi = started.scsi;
        let index = match self.disk_in(spot) {
            Ok(index) => index,
            Err(gone) => return Some(Err(gone)),
        };
        let done = self.piped(index, |host, _, pipes| host.scsi_next(&mut scsi, pipes, event));
        let until = self.now() + DISK;
        let done = match done {
            Ok(None) => {
                if let Some(started) = &mut self.started {
                    (started.scsi, started.until) = (scsi, until);
                }
                return None;
            }
            Ok(Some(done)) => Ok(done),
            Err(why) => Err(why),
        };
        self.started = None;
        Some(self.judge(index, scsi.command, done))
    }

    /// The sound device's place among the devices.
    fn sounding(&self) -> Option<usize> {
        self.devices.iter().position(|device| {
            device.as_ref().is_some_and(|device| matches!(device.kind, Some(Kind::Sound | Kind::Camera { sound: true })))
        })
    }

    fn is_slot(&self, index: usize, slot: u8) -> bool {
        self.devices[index].as_ref().is_some_and(|device| device.slot == slot)
    }

    fn is_spot(&self, index: usize, spot: usize) -> bool {
        self.devices[index].as_ref().is_some_and(|device| device.way.spot == spot)
    }

    /// The controller has none of the sound's frames: nothing said stays.
    fn wipe_sound(&mut self) {
        let place = self.place();
        for lane in 0..LANES {
            self.sound.wipe(place, lane);
        }
    }

    /// One request of a class's: what the device answers, or None if it
    /// refused.
    fn class_request(&mut self, index: usize, packet: device::SetupPacket, told: &[u8]) -> Done<Option<&'a [u8]>> {
        let length = usize::from(packet.length);
        let heard = role(index, HEARD);
        let to = if packet.device_to_host() {
            if length > REPORT_AT {
                return Err(Why::Device("unsupported_control_transfer"));
            }
            self.frames.page(heard)[..REPORT_AT].fill(0);
            self.caps.reachable(self.frames.dma[heard])?
        } else {
            let told = told.get(..length).ok_or(Why::Device("unsupported_control_transfer"))?;
            self.told(told)?
        };
        match self.request(index, packet, to)? {
            device::CC_SUCCESS if packet.device_to_host() => Ok(Some(&self.frames.page(heard)[..length])),
            device::CC_SUCCESS => Ok(Some(&[])),
            device::CC_STALL => Ok(None),
            device::CC_SHORT_PACKET => Err(Why::Device("short_descriptor")),
            _ => Err(Why::Device("control_transfer_failed")),
        }
    }

    /// Drop and add isochronous endpoints, of which `last` is the highest;
    /// a camera's own and its microphone's do not know of each other.
    #[inline(never)]
    fn configure_isoch(&mut self, index: usize, drop: u32, add: &[(device::Isoch, u64)], last: u8) -> Done<()> {
        let (slot, way) = self.slot(index)?;
        let camera = self.camera.endpoint().filter(|_| self.filming() == Some(index)).unwrap_or(0);
        let sound = if self.sounding() == Some(index) { self.sound.last(drop) } else { 0 };
        let last = last.max(camera).max(sound);
        let mut context = device::configure_isoch_input(way.root, way.speed, way.route, drop, add, last)?;
        way.mark(&mut context)?;
        let input = self.context(&context)?;
        self.succeed("configure_endpoint_failed", |cycle| Ok(device::configure_endpoint(input, slot, cycle)?))?;
        Ok(())
    }

    /// Give the open streams their packets back.
    fn feed(&mut self) -> Result<(), &'static str> {
        let Some(slot) = self.sounding().and_then(|index| Some(self.devices[index].as_ref()?.slot)) else {
            return Ok(());
        };
        let regs = self.regs;
        self.sound.refill(self.place(), |dci| regs.ring_doorbell(slot, dci))
    }

    #[inline(never)]
    fn sound_function(&self, configuration: &[u8], speed: u32) -> Done<(usb_audio::Function, usb_audio::Speed)> {
        let speed = match speed {
            layout::SPEED_FULL => usb_audio::Speed::Full,
            layout::SPEED_HIGH => usb_audio::Speed::High,
            _ => return Err(Why::Device(NO_DRIVER)),
        };
        // The device is whole; only nothing here can use what it offers.
        let function = usb_audio::parse(configuration, speed).map_err(|error| {
            serial::write_fmt(format_args!("WOLFOS_USB_SOUND_UNUSED reason={}\n", error.reason()));
            Why::Device(NO_DRIVER)
        })?;
        Ok((function, speed))
    }

    #[inline(never)]
    fn set_up_sound(
        &mut self,
        index: usize,
        value: u8,
        (function, speed): (usb_audio::Function, usb_audio::Speed),
    ) -> Done<Kind> {
        if self.sounding().is_some() {
            serial::write_line("WOLFOS_USB_SOUND_UNUSED reason=another_sound_device_in_use");
            return Err(Why::Device(NO_DRIVER));
        }
        self.tell(index, device::set_configuration(value))?;
        self.wipe_sound();
        // `control` finds the device by its kind.
        if let Some(device) = &mut self.devices[index] {
            device.kind = Some(Kind::Sound);
        }
        self.set_up(function, speed)?;
        self.sounds += 1;
        Ok(Kind::Sound)
    }

    /// One stream of the sound device opened or closed; a failure ends it.
    fn stream(&mut self, direction: Direction, open: bool) -> Result<(), audio_service::Error> {
        let Some(index) = self.sounding() else { return Err(audio_service::Error::NoDevice) };
        let done = if open {
            self.open_stream(direction).and_then(|()| Ok(self.feed()?))
        } else {
            self.close_stream(direction)
        };
        let failed = match done {
            Ok(()) => {
                let direction = if direction == Direction::Output { "play" } else { "record" };
                serial::write_fmt(format_args!("WOLFOS_USB_SOUND direction={direction} open={}\n", u8::from(open)));
                return Ok(());
            }
            Err(why) => why,
        };
        match failed {
            Why::Device(why) => self.trouble(index, why),
            Why::Controller(why) => self.restart(why),
        }
        Err(audio_service::Error::Io)
    }

    fn log(&self) {
        let Counts { plugged, unplugged, refused, reports, restarts } = self.counts;
        serial::write_fmt(format_args!(
            "WOLFOS_USB_OK plugged={plugged} unplugged={unplugged} refused={refused} reports={reports} lost={} restarts={restarts} stopped={}\n",
            self.input.lost(), u8::from(self.stopped.is_some()),
        ));
    }
}

impl<'a> sound::Driver<'a, FRAMES> for Host<'a> {
    type Fault = Why;

    fn place(&self) -> Place<'a, FRAMES> {
        Place { frames: self.frames, caps: self.caps, roles: SOUND }
    }

    fn engine(&mut self) -> &mut Engine {
        self.sound
    }

    fn control(&mut self, request: usb_audio::Request) -> Done<Option<&'a [u8]>> {
        let index = self.sounding().ok_or(Why::Device("gone"))?;
        let packet = device::SetupPacket {
            request_type: request.request_type,
            request: request.request,
            value: request.value,
            index: request.index,
            length: request.length,
        };
        self.class_request(index, packet, &request.data)
    }

    fn stop_endpoint(&mut self, dci: u8) -> Done<u8> {
        let index = self.sounding().ok_or(Why::Device("gone"))?;
        let slot = self.slot(index)?.0;
        Ok(self.command(|cycle| Ok(device::stop_endpoint(slot, dci, cycle)?))?.0)
    }

    #[inline(never)]
    fn configure(&mut self, drop: u32, add: &[(device::Isoch, u64)], last: u8) -> Done<()> {
        let index = self.sounding().ok_or(Why::Device("gone"))?;
        self.configure_isoch(index, drop, add, last)
    }
}

const NO_DRIVER: &str = "no_driver";

/// A mouse's or a tablet's reports. In a frame of its own: what is read of a
/// descriptor on the way is large.
#[inline(never)]
fn pointer_layout(descriptor: &[u8]) -> Done<PointerLayout> {
    let parsed = hid_report::parse(descriptor).map_err(|error| Why::Device(error.reason()))?;
    hid_report::pointer_layout(&parsed).ok_or(Why::Device(NO_DRIVER))
}

/// The host while the desktop runs inside `serve`, and whether it is in use
/// now. Boot CPU only, and no interrupt handler comes here.
static HOST: AtomicPtr<Host<'static>> = AtomicPtr::new(core::ptr::null_mut());

/// Whether the desktop drives a USB controller now.
pub(crate) fn serving() -> bool {
    !HOST.load(Ordering::Relaxed).is_null()
}

/// Whether a USB controller in use has to be looked after at each tick.
pub fn ticks() -> bool {
    with(|host| host.ticks()).unwrap_or(false)
}
static IN_USE: AtomicBool = AtomicBool::new(false);
/// Too large for a stack. `serve` alone borrows it, for as long as it runs.
static mut ENGINE: Engine = Engine::new();

fn with<T>(work: impl FnOnce(&mut Host<'static>) -> T) -> Option<T> {
    let host = HOST.load(Ordering::Relaxed);
    if host.is_null() || IN_USE.swap(true, Ordering::Relaxed) {
        return None;
    }
    // SAFETY: `serve` holds the only other way to the host and does not use
    // it while the pointer is set; `IN_USE` keeps this the only borrow.
    let done = work(unsafe { &mut *host });
    IN_USE.store(false, Ordering::Relaxed);
    Some(done)
}

/// Follow the controller; at least 100 times a second.
pub(crate) fn poll() {
    with(|host| host.poll());
}

/// What a USB keyboard or pointer did, in order.
pub(crate) fn input() -> Option<usb_input::Event> {
    with(|host| host.input.pop()).flatten()
}

/// Something was typed on another keyboard, a laptop's own perhaps.
pub(crate) fn typed() {
    with(|host| host.typed());
}

/// Let go of a device, or look at it anew.
pub(crate) fn let_go(port: usb_ledger::Port, again: bool) -> Result<(), &'static str> {
    with(|host| host.let_go(port, again)).unwrap_or(Err("no USB controller is used"))
}

/// Whether there is a touch screen, whose touches move the pointer.
pub(crate) fn touched() -> bool {
    with(|host| host.devices.iter().flatten().any(|device| matches!(device.kind, Some(Kind::Touchscreen { .. })))).unwrap_or(false)
}

/// Whether a USB pointer is there.
pub(crate) fn points() -> bool {
    with(|host| {
        host.devices.iter().flatten().any(|device| matches!(device.kind, Some(Kind::Pointer { .. } | Kind::Touchpad { .. })))
            || host.radio.points()
    })
    .unwrap_or(false)
}

/// The sound device that is plugged in, if one is, for the desktop's mixer
/// (ADR-0476).
pub(crate) struct Sound;

impl audio_service::Backend for Sound {
    fn generation(&self) -> u64 {
        with(|host| host.sounds).unwrap_or(0)
    }
    fn available(&self, direction: Direction) -> bool {
        with(|host| host.sound.available(direction)).unwrap_or(false)
    }
    // The desktop polls the host itself.
    fn open(&mut self, _: usize, direction: Direction) -> Result<(), audio_service::Error> {
        with(|host| match (host.sound.available(direction), host.sound.running(direction as usize)) {
            (false, _) => Err(audio_service::Error::NoDevice),
            (true, true) => Err(audio_service::Error::Busy),
            (true, false) => host.stream(direction, true),
        })
        .unwrap_or(Err(audio_service::Error::NoDevice))
    }
    fn close(&mut self, _: usize, direction: Direction) {
        // One that fails ends the device, which its generation tells.
        with(|host| host.sound.running(direction as usize).then(|| host.stream(direction, false)));
    }
    fn demand(&self) -> usize {
        with(|host| host.sound.demand()).unwrap_or(0)
    }
    fn low(&self) -> usize {
        Engine::LOW
    }
    fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), audio_service::Error> {
        with(|host| host.sound.write(pcm)).unwrap_or(Err(audio_service::Error::NoDevice))
    }
    fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, audio_service::Error> {
        with(|host| host.sound.peek(pcm)).unwrap_or(Err(audio_service::Error::NoDevice))
    }
    fn consume(&mut self, _: usize, bytes: usize) {
        with(|host| host.sound.consume(bytes));
    }
    fn stats(&self, _: usize, direction: Direction) -> StreamStats {
        with(|host| host.sound.stats(direction)).unwrap_or_default()
    }
}

/// The disk on one port, for the desktop's volume. Another one plugged in
/// later is not taken for it.
pub(crate) struct Stick {
    spot: usize,
    blocks: u64,
    under_way: Command,
}

pub(crate) fn stick() -> Option<Stick> {
    with(|host| {
        let (index, blocks) = host.disk()?;
        let spot = host.devices[index].as_ref()?.way.spot;
        host.lent = Some(spot);
        Some(Stick { spot, blocks, under_way: Command::Flush })
    })
    .flatten()
}

/// One command at a time: the stick's protocol has no other way.
impl Drive for Stick {
    fn blocks(&self) -> u64 {
        self.blocks
    }
    fn start_read(&mut self, _: usize, lba: u64, count: usize) -> Result<(), Failure> {
        self.under_way = Command::Read(0);
        let command = storage::read10(lba, count as u16, BLOCK as u32).map_err(|_| Failure::Refused)?;
        with(|host| host.disk_start(self.spot, command)).unwrap_or(Err(Failure::Refused))
    }
    fn take(&mut self, _: usize, blocks: &mut [u8]) {
        with(|host| {
            fence(Ordering::Acquire);
            let length = blocks.len().min(PAGE_BYTES);
            blocks[..length].copy_from_slice(&host.frames.page(FROM_DISK)[..length]);
        });
    }
    fn start_write(&mut self, _: usize, lba: u64, blocks: &[u8], _: bool) -> Result<(), Failure> {
        self.under_way = Command::Write(0);
        let command = storage::write10(lba, (blocks.len() / BLOCK) as u16, BLOCK as u32).map_err(|_| Failure::Refused)?;
        with(|host| {
            host.frames.page(TO_DISK)[..blocks.len()].copy_from_slice(blocks);
            host.disk_start(self.spot, command)
        })
        .unwrap_or(Err(Failure::Refused))
    }
    fn start_flush(&mut self) -> Result<(), Failure> {
        self.under_way = Command::Flush;
        with(|host| host.disk_start(self.spot, storage::synchronize_cache())).unwrap_or(Err(Failure::Refused))
    }
    fn finished(&mut self) -> Option<(Command, Result<(), Failure>)> {
        let ended = with(|host| host.disk_ended(self.spot)).unwrap_or(Some(Err(Failure::Broken("host_gone"))))?;
        Some((self.under_way, ended))
    }
    /// It was unplugged or given up: another one in the port is not this disk.
    fn restart(&mut self) -> Result<(), &'static str> {
        Err("unplugged")
    }
    /// The keyboard is heard, and a transfer that never ends is given up.
    fn waiting(&mut self) {
        poll();
        crate::desktop_session::keep_sounding();
    }
}

/// The live host, for the refusals: the first device's descriptor read to an
/// address of theirs.
pub(crate) struct Io<'h, 'f>(&'h mut Host<'f>);

impl Io<'_, '_> {
    /// 0, or the completion code of a failure. Endpoint 0 goes on whatever
    /// happens.
    pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
        const LOST: u16 = 0xffff;
        let host = &mut *self.0;
        let index = host.devices.iter().position(Option::is_some).ok_or("no_device_to_aim")?;
        let packet = device::get_descriptor(device::DESCRIPTOR_DEVICE, 0, device::DEVICE_DESCRIPTOR_BYTES);
        match host.request(index, packet, target) {
            Ok(device::CC_SUCCESS) => Ok(0),
            Ok(code) => Ok(code.into()),
            Err(Why::Device("transfer_timeout")) => Ok(LOST),
            Err(Why::Device(why) | Why::Controller(why)) => Err(why),
        }
    }
}

/// `role` holds a device descriptor and, after it, what was there before.
pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    fence(Ordering::Acquire);
    let (read, rest) = frames.page(role).split_at(usize::from(device::DEVICE_DESCRIPTOR_BYTES));
    device::parse_device_descriptor(read).map_err(|error| error.reason())?;
    if rest.iter().all(|&byte| byte == rest[0]) { Ok(()) } else { Err("read_mismatch") }
}

/// `desktop` with the controller's devices behind `poll`, `input` and `stick`,
/// then `probes`. What is plugged in now is there when the desktop starts.
#[inline(never)]
pub(crate) fn serve(
    frames: &Frames,
    desktop: impl FnOnce() -> Result<(), &'static str>,
    probes: impl FnOnce(&mut Io<'_, '_>) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // SAFETY: boot CPU only, one session a start, and only here.
    let mut host = Host::new(frames, unsafe { &mut *(&raw mut ENGINE) }, bluetooth::radio(), camera::camera())?;
    host.start()?;
    let until = host.now() + FIRST_LOOK;
    while host.stopped.is_none() && host.busy() && host.now() < until {
        host.poll();
    }
    // SAFETY: only the lifetime changes. The pointer is taken back below,
    // before the borrow of the frames ends.
    let lent = unsafe { core::mem::transmute::<*mut Host<'_>, *mut Host<'static>>(&raw mut host) };
    HOST.store(lent, Ordering::Relaxed);
    let ran = desktop();
    HOST.store(core::ptr::null_mut(), Ordering::Relaxed);
    ran?;
    host.log();
    if crate::desktop_sleep::asleep() {
        host.empty();
    }
    if host.stopped.is_none() {
        probes(&mut Io(&mut host))?;
    }
    Ok(())
}
