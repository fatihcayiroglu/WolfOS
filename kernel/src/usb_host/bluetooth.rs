//! A USB Bluetooth adapter on the desktop, and the keyboards and mice it
//! reaches (ADR-0484).
//!
//! `wolfos_model::bluetooth_devices` decides everything; this moves its
//! packets and hands what is done with a device to the desktop's input.
//! Commands go out on endpoint 0, events come in on the interrupt endpoint,
//! data goes both ways on two bulk endpoints (Bluetooth Core, volume 4 part
//! B). It is polled like all of the host.

use super::*;
use crate::hid_report::KeysLayout;
use wolfos_model::bluetooth::{self as bt, Assembler, Kind as PacketKind, LINKS, Packet};
use wolfos_model::bluetooth_devices::{Devices, Happening};
use wolfos_model::pairing::Cipher;

/// Wireless controller, RF controller, Bluetooth.
pub(super) const CLASS: (u8, u8, u8) = (0xe0, 1, 1);
pub(super) const FRAMES: usize = 4;

/// Of the frames: the bulk endpoints' rings, and what goes over all three.
const RING_IN: usize = 0;
const RING_OUT: usize = 1;
/// Events in one half of it, data in the other.
const INTO: usize = 2;
const DATA_OUT: usize = 3;
const HALF: usize = PAGE_BYTES / 2;

/// Transfers waiting on each inbound endpoint, each one packet long.
const EVENTS_AHEAD: u16 = 16;
/// At most, if the packets are short enough.
const DATA_AHEAD: u16 = 8;
/// Pieces taken at once, so that a flood leaves time for the desktop.
const AT_ONCE: usize = 48;
/// The passkey is shown again after this long, while it can be typed.
const REMIND: u64 = 5_000;

/// The pages only the device writes.
pub(super) const fn written(frame: usize) -> bool {
    frame == INTO
}

/// AES from the RustCrypto project, in its constant-time form.
struct Aes;

impl Cipher for Aes {
    fn aes(&self, key: &[u8; 16], block: [u8; 16]) -> [u8; 16] {
        use aes::cipher::{BlockCipherEncrypt, KeyInit};
        let mut block = block.into();
        aes::Aes128::new(key.into()).encrypt_block(&mut block);
        block.into()
    }

    fn cmac(&self, key: &[u8; 16], message: &[u8]) -> [u8; 16] {
        use cmac::{KeyInit, Mac};
        let mut code = cmac::Cmac::<aes::Aes128>::new(key.into());
        code.update(message);
        code.finalize().into_bytes().into()
    }
}

/// Inbound transfers, each with a buffer of its own; both go around.
struct Inbound {
    pipe: Pipe,
    /// Where its half of the page begins.
    start: usize,
    ahead: u16,
    length: u16,
    /// Transfers finished, and those of them taken and queued again.
    finished: u64,
    taken: u64,
    /// Each buffer's TRB, and what its last transfer brought.
    queued: [u64; EVENTS_AHEAD as usize],
    lengths: [u16; EVENTS_AHEAD as usize],
}

impl Inbound {
    fn slot(&self, count: u64) -> usize {
        (count % u64::from(self.ahead)) as usize
    }

    fn at(&self, slot: usize) -> usize {
        self.start + slot * usize::from(self.length)
    }

    fn waits(&self) -> bool {
        self.taken != self.finished
    }

    fn arrived(&mut self, event: &device::TransferEvent) -> Result<(), &'static str> {
        let slot = self.slot(self.finished);
        if event.trb != self.queued[slot] {
            return Err("bluetooth_out_of_order");
        }
        self.lengths[slot] = device::transferred(self.length, event.code, event.residual).ok_or("bluetooth_transfer_failed")?;
        self.finished += 1;
        Ok(())
    }
}

/// The endpoints of the adapter that is plugged in.
struct Lanes {
    events: Inbound,
    data: Inbound,
    out: Pipe,
    /// The last TRB of data on its way out.
    sending: Option<u64>,
    /// A packet that waits for that.
    held: Option<Packet>,
}

/// What a device that is used is, and what is held down on it.
#[derive(Default)]
struct Input {
    name: bt::Name,
    keys: Option<(KeysLayout, BootDiff, Repeat)>,
    pointer: Option<(PointerLayout, u8)>,
}

