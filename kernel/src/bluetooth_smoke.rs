//! A USB Bluetooth controller behind the xHCI driver (ADR-0430), on
//! translated addresses only (`xhci_iommu_smoke`).
//!
//! `wolfos_model::bluetooth` is the host; this moves its packets. Commands go
//! out on endpoint 0, events come in on the interrupt endpoint and data goes
//! both ways on two bulk endpoints (Bluetooth Core, volume 4 part B). The
//! proof scans, connects to three devices and to one that is not there, and
//! has the controller unplugged under a live link and plugged in again.
//!
//! Nothing here admits a Bluetooth controller on a normal boot.
use super::*;
use wolfos_model::bluetooth::{self as bt, Address, Assembler, Host, Kind, News, Packet, Unread};

const FIRST: usize = 4 + MAX_RESET_PORTS * DEVICE_FRAMES;
/// The event ring, and what its transfers store; received data; data to send.
const EVENT_RING: usize = FIRST;
const EVENT_DATA: usize = FIRST + 1;
const DATA_IN: usize = FIRST + 2;
const DATA_OUT: usize = FIRST + 3;
/// Transfers waiting on each inbound endpoint, each one packet long.
const EVENTS_AHEAD: u16 = 16;
const DATA_AHEAD: u16 = 8;
const DEBOUNCE_MS: u64 = 100;
const SCAN_MS: u64 = 1_000;
const CONNECT_MS: u64 = 1_500;
/// Any answer. Longer than a scheduling hiccup of the machine running QEMU.
const ANSWER_MS: u64 = 10_000;
const GONE: &str = "bluetooth_unplugged";
/// Wireless controller, RF controller, Bluetooth programming interface.
const CLASS: (u8, u8, u8) = (0xe0, 1, 1);

/// The pages only the device writes.
pub(super) const fn written(role: usize) -> bool {
    role == EVENT_DATA || role == DATA_IN
}

/// Inbound transfers, each a TRB with a buffer of its own; both go around.
struct Inbound {
    pipe: Pipe,
    data: usize,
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
    fn slot(&self, count: u64) -> usize { (count % u64::from(self.ahead)) as usize }
    fn waiting(&self) -> bool { self.taken != self.finished }
    fn at(&self, slot: usize) -> usize { slot * PAGE_BYTES / usize::from(self.ahead) }
}

/// The controller plugged in now.
struct Attached {
    slot: u8,
    ep0: TransferRing,
    events: Inbound,
    data: Inbound,
    out: Pipe,
    /// The last TRB of a command, and of data, on its way out.
    commanding: Option<u64>,
    sending: Option<u64>,
    next: Option<Packet>,
    host: Host,
    event: Assembler<{ bt::EVENT_MAX }>,
    acl: Assembler<{ bt::ACL_MAX }>,
}

struct Radio<'a, 'b> {
    controller: &'a mut Controller<'b>,
    random: crate::entropy::Generator,
    port: PortEvidence,
    max_slots: u32,
    index: usize,
    attached: Option<Attached>,
    port_changed: bool,
    /// Microframes since the proof began.
    clock: u64,
    last: u16,
}