/// Something to tell the user.
#[derive(Clone, Copy)]
pub(crate) enum Notice {
    /// To be typed on the device, then Enter.
    Passkey(u32, bt::Name),
    Ready(bt::Name),
    Gone(bt::Name),
    Failed(bt::Name, &'static str),
    /// How many keyboards and mice a look around found.
    Looked(usize),
}

pub(super) struct Radio {
    devices: Devices,
    lanes: Option<Lanes>,
    event: Assembler<{ bt::EVENT_MAX }>,
    acl: Assembler<{ bt::ACL_MAX }>,
    inputs: [Option<Input>; LINKS],
    /// What paired devices know this computer by, made for the first one.
    lasting: Option<[u8; 6]>,
    passkey: Option<(u32, bt::Name, u64)>,
    notices: [Option<Notice>; 6],
}

/// Too large for a stack. Only the host of `serve` uses it.
static mut RADIO: Radio = Radio {
    devices: Devices::OFF,
    lanes: None,
    event: Assembler::events(),
    acl: Assembler::acl(),
    inputs: [const { None }; LINKS],
    lasting: None,
    passkey: None,
    notices: [None; 6],
};

pub(super) fn radio() -> &'static mut Radio {
    // SAFETY: boot CPU only; `Host::new` calls it, for the one host there is.
    unsafe { &mut *(&raw mut RADIO) }
}

fn random<const N: usize>() -> Done<[u8; N]> {
    let mut bytes = [0; N];
    if crate::desktop_session::random(&mut bytes) { Ok(bytes) } else { Err(Why::Device("no_random_numbers")) }
}

impl Radio {
    /// Whether a mouse is there.
    pub(super) fn points(&self) -> bool {
        self.inputs.iter().flatten().any(|input| input.pointer.is_some())
    }

    fn tell(&mut self, notice: Notice) {
        let at = self.notices.iter().position(Option::is_none).unwrap_or_else(|| {
            // The oldest goes where nobody reads them.
            self.notices.rotate_left(1);
            self.notices.len() - 1
        });
        self.notices[at] = Some(notice);
    }

    fn heard(&mut self) -> Option<Notice> {
        let first = self.notices[0].take();
        self.notices.rotate_left(1);
        first
    }

    /// The device on this link is gone: what was held down on it is let go.
    fn release(&mut self, link: usize, input: &mut Queue) {
        let Some(Input { name, keys, pointer }) = self.inputs[link].take() else { return };
        if let Some((_, mut diff, _)) = keys
            && let Outcome::Changes(changes) = diff.feed(0, [0; crate::usb_boot_hid::BOOT_KEYS])
        {
            for key in changes.as_slice() {
                input.push(usb_input::Event::Key { usage: key.usage, down: false });
            }
        }
        if let Some((_, 1..)) = pointer {
            input.push(usb_input::Event::Motion { dx: 0, dy: 0, buttons: 0 });
        }
        self.tell(Notice::Gone(name));
    }

    /// The adapter is gone, and with it every device behind it.
    pub(super) fn end(&mut self, input: &mut Queue) {
        for link in 0..LINKS {
            self.release(link, input);
        }
        self.devices.end();
        (self.lanes, self.passkey) = (None, None);
        (self.event, self.acl) = (Assembler::events(), Assembler::acl());
    }

    /// Judge what a device says its reports are.
    #[inline(never)]
    fn open(&mut self, link: usize) {
        self.devices.host.at = link;
        let (name, proven) = self.devices.who(link);
        let made = match hid_report::parse(self.devices.host.input_map()) {
            Err(error) => Err(error.reason()),
            Ok(map) => {
                let keys = hid_report::keys_layout(&map);
                let pointer = hid_report::pointer_layout(&map);
                match (keys, pointer) {
                    (None, None) => Err("its reports are of no known kind"),
                    // Whoever stands between could type here.
                    (Some(_), None) if !proven => Err("a keyboard has to take a passkey"),
                    (keys, pointer) => Ok(Input {
                        name,
                        keys: keys.filter(|_| proven).map(|layout| (layout, BootDiff::new(), Repeat::new())),
                        pointer: pointer.map(|layout| (layout, 0)),
                    }),
                }
            }
        };
        match made {
            Ok(input) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_BLUETOOTH_READY link={link} keys={} pointer={} proven={} name={}\n",
                    u8::from(input.keys.is_some()), u8::from(input.pointer.is_some()), u8::from(proven), name.as_str(),
                ));
                self.inputs[link] = Some(input);
                self.passkey = None;
                self.devices.accept(link);
                self.tell(Notice::Ready(name));
            }
            Err(why) => {
                let happened = self.devices.refuse(link, why);
                self.happened(happened, 0, &mut Queue::new());
            }
        }
    }

    /// True when something was typed.
    fn happened(&mut self, happening: Option<Happening>, now: u64, input: &mut Queue) -> bool {
        match happening {
            None => {}
            Some(Happening::Looked) => {
                let found = self.devices.found();
                let useful = found.iter().filter(|found| found.input && found.connectable).count();
                serial::write_fmt(format_args!("WOLFOS_BLUETOOTH_LOOKED found={} inputs={useful}\n", found.len()));
                self.tell(Notice::Looked(useful));
            }
            Some(Happening::Passkey(passkey, name)) => self.passkey = Some((passkey, name, now)),
            Some(Happening::Opened(link)) => self.open(link),
            Some(Happening::Report(link)) => return self.report(link, now, input),
            Some(Happening::Gone(link)) => {
                self.release(link, input);
                serial::write_fmt(format_args!("WOLFOS_BLUETOOTH_GONE link={link}\n"));
            }
            Some(Happening::Failed(name, why)) => {
                serial::write_fmt(format_args!("WOLFOS_BLUETOOTH_FAILED reason={why}\n"));
                self.passkey = None;
                self.tell(Notice::Failed(name, why));
            }
        }
        false
    }

    fn report(&mut self, link: usize, now: u64, input: &mut Queue) -> bool {
        self.devices.host.at = link;
        let (Some(Input { keys, pointer, .. }), report) = (&mut self.inputs[link], self.devices.host.value()) else { return false };
        let mut typed = false;
        if let Some((layout, diff, repeat)) = keys
            && let Some((modifiers, held)) = hid_report::decode_keys(layout, report)
            && let Outcome::Changes(changes) = diff.feed(modifiers, held)
        {
            for key in changes.as_slice() {
                typed |= key.down && key.usage < 0xe0;
                repeat.key(key.usage, key.down, now);
                input.push(usb_input::Event::Key { usage: key.usage, down: key.down });
            }
        }
        if let Some((layout, buttons)) = pointer
            && let Some(event) = pointer_event(layout, buttons, report, input)
        {
            input.push(event);
        }
        typed
    }
}

/// What one pointer report says, but for its wheel, which goes to `input`.
fn pointer_event(layout: &PointerLayout, buttons: &mut u8, report: &[u8], input: &mut Queue) -> Option<usb_input::Event> {
    let state = hid_report::decode_pointer(layout, report)?;
    let edge = |field: &hid_report::Field, at| usb_input::place(at, field.logical_min, field.logical_max);
    let event = if layout.absolute {
        usb_input::Event::Place { x: edge(&layout.x.0, state.x)?, y: edge(&layout.y.0, state.y)?, buttons: state.buttons as u8 & 0x7 }
    } else {
        usb_input::Event::Motion { dx: state.x, dy: state.y, buttons: state.buttons as u8 & 0x7 }
    };
    *buttons = state.buttons as u8 & 0x7;
    if state.wheel != 0 {
        input.push(usb_input::Event::Wheel { steps: state.wheel.saturating_neg() });
    }
    Some(event)
}

impl<'a> Host<'a> {
    /// The adapter's place among the devices.
    pub(super) fn radioing(&self) -> Option<usize> {
        self.devices.iter().position(|device| matches!(device, Some(Device { kind: Some(Kind::Bluetooth), .. })))
    }

    /// Nothing that was said over the air stays in the frames. The
    /// controller has them no more.
    pub(super) fn wipe_radio(&mut self) {
        for frame in 0..FRAMES {
            self.frames.page(FIRST_RADIO + frame).fill(0);
        }
    }