fn queue(controller: &Controller<'_>, slot: u8, pipe: &mut Pipe, buffer: u64, length: u16) -> Result<u64, &'static str> {
    let reason = |error: device::DeviceError| error.reason();
    let buffer = controller.caps.reachable(buffer).map_err(|error| error.reason())?;
    let base = controller.caps.reachable(controller.frames.dma[pipe.role]).map_err(|error| error.reason())?;
    let (at, link) = pipe.ring.next_wrapping().map_err(reason)?;
    controller.frames.write_words(pipe.role, at, device::normal_trb(buffer, length, pipe.ring.cycle).map_err(reason)?);
    if let Some((link_at, cycle)) = link {
        controller.frames.write_trb(pipe.role, link_at, layout::link(base, cycle).map_err(|error| error.reason())?);
    }
    controller.regs.ring_doorbell(slot, pipe.dci);
    Ok(controller.frames.trb_address(pipe.role, at))
}

impl Radio<'_, '_> {
    fn now_ms(&mut self) -> u64 {
        let now = self.controller.regs.mfindex();
        self.clock += u64::from(now.wrapping_sub(self.last) & 0x3fff);
        self.last = now;
        self.clock / 8
    }

    /// Address, configure and set up the controller on the port.
    fn attach(&mut self) -> Result<(), &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let (index, port) = (self.index, self.port);
        let frames = self.controller.frames;
        for role in (0..DEVICE_FRAMES).map(|frame| device_role(index, frame)).chain(FIRST..=DATA_OUT) {
            frames.page(role).fill(0);
        }
        fence(Ordering::SeqCst);
        self.controller.port_event_count = 0;
        let new = introduce(self.controller, index, &port, self.max_slots)?;
        let Introduced { slot, config, mut ring, .. } = new;
        if (config.interface_class, config.interface_subclass, config.interface_protocol) != CLASS {
            return Err("not_a_bluetooth_controller");
        }
        let pair = device::bulk_pair(new.whole).map_err(reason)?;
        let caps = self.controller.caps;
        let reachable = |role: usize| caps.reachable(frames.dma[role]).map_err(|error| error.reason());
        let (in_role, out_role) = (device_role(index, INTERRUPT_RING), device_role(index, BULK_OUT_RING));
        let (bulk, dci_in, dci_out) = device::configure_bulk_input(
            port.port, port.speed, pair, reachable(in_role)?, reachable(out_role)?, true,
        ).map_err(reason)?;
        let (events, dci_events) =
            device::configure_interrupt_input(port.port, port.speed, &config, reachable(EVENT_RING)?, true).map_err(reason)?;
        let mut context = device::both_inputs(&bulk, &events);
        device::route_context(&mut context, port.route).map_err(reason)?;
        frames.write_u32s(device_role(index, INPUT), &context);
        let input = reachable(device_role(index, INPUT))?;
        let (code, configured) = self.controller.execute(|cycle| {
            device::configure_endpoint(input, slot, cycle).map(Trb::from_words).map_err(reason)
        })?;
        if code != layout::CC_SUCCESS || configured != slot {
            return Err("configure_endpoint_failed");
        }
        self.controller.control_no_data(slot, index, &mut ring, device::set_configuration(config.value))?;

        let pipe = |dci, role| Pipe { dci, role, ring: TransferRing::new(TRANSFER_ENTRIES) };
        let inbound = |dci, role, data, ahead: u16, length: u16| {
            if length == 0 || usize::from(length) > PAGE_BYTES / usize::from(ahead) || dci == device::EP0_DCI {
                return Err("bluetooth_packets_too_large");
            }
            Ok(Inbound { pipe: pipe(dci, role), data, ahead, length, finished: 0, taken: 0, queued: [0; EVENTS_AHEAD as usize], lengths: [0; EVENTS_AHEAD as usize] })
        };
        let mut own = [0; 6];
        self.random.fill(&mut own).map_err(|_| "entropy_generator_failed")?;
        let mut new = Attached {
            slot, ep0: ring,
            events: inbound(dci_events, EVENT_RING, EVENT_DATA, EVENTS_AHEAD, config.endpoint_max_packet)?,
            data: inbound(dci_in, in_role, DATA_IN, DATA_AHEAD, pair.0.max_packet)?,
            out: pipe(dci_out, out_role),
            commanding: None, sending: None, next: None,
            host: Host::new(own), event: Assembler::events(), acl: Assembler::acl(),
        };
        for inbound in [&mut new.events, &mut new.data] {
            for at in 0..usize::from(inbound.ahead) {
                let buffer = frames.dma[inbound.data] + inbound.at(at) as u64;
                inbound.queued[at] = queue(self.controller, slot, &mut inbound.pipe, buffer, inbound.length)?;
            }
        }
        self.attached = Some(new);
        match self.follow(ANSWER_MS)? {
            Some(News::Ready) => Ok(()),
            _ => Err("bluetooth_not_ready"),
        }
    }

    /// Give the slot back. Nothing the controller stored stays behind.
    fn detach(&mut self) -> Result<(), &'static str> {
        let Some(attached) = self.attached.take() else { return Ok(()) };
        let slot = attached.slot;
        let address = self.controller.place(|cycle| layout::disable_slot(slot, cycle).map_err(|error| error.reason()))?;
        loop {
            match layout::parse_event(&self.controller.next_trb()?) {
                Event::CommandCompletion { command, code, .. } if command == address => {
                    if code != layout::CC_SUCCESS { return Err("disable_device_slot_failed"); }
                    break;
                }
                Event::PortStatusChange { port, .. } => self.port_changed |= port == self.port.port,
                // The transfers that were queued end.
                _ => {}
            }
        }
        let frames = self.controller.frames;
        frames.write_u64(DCBAA, 8 * usize::from(slot), 0);
        fence(Ordering::SeqCst);
        for role in FIRST..=DATA_OUT { frames.page(role).fill(0); }
        Ok(())
    }

    /// Hand the next packet over, one command and one data packet at a time.
    fn transmit(&mut self) -> Result<(), &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let frames = self.controller.frames;
        let Some(a) = &mut self.attached else { return Err(GONE) };
        loop {
            let Some(packet) = a.next.take().or_else(|| a.host.next()) else { return Ok(()) };
            let bytes = packet.bytes();
            match packet.kind {
                Kind::Acl if a.sending.is_none() => {
                    frames.page(DATA_OUT)[..bytes.len()].copy_from_slice(bytes);
                    a.sending = Some(queue(self.controller, a.slot, &mut a.out, frames.dma[DATA_OUT], bytes.len() as u16)?);
                }
                Kind::Command if a.commanding.is_none() => {
                    let (role, buffer_role) = (device_role(self.index, RING), device_role(self.index, BUFFER));
                    let reachable = |role: usize| self.controller.caps.reachable(frames.dma[role]).map_err(|error| error.reason());
                    let (base, buffer) = (reachable(role)?, reachable(buffer_role)?);
                    let ring = &mut a.ep0;
                    let put = |ring: &mut TransferRing, trb: &dyn Fn(bool) -> Result<[u32; 4], device::DeviceError>| {
                        let (at, link) = ring.next_wrapping().map_err(reason)?;
                        frames.write_words(role, at, trb(ring.cycle).map_err(reason)?);
                        if let Some((link_at, cycle)) = link {
                            frames.write_trb(role, link_at, layout::link(base, cycle).map_err(|error| error.reason())?);
                        }
                        Ok::<u64, &'static str>(frames.trb_address(role, at))
                    };
                    // A transfer never crosses the Link TRB.
                    while ring.enqueue + 3 > ring.entries - 1 { put(ring, &|cycle| Ok(device::noop_transfer(cycle)))?; }
                    frames.page(buffer_role)[..bytes.len()].copy_from_slice(bytes);
                    let length = bytes.len() as u16;
                    // Class request 0 to the device (volume 4 part B 2.2.2).
                    let setup = device::SetupPacket { request_type: 0x20, request: 0, value: 0, index: 0, length };
                    put(ring, &|cycle| Ok(device::setup_stage(&setup, cycle)))?;
                    put(ring, &|cycle| device::data_stage(buffer, length, false, cycle))?;
                    a.commanding = Some(put(ring, &|cycle| Ok(device::status_stage(Some(false), cycle)))?);
                    self.controller.regs.ring_doorbell(a.slot, device::EP0_DCI);
                }
                // Its way out is taken; later.
                _ => {
                    a.next = Some(packet);
                    return Ok(());
                }
            }
        }
    }

    /// One event of the xHCI controller's.
    fn take(&mut self, trb: &Trb) -> Result<(), &'static str> {
        let Some(event) = device::parse_transfer_event(trb.words()) else {
            return match layout::parse_event(trb) {
                Event::PortStatusChange { port, .. } => {
                    self.port_changed |= port == self.port.port;
                    Ok(())
                }
                _ => Err("unexpected_event"),
            };
        };
        let Some(a) = self.attached.as_mut().filter(|a| a.slot == event.slot) else { return Ok(()) };
        if event.endpoint == device::EP0_DCI || event.endpoint == a.out.dci {
            let waiting = if event.endpoint == a.out.dci { &mut a.sending } else { &mut a.commanding };
            if event.code != device::CC_SUCCESS { return Err("bluetooth_transfer_failed"); }
            return if waiting.take_if(|trb| *trb == event.trb).is_some() { Ok(()) } else { Err("transfer_event_mismatch") };
        }
        let inbound = if event.endpoint == a.events.pipe.dci { &mut a.events } else { &mut a.data };
        let slot = inbound.slot(inbound.finished);
        if event.endpoint != inbound.pipe.dci || event.trb != inbound.queued[slot] {
            return Err("transfer_event_mismatch");
        }
        inbound.lengths[slot] =
            device::transferred(inbound.length, event.code, event.residual).ok_or("bluetooth_transfer_failed")?;
        inbound.finished += 1;
        Ok(())
    }

    /// Give the host the oldest piece that arrived, events before data and
    /// data only while it takes any. What waits keeps its buffer, so the
    /// device is held back once all are full.
    fn digest(&mut self) -> Result<Option<News>, &'static str> {
        let frames = self.controller.frames;
        let Some(a) = &mut self.attached else { return Err(GONE) };
        let is_event = a.events.waiting();
        if !is_event && !(a.data.waiting() && a.host.takes_data()) { return Ok(None); }
        let inbound = if is_event { &mut a.events } else { &mut a.data };
        let slot = inbound.slot(inbound.taken);
        let moved = inbound.lengths[slot];
        fence(Ordering::Acquire);
        let at = inbound.at(slot);
        // A copy: the device must not change what is being checked.
        let mut piece = [0; 512];
        let piece = &mut piece[..usize::from(moved)];
        piece.copy_from_slice(&frames.page(inbound.data)[at..at + usize::from(moved)]);
        inbound.queued[slot] = queue(self.controller, a.slot, &mut inbound.pipe, frames.dma[inbound.data] + at as u64, inbound.length)?;
        inbound.taken += 1;
        let news = if is_event {
            if a.event.push(piece).map_err(bt::Error::reason)? { a.host.event(a.event.packet()) } else { Ok(None) }
        } else if a.acl.push(piece).map_err(bt::Error::reason)? {
            a.host.acl(a.acl.packet())
        } else {
            Ok(None)
        };
        news.map_err(bt::Error::reason)
    }

    /// Serve the controller until it has news, for at most `limit` ms.
    fn follow(&mut self, limit: u64) -> Result<Option<News>, &'static str> {
        let until = self.now_ms() + limit;
        loop {
            self.transmit()?;
            if let Some(news) = self.digest()? { return Ok(Some(news)); }
            let events = self.controller.events;
            if events.is_new(&self.controller.frames.read_trb(EVENTS, events.dequeue)) {
                let trb = self.controller.next_trb()?;
                match self.take(&trb) {
                    Ok(()) => {}
                    // What was in flight when the device left ends in
                    // errors, just before the port says so.
                    Err("bluetooth_transfer_failed") => return self.left(),
                    Err(why) => return Err(why),
                }
            }
            if self.port_changed { return self.left(); }
            if self.now_ms() >= until { return Ok(None); }
            core::hint::spin_loop();
        }
    }

    /// The device is gone, or it failed.
    fn left(&mut self) -> Result<Option<News>, &'static str> {
        let caps = self.controller.caps;
        let port = self.port.port;
        let regs = self.controller.regs;
        let until = self.now_ms() + DEBOUNCE_MS;
        while self.now_ms() < until && layout::port_status(regs.portsc(&caps, port)).connected { core::hint::spin_loop(); }
        Err(if layout::port_status(regs.portsc(&caps, port)).connected { "bluetooth_transfer_failed" } else { GONE })
    }

    fn host(&mut self) -> Result<&mut Host, &'static str> {
        self.attached.as_mut().map(|a| &mut a.host).ok_or(GONE)
    }

    fn ask(&mut self, what: impl FnOnce(&mut Host) -> Result<(), bt::Error>) -> Result<(), &'static str> {
        what(self.host()?).map_err(bt::Error::reason)
    }

    fn scan(&mut self) -> Result<usize, &'static str> {
        self.ask(Host::scan)?;
        let until = self.now_ms() + SCAN_MS;
        loop {
            let left = until.saturating_sub(self.now_ms());
            if left == 0 { break; }
            if !matches!(self.follow(left)?, None | Some(News::Found)) { return Err("bluetooth_scan_interrupted"); }
        }
        self.ask(Host::stop_scan)?;
        loop {
            match self.follow(ANSWER_MS)? {
                Some(News::ScanEnded) => return Ok(self.host()?.found().len()),
                Some(News::Found) => {}
                _ => return Err("bluetooth_scan_did_not_end"),
            }
        }
    }

    fn named(&mut self, name: &str) -> Result<Address, &'static str> {
        self.host()?.found().iter().find(|f| f.connectable && f.name.as_str() == name).map(|f| f.address).ok_or("bluetooth_device_not_found")
    }

    /// The services and then the value `uuid` of the device at `address`;
    /// the link stays, unless the device broke a rule.
    fn visit(&mut self, address: Address, uuid: u16) -> Result<Visit, &'static str> {
        self.ask(|host| host.connect(address))?;
        loop {
            match self.follow(ANSWER_MS)? {
                Some(News::Connected) => self.ask(Host::discover)?,
                Some(News::Services) => self.ask(|host| host.read(uuid))?,
                Some(News::Read(result)) => {
                    let host = self.host()?;
                    let mut value = [0; 8];
                    let length = host.value().len().min(8);
                    value[..length].copy_from_slice(&host.value()[..length]);
                    return Ok(Visit::Read(result.map(|()| (value, length))));
                }
                Some(News::Disconnected(_)) => return Ok(Visit::Broke(self.host()?.fault().unwrap_or("none"))),
                Some(News::NotConnected(_)) => return Err("bluetooth_not_connected"),
                _ => return Err("bluetooth_no_answer"),
            }
        }
    }

    fn leave(&mut self) -> Result<(), &'static str> {
        self.ask(Host::disconnect)?;
        match self.follow(ANSWER_MS)? {
            // Ended by us.
            Some(News::Disconnected(0x16)) => Ok(()),
            _ => Err("bluetooth_did_not_disconnect"),
        }
    }
}