    #[inline(never)]
    pub(super) fn set_up_bluetooth(&mut self, index: usize, config: &ConfigSummary, pair: (device::Bulk, device::Bulk)) -> Done<Kind> {
        if self.radioing().is_some() {
            return Err(Why::Device("another_bluetooth_adapter_in_use"));
        }
        let (slot, way) = self.slot(index)?;
        self.wipe_radio();
        let ring = |role: usize| self.caps.reachable(self.frames.dma[role]);
        let (into, out, events) = (ring(FIRST_RADIO + RING_IN)?, ring(FIRST_RADIO + RING_OUT)?, ring(role(index, REPORTS))?);
        let (bulk, dci_in, dci_out) = device::configure_bulk_input(way.root, way.speed, pair, into, out, true)?;
        let (events, dci_events) = device::configure_interrupt_input(way.root, way.speed, config, events, true)?;
        let mut context = device::both_inputs(&bulk, &events);
        way.mark(&mut context)?;
        let input = self.context(&context)?;
        self.succeed("configure_endpoint_failed", |cycle| Ok(device::configure_endpoint(input, slot, cycle)?))?;
        self.tell(index, device::set_configuration(config.value))?;

        let pipe = |dci, role| Pipe { dci, role, ring: TransferRing::new(RING_ENTRIES) };
        let inbound = |dci, role, start, most: u16, length: u16| {
            let ahead = (HALF as u16).checked_div(length).unwrap_or(0).min(most);
            if ahead < 2 {
                return Err(Why::Device("bluetooth_packets_too_large"));
            }
            Ok(Inbound {
                pipe: pipe(dci, role), start, ahead, length, finished: 0, taken: 0,
                queued: [0; EVENTS_AHEAD as usize], lengths: [0; EVENTS_AHEAD as usize],
            })
        };
        let mut lanes = Lanes {
            events: inbound(dci_events, role(index, REPORTS), 0, EVENTS_AHEAD, config.endpoint_max_packet)?,
            data: inbound(dci_in, FIRST_RADIO + RING_IN, HALF, DATA_AHEAD, pair.0.max_packet)?,
            out: pipe(dci_out, FIRST_RADIO + RING_OUT),
            sending: None,
            held: None,
        };
        for inbound in [&mut lanes.events, &mut lanes.data] {
            for at in 0..usize::from(inbound.ahead) {
                let buffer = self.caps.reachable(self.frames.dma[FIRST_RADIO + INTO])? + inbound.at(at) as u64;
                inbound.queued[at] = self.queue(slot, &mut inbound.pipe, buffer, inbound.length)?;
            }
        }
        let lasting = match self.radio.lasting {
            Some(lasting) => lasting,
            None => *self.radio.lasting.insert(random()?),
        };
        self.radio.end(&mut self.input);
        self.radio.devices.begin(random()?, lasting);
        self.radio.lanes = Some(lanes);
        Ok(Kind::Bluetooth)
    }

    /// One transfer of the adapter's has ended.
    pub(super) fn take_radio(&mut self, event: &device::TransferEvent) -> Result<(), &'static str> {
        let Some(lanes) = &mut self.radio.lanes else { return Ok(()) };
        if event.endpoint == lanes.events.pipe.dci {
            return lanes.events.arrived(event);
        }
        if event.endpoint == lanes.data.pipe.dci {
            return lanes.data.arrived(event);
        }
        // Endpoint 0's are waited for where they are asked for.
        if event.endpoint != lanes.out.dci {
            return Ok(());
        }
        match lanes.sending.take_if(|trb| *trb == event.trb) {
            Some(_) if event.code == device::CC_SUCCESS => Ok(()),
            _ => Err("bluetooth_transfer_failed"),
        }
    }

    /// Everything that is due with the adapter.
    #[inline(never)]
    pub(super) fn step_radio(&mut self, index: usize, now: u64) -> Done<()> {
        let slot = self.slot(index)?.0;
        self.radio.devices.tick(now, random()?);
        self.transmit(index, slot)?;
        for _ in 0..AT_ONCE {
            if !self.digest(slot, now)? {
                break;
            }
            self.transmit(index, slot)?;
        }
        if let Some((passkey, name, due)) = &mut self.radio.passkey
            && now >= *due
        {
            *due = now + REMIND;
            let notice = Notice::Passkey(*passkey, *name);
            self.radio.tell(notice);
        }
        for (_, _, repeat) in self.radio.inputs.iter_mut().flatten().filter_map(|input| input.keys.as_mut()) {
            if let Some(usage) = repeat.due(now) {
                self.input.push(usb_input::Event::Key { usage, down: true });
            }
        }
        Ok(())
    }

    /// Hand over what is ready to go: any commands, data one at a time.
    fn transmit(&mut self, index: usize, slot: u8) -> Done<()> {
        loop {
            let Some(lanes) = &mut self.radio.lanes else { return Ok(()) };
            let Some(packet) = lanes.held.take().or_else(|| self.radio.devices.next()) else { return Ok(()) };
            let bytes = packet.bytes();
            if packet.kind == PacketKind::Command {
                let to = self.told(bytes)?;
                // Class request 0 to the device (volume 4 part B, 2.2.2).
                let setup = device::SetupPacket { request_type: 0x20, request: 0, value: 0, index: 0, length: bytes.len() as u16 };
                let done = self.request(index, setup, to);
                // A key may have been in it.
                self.frames.page(INPUT)[TOLD_AT..].fill(0);
                if done? != device::CC_SUCCESS {
                    return Err(Why::Device("bluetooth_command_not_taken"));
                }
            } else if lanes.sending.is_some() {
                lanes.held = Some(packet);
                return Ok(());
            } else {
                let mut out = lanes.out;
                self.frames.page(FIRST_RADIO + DATA_OUT)[..bytes.len()].copy_from_slice(bytes);
                let buffer = self.caps.reachable(self.frames.dma[FIRST_RADIO + DATA_OUT])?;
                let trb = self.queue(slot, &mut out, buffer, bytes.len() as u16)?;
                if let Some(lanes) = &mut self.radio.lanes {
                    (lanes.out, lanes.sending) = (out, Some(trb));
                }
            }
        }
    }

    /// Take the oldest piece that arrived, events before data and data only
    /// while the host takes it: what waits keeps its buffer. False if there
    /// is none.
    fn digest(&mut self, slot: u8, now: u64) -> Done<bool> {
        let Some(lanes) = &self.radio.lanes else { return Ok(false) };
        let is_event = lanes.events.waits();
        if !is_event && !lanes.data.waits() {
            return Ok(false);
        }
        let inbound = if is_event { &lanes.events } else { &lanes.data };
        let place = inbound.slot(inbound.taken);
        let (at, moved) = (inbound.at(place), usize::from(inbound.lengths[place]));
        fence(Ordering::Acquire);
        // A copy: the device must not change what is being checked.
        let mut piece = [0; 512];
        let piece = &mut piece[..moved];
        piece.copy_from_slice(&self.frames.page(FIRST_RADIO + INTO)[at..at + moved]);
        let radio = &mut *self.radio;
        if !is_event && !radio.acl.is_amid() && !radio.devices.host.takes(piece) {
            return Ok(false);
        }
        let mistake = |error: bt::Error| Why::Device(error.reason());
        let happened = if is_event {
            if radio.event.push(piece).map_err(mistake)? { radio.devices.event(&Aes, random()?, radio.event.packet()) } else { Ok(None) }
        } else if radio.acl.push(piece).map_err(mistake)? {
            radio.devices.acl(&Aes, random()?, radio.acl.packet())
        } else {
            Ok(None)
        };
        let typed = radio.happened(happened.map_err(mistake)?, now, &mut self.input);
        if typed {
            self.typed();
        }
        self.counts.reports += u64::from(typed);
        // The buffer is the device's again.
        let buffer = self.caps.reachable(self.frames.dma[FIRST_RADIO + INTO])? + at as u64;
        let Some(mut lanes) = self.radio.lanes.take() else { return Ok(false) };
        let inbound = if is_event { &mut lanes.events } else { &mut lanes.data };
        let queued = self.queue(slot, &mut inbound.pipe, buffer, inbound.length);
        if let Ok(trb) = queued {
            inbound.queued[place] = trb;
            inbound.taken += 1;
        }
        self.radio.lanes = Some(lanes);
        queued.map(|_| true)
    }
}

/// What the user can do with Bluetooth, and see of it.
pub(crate) fn ask_devices<T>(work: impl FnOnce(&mut Devices) -> T) -> Option<T> {
    with(|host| host.radioing().map(|_| work(&mut host.radio.devices))).flatten()
}

/// The same whether an adapter is there or not: who is known.
pub(crate) fn ask_known<T>(work: impl FnOnce(&mut Devices) -> T) -> Option<T> {
    with(|host| work(&mut host.radio.devices))
}

/// What is to be typed on the device that is being paired.
pub(crate) fn passkey() -> Option<(u32, bt::Name)> {
    with(|host| host.radio.passkey.map(|(passkey, name, _)| (passkey, name))).flatten()
}

/// The next thing to tell the user.
pub(crate) fn heard() -> Option<Notice> {
    with(|host| host.radio.heard()).flatten()
}