enum Visit {
    Read(Result<([u8; 8], usize), Unread>),
    Broke(&'static str),
}

struct Hex<'a>(&'a [u8]);
impl core::fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, byte) in self.0.iter().rev().enumerate() {
            if i != 0 { f.write_str(":")?; }
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

struct Services<'a>(&'a [u16]);
impl core::fmt::Display for Services<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        for (i, uuid) in self.0.iter().enumerate() {
            if i != 0 { f.write_str(",")?; }
            write!(f, "{uuid:04x}")?;
        }
        Ok(())
    }
}

/// The names the software controller's devices have.
const SENSOR: &str = "Wolf Sensor";
const KEYBOARD: &str = "Wolf Keyboard";
const LIAR: &str = "Wolf Liar";

pub(super) fn prove(
    controller: &mut Controller<'_>,
    ports: &[Option<PortEvidence>; MAX_RESET_PORTS],
    devices: &[Option<DeviceEvidence>; MAX_RESET_PORTS],
    max_slots: u32,
) -> Result<(), &'static str> {
    let (index, port) = devices.iter().zip(ports).enumerate().find_map(|(i, (device, port))| {
        device.as_ref().filter(|d| d.config.interface_class == CLASS.0 && d.route == 0)?;
        Some((i, (*port)?))
    }).ok_or("bluetooth_no_controller")?;
    if page_of(controller.regs.runtime) != page_of(controller.regs.runtime + layout::RT_INTERRUPTER0) {
        return Err("registers_span_pages");
    }
    let random = crate::entropy_seed::seed()?;
    let last = controller.regs.mfindex();
    let mut radio = Radio { controller, random, port, max_slots, index, attached: None, port_changed: false, clock: 0, last };
    radio.attach()?;
    let told = radio.host()?.controller;
    serial::write_fmt(format_args!(
        "WOLFOS_BLUETOOTH_CONTROLLER address={} hci={} manufacturer={} acl_length={} acl_packets={}\n",
        Hex(&told.address), told.hci_version, told.manufacturer, told.acl_length, told.acl_packets,
    ));
    let first = radio.scan()?;
    let host = radio.host()?;
    for found in host.found() {
        serial::write_fmt(format_args!(
            "WOLFOS_BLUETOOTH_FOUND address={} random={} rssi={} connectable={} input={} name=\"{}\"\n",
            Hex(&found.address.bytes), u8::from(found.address.random), found.rssi, u8::from(found.connectable),
            u8::from(found.input), found.name.as_str(),
        ));
    }
    let overlooked = host.overlooked;

    // One that lets itself be read.
    let sensor = radio.named(SENSOR)?;
    let Visit::Read(Ok((value, 1))) = radio.visit(sensor, bt::BATTERY_LEVEL)? else { return Err("bluetooth_battery") };
    radio.ask(|host| host.read(bt::DEVICE_NAME))?;
    if radio.follow(ANSWER_MS)? != Some(News::Read(Ok(()))) { return Err("bluetooth_name"); }
    let host = radio.host()?;
    serial::write_fmt(format_args!(
        "WOLFOS_BLUETOOTH_READ address={} services={} battery={} name=\"{}\"\n",
        Hex(&sensor.bytes), Services(host.services()), value[0], bt::Name::new(host.value()).as_str(),
    ));
    radio.leave()?;

    // A keyboard gives nothing without encryption, and is not used.
    let keyboard = radio.named(KEYBOARD)?;
    let Visit::Read(Err(Unread::NeedsPairing)) = radio.visit(keyboard, bt::HID_INFORMATION)? else {
        return Err("bluetooth_keyboard_without_pairing");
    };
    let host = radio.host()?;
    if !host.services().contains(&bt::SERVICE_HID) { return Err("bluetooth_keyboard_services"); }
    serial::write_fmt(format_args!(
        "WOLFOS_BLUETOOTH_KEYBOARD address={} services={} needs_pairing=1 used=0\n", Hex(&keyboard.bytes), Services(host.services()),
    ));
    radio.leave()?;

    // One that breaks the protocol is left; one that is not there is given up.
    let liar = radio.named(LIAR)?;
    let Visit::Broke(fault) = radio.visit(liar, bt::BATTERY_LEVEL)? else { return Err("bluetooth_liar_believed") };
    let absent = Address { bytes: [1, 0, 0, 0, 0, 0xc0], random: true };
    radio.ask(|host| host.connect(absent))?;
    if radio.follow(CONNECT_MS)?.is_some() { return Err("bluetooth_absent_device_answered"); }
    radio.ask(Host::cancel)?;
    if !matches!(radio.follow(ANSWER_MS)?, Some(News::NotConnected(_))) { return Err("bluetooth_connect_not_cancelled"); }

    // Unplugged under a live link.
    let Visit::Read(Ok(_)) = radio.visit(sensor, bt::BATTERY_LEVEL)? else { return Err("bluetooth_second_visit") };
    serial::write_fmt(format_args!("WOLFOS_BLUETOOTH stage=detach port={}\n", port.port));
    match radio.follow(ANSWER_MS) {
        Err(GONE) => {}
        _ => return Err("bluetooth_survived_unplug"),
    }
    radio.detach()?;
    let (caps, regs) = (radio.controller.caps, radio.controller.regs);
    let status = |regs: Regs| layout::port_status(regs.portsc(&caps, port.port));
    regs.portsc_write(&caps, port.port, layout::port_write(regs.portsc(&caps, port.port), status(regs).changes));
    serial::write_fmt(format_args!("WOLFOS_BLUETOOTH stage=attach port={}\n", port.port));
    let until = radio.now_ms() + ANSWER_MS;
    loop {
        let events = radio.controller.events;
        if events.is_new(&radio.controller.frames.read_trb(EVENTS, events.dequeue)) {
            let trb = radio.controller.next_trb()?;
            radio.take(&trb)?;
        }
        if status(regs).connected { break; }
        if radio.now_ms() > until { return Err("attach_not_reported"); }
    }
    let since = radio.now_ms();
    while radio.now_ms() < since + DEBOUNCE_MS {
        let events = radio.controller.events;
        if events.is_new(&radio.controller.frames.read_trb(EVENTS, events.dequeue)) {
            let trb = radio.controller.next_trb()?;
            radio.take(&trb)?;
        }
    }
    regs.portsc_write(&caps, port.port, layout::port_write(regs.portsc(&caps, port.port), status(regs).changes));
    if port.major == 2 {
        regs.portsc_write(&caps, port.port, layout::port_write(regs.portsc(&caps, port.port), layout::PORTSC_PR));
        port_change(radio.controller, port.port)?;
    }
    let after = status(regs);
    if !after.connected || !after.enabled || after.link_state != layout::PLS_U0 { return Err("port_not_enabled_after_attach"); }
    radio.port_changed = false;
    radio.port.speed = after.speed;
    radio.attach()?;
    let again = radio.scan()?;
    let back = radio.named(SENSOR)? == sensor;
    radio.detach()?;
    let since = radio.now_ms();
    while radio.now_ms() < since + 5 {
        let events = radio.controller.events;
        if events.is_new(&radio.controller.frames.read_trb(EVENTS, events.dequeue)) {
            let trb = radio.controller.next_trb()?;
            radio.take(&trb)?;
        }
    }
    radio.controller.port_event_count = 0;
    let frames = radio.controller.frames;
    if (FIRST..=DATA_OUT).any(|role| frames.page(role).iter().any(|&b| b != 0)) { return Err("bluetooth_leftovers"); }
    if !back || again == 0 { return Err("bluetooth_not_found_again"); }
    serial::write_fmt(format_args!(
        "WOLFOS_BLUETOOTH_OK found={first} overlooked={overlooked} refused_peer={fault} cancelled=1 unplugged=1 replugged=1 found_again={again} purged=1\n",
    ));
    Ok(())
}
