//! A network over USB (ADR-0548): an Ethernet adapter, or a telephone that
//! shares its connection. `usb_net` in the model reads what it is and packs
//! its frames; here it is set up and its two bulk endpoints are run.
//!
//! What a device sends waits in its own pages, which only the controller
//! writes, until the network service asks for the next frame.

use wolfos_model::usb_net::{self as model, Blocks, Cursor, Packing, Protocol, TRANSFER, rndis};

use super::*;

/// Transfers that wait for the device, and those on their way to it; a page
/// for each.
const INTO: usize = 32;
const OUT: usize = 4;
pub(super) const FRAMES: usize = 2 + INTO + OUT;
const RING_IN: usize = FIRST_NETWORK;
const RING_OUT: usize = FIRST_NETWORK + 1;
const FIRST_IN: usize = FIRST_NETWORK + 2;
const FIRST_OUT: usize = FIRST_IN + INTO;

/// Whether only the controller writes this one.
pub(super) const fn written(frame: usize) -> bool {
    frame >= 2 && frame < 2 + INTO
}

/// Configurations looked at: some adapters have their maker's own first.
const CONFIGURATIONS: u8 = 4;
/// The notice of a changed cable.
const NOTICE: u16 = 16;
/// What other systems ask RNDIS devices for; some know no other length.
const ANSWER: u16 = 1025;
/// How often and how far apart an answer is asked for.
const ASKS: usize = 50;
const APART: u64 = 10;
/// CDC 1.2, 6.2, and NCM 1.0, 6.2.
const SEND_ENCAPSULATED: u8 = 0;
const GET_ENCAPSULATED: u8 = 1;
const SET_FILTER: u8 = 0x43;
const GET_NTB_PARAMETERS: u8 = 0x80;
const SET_NTB_FORMAT: u8 = 0x84;
const SET_NTB_INPUT_SIZE: u8 = 0x86;
/// All groups, its own address, everybody.
const WANTED: u16 = 0xe;

struct Lanes {
    protocol: Protocol,
    packing: Packing,
    address: [u8; 6],
    control: u8,
    cable: bool,
    /// RNDIS has something to say.
    calls: bool,
    input: Pipe,
    output: Pipe,
    max_packet: u16,
    /// Each page's TRB, and what its last transfer brought.
    queued: [u64; INTO],
    lengths: [u16; INTO],
    /// Transfers that ended, and those of them that were read and queued again.
    finished: u64,
    taken: u64,
    cursor: Cursor,
    sending: [Option<u64>; OUT],
    sequence: u16,
}

pub(super) struct Net {
    lanes: Option<Lanes>,
    /// Networks so far.
    count: u64,
}

impl Net {
    pub(super) const fn new() -> Self {
        Self { lanes: None, count: 0 }
    }

    /// It is not to be used any more; its memory may still be the
    /// controller's.
    pub(super) fn forget(&mut self) {
        self.lanes = None;
    }

    /// What came on its interrupt endpoint.
    pub(super) fn notice(&mut self, notice: &[u8]) {
        let Some(lanes) = &mut self.lanes else { return };
        if lanes.protocol == Protocol::Rndis {
            // That there is something to ask for.
            lanes.calls = true;
        } else if let Some(cable) = model::cable(notice) {
            lanes.cable = cable;
        }
    }

    /// Whether a frame may wait here.
    fn waits(&self) -> bool {
        self.lanes.as_ref().is_some_and(|lanes| lanes.taken != lanes.finished || lanes.calls)
    }
}

/// The network that is plugged in.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Plugged {
    /// Another number for each time one is.
    pub(crate) count: u64,
    pub(crate) address: [u8; 6],
    pub(crate) cable: bool,
}

const fn class_out(request: u8, value: u16, interface: u8, length: u16) -> device::SetupPacket {
    device::SetupPacket { request_type: 0x21, request, value, index: interface as u16, length }
}
const fn class_in(request: u8, interface: u8, length: u16) -> device::SetupPacket {
    device::SetupPacket { request_type: 0xa1, request, value: 0, index: interface as u16, length }
}

impl Host<'_> {
    /// The network's place among the devices.
    pub(super) fn networking(&self) -> Option<usize> {
        self.devices.iter().position(|device| matches!(device, Some(Device { kind: Some(Kind::Network), .. })))
    }

    pub(super) fn wipe_network(&mut self) {
        for frame in 0..FRAMES {
            self.frames.page(FIRST_NETWORK + frame).fill(0);
        }
    }

    /// The best network among the device's configurations: NCM moves more than
    /// ECM, and both are older friends of the standard than RNDIS.
    fn find_network(&mut self, index: usize, configurations: u8, first: &[u8]) -> Done<Option<model::Function>> {
        let mut best = model::parse(first);
        for other in 1..configurations.min(CONFIGURATIONS) {
            let kind = device::DESCRIPTOR_CONFIGURATION;
            let whole = self
                .ask(index, device::get_descriptor(kind, other, device::CONFIG_HEADER_BYTES))
                .and_then(|header| Ok(device::config_total_length(header)?))
                .and_then(|total| self.ask(index, device::get_descriptor(kind, other, total)));
            let found = match whole {
                Ok(whole) => model::parse(whole),
                Err(Why::Device(_)) => None,
                Err(why) => return Err(why),
            };
            if let Some(found) = found
                && best.is_none_or(|best| found.protocol > best.protocol)
            {
                best = Some(found);
            }
        }
        Ok(best)
    }

    #[inline(never)]
    pub(super) fn set_up_network(&mut self, index: usize, configurations: u8, first: &[u8]) -> Done<Kind> {
        let function = self.find_network(index, configurations, first)?.ok_or(Why::Device(NO_DRIVER))?;
        if self.networking().is_some() {
            return Err(Why::Device("another_network_in_use"));
        }
        self.wipe_network();
        let (slot, way) = self.slot(index)?;
        let ring = |role: usize| self.caps.reachable(self.frames.dma[role]);
        let bulk = |one: model::Endpoint| device::Bulk { address: one.address, max_packet: one.max_packet, burst: one.burst };
        let (into, out, notes) = (ring(RING_IN)?, ring(RING_OUT)?, ring(role(index, REPORTS))?);
        let pair = (bulk(function.input), bulk(function.output));
        let (mut context, dci_in, dci_out) = device::configure_bulk_input(way.root, way.speed, pair, into, out, true)?;
        // Without notices the cable counts as plugged in.
        let notices = function.notices.filter(|one| (1..=REPORT_BYTES).contains(&one.max_packet));
        let mut reports = None;
        if let Some(one) = notices {
            let (notes, dci) = device::configure_interrupt(way.root, way.speed, one.address, one.max_packet, one.interval, notes, true)?;
            context = device::both_inputs(&context, &notes);
            let length = NOTICE.next_multiple_of(one.max_packet).min(REPORT_BYTES);
            reports = Some((Pipe { dci, role: role(index, REPORTS), ring: TransferRing::new(REPORT_ENTRIES) }, length));
        }
        way.mark(&mut context)?;
        let input = self.context(&context)?;
        self.succeed("configure_endpoint_failed", |cycle| Ok(device::configure_endpoint(input, slot, cycle)?))?;
        self.tell(index, device::set_configuration(function.configuration))?;

        let (address, packing, cable) = self.agree_on_network(index, &function)?;
        if function.alternate != 0 {
            let request = usb_audio::set_interface(function.data, function.alternate);
            self.tell(index, device::SetupPacket {
                request_type: request.request_type, request: request.request, value: request.value, index: request.index, length: 0,
            })?;
        }
        if function.protocol == Protocol::Ecm {
            // A device may know no filter; it gives all then.
            let _ = self.request(index, class_out(SET_FILTER, WANTED, function.control, 0), 0)?;
        }
        let pipe = |dci, role| Pipe { dci, role, ring: TransferRing::new(RING_ENTRIES) };
        let mut lanes = Lanes {
            protocol: function.protocol, packing, address, control: function.control, cable, calls: false,
            input: pipe(dci_in, RING_IN), output: pipe(dci_out, RING_OUT), max_packet: function.output.max_packet,
            queued: [0; INTO], lengths: [0; INTO], finished: 0, taken: 0, cursor: Cursor::default(), sending: [None; OUT], sequence: 0,
        };
        for at in 0..INTO {
            let buffer = self.caps.reachable(self.frames.dma[FIRST_IN + at])?;
            lanes.queued[at] = self.queue(slot, &mut lanes.input, buffer, TRANSFER as u16)?;
        }
        let hex = crate::nic::hex(address);
        serial::write_fmt(format_args!(
            "WOLFOS_USB_NETWORK protocol={} configuration={} address={}\n",
            function.protocol.name(), function.configuration, core::str::from_utf8(&hex).unwrap_or("?"),
        ));
        self.net.lanes = Some(lanes);
        self.net.count += 1;
        if let Some(device) = &mut self.devices[index] {
            device.reports = reports;
        }
        Ok(Kind::Network)
    }

    /// The device's address, how it takes frames, and whether its cable is
    /// plugged in.
    #[inline(never)]
    fn agree_on_network(&mut self, index: usize, function: &model::Function) -> Done<([u8; 6], Packing, bool)> {
        if function.protocol == Protocol::Rndis {
            return self.begin_rndis(index, function.control);
        }
        let string = self.ask(index, device::get_string(function.address, 26))?;
        let address = model::address(string).ok_or(Why::Device("network_address_unreadable"))?;
        if function.protocol == Protocol::Ecm {
            return Ok((address, Packing::Ecm, true));
        }
        let told = self.ask(index, class_in(GET_NTB_PARAMETERS, function.control, Blocks::BYTES))?;
        let blocks = Blocks::parse(told).ok_or(Why::Device("network_blocks_unsupported"))?;
        if blocks.wide {
            self.tell(index, class_out(SET_NTB_FORMAT, 0, function.control, 0))?;
        }
        let to = self.told(&(TRANSFER as u32).to_le_bytes())?;
        if self.request(index, class_out(SET_NTB_INPUT_SIZE, 0, function.control, 4), to)? != device::CC_SUCCESS {
            return Err(Why::Device("network_blocks_too_large"));
        }
        Ok((address, Packing::Ncm(blocks), true))
    }

    #[inline(never)]
    fn begin_rndis(&mut self, index: usize, control: u8) -> Done<([u8; 6], Packing, bool)> {
        let refused = Err(Why::Device("network_refused_rndis"));
        let mut cable = true;
        let rndis::Heard::Began { alignment } = self.rndis(index, control, rndis::Ask::Begin, 1, &mut cable)? else { return refused };
        let rndis::Heard::Address(address) = self.rndis(index, control, rndis::Ask::Address, 2, &mut cable)? else { return refused };
        let rndis::Heard::Listens = self.rndis(index, control, rndis::Ask::Listen, 3, &mut cable)? else { return refused };
        Ok((address, Packing::Rndis { alignment }, cable))
    }

    fn tell_rndis(&mut self, index: usize, control: u8, what: rndis::Ask, number: u32) -> Done<()> {
        let mut message = [0; rndis::BYTES];
        let length = rndis::ask(what, number, &mut message);
        let to = self.told(&message[..length])?;
        match self.request(index, class_out(SEND_ENCAPSULATED, 0, control, length as u16), to)? {
            device::CC_SUCCESS => Ok(()),
            _ => Err(Why::Device("request_refused")),
        }
    }

    /// What it has to say.
    fn hear_rndis(&mut self, index: usize, control: u8, asked: Option<(rndis::Ask, u32)>) -> Done<rndis::Heard> {
        let answer = self.ask_up_to(index, class_in(GET_ENCAPSULATED, control, ANSWER))?;
        // A copy: what it says of its length may not change under us.
        let mut copy = [0; rndis::BYTES];
        copy.copy_from_slice(&answer[..rndis::BYTES]);
        Ok(rndis::heard(asked, &copy))
    }

    /// Ask, and wait for the answer to that.
    fn rndis(&mut self, index: usize, control: u8, what: rndis::Ask, number: u32, cable: &mut bool) -> Done<rndis::Heard> {
        self.tell_rndis(index, control, what, number)?;
        for _ in 0..ASKS {
            match self.hear_rndis(index, control, Some((what, number)))? {
                rndis::Heard::Nothing => {
                    self.wait_for(APART, |_| None::<()>)?;
                }
                rndis::Heard::Cable(there) => *cable = there,
                rndis::Heard::Asks(theirs) => self.tell_rndis(index, control, rndis::Ask::Here(theirs), 0)?,
                heard => return Ok(heard),
            }
        }
        Err(Why::Device("network_does_not_answer"))
    }

    /// RNDIS said that it has something to say.
    #[inline(never)]
    pub(super) fn step_network(&mut self, index: usize) -> Done<()> {
        let Some(lanes) = &mut self.net.lanes else { return Ok(()) };
        if !core::mem::take(&mut lanes.calls) {
            return Ok(());
        }
        let control = lanes.control;
        match self.hear_rndis(index, control, None)? {
            rndis::Heard::Cable(cable) => {
                if let Some(lanes) = &mut self.net.lanes {
                    lanes.cable = cable;
                }
            }
            rndis::Heard::Asks(theirs) => self.tell_rndis(index, control, rndis::Ask::Here(theirs), 0)?,
            _ => {}
        }
        Ok(())
    }

    /// One of its bulk transfers has ended.
    pub(super) fn take_network(&mut self, event: &device::TransferEvent) -> Result<(), &'static str> {
        let Some(lanes) = &mut self.net.lanes else { return Ok(()) };
        if event.endpoint == lanes.input.dci {
            let place = (lanes.finished % INTO as u64) as usize;
            if lanes.finished - lanes.taken == INTO as u64 || event.trb != lanes.queued[place] {
                return Err("network_out_of_order");
            }
            lanes.lengths[place] =
                device::transferred(TRANSFER as u16, event.code, event.residual).ok_or("network_transfer_failed")?;
            lanes.finished += 1;
        } else if event.endpoint == lanes.output.dci {
            let one = lanes.sending.iter_mut().find(|one| **one == Some(event.trb)).ok_or("network_out_of_order")?;
            if event.code != device::CC_SUCCESS {
                return Err("network_transfer_failed");
            }
            *one = None;
        }
        Ok(())
    }

    /// Whether this is one of its bulk endpoints.
    pub(super) fn carries(&self, event: &device::TransferEvent) -> bool {
        self.net.lanes.as_ref().is_some_and(|lanes| event.endpoint == lanes.input.dci || event.endpoint == lanes.output.dci)
    }

    /// The oldest frame that arrived.
    fn next_frame(&mut self, slot: u8, frame: &mut [u8]) -> Done<Option<usize>> {
        loop {
            let Some(lanes) = self.net.lanes.as_mut().filter(|lanes| lanes.taken != lanes.finished) else { return Ok(None) };
            let place = (lanes.taken % INTO as u64) as usize;
            fence(Ordering::Acquire);
            // Every place is checked against what came, whatever it says.
            let transfer = &self.frames.page(FIRST_IN + place)[..usize::from(lanes.lengths[place])];
            if let Some(found) = model::next(lanes.protocol, transfer, &mut lanes.cursor) {
                let found = &transfer[found];
                frame.get_mut(..found.len()).ok_or(Why::Device("network_frame_too_long"))?.copy_from_slice(found);
                return Ok(Some(found.len()));
            }
            // The page is the device's again.
            let mut input = lanes.input;
            let buffer = self.caps.reachable(self.frames.dma[FIRST_IN + place])?;
            let trb = self.queue(slot, &mut input, buffer, TRANSFER as u16)?;
            if let Some(lanes) = &mut self.net.lanes {
                (lanes.input, lanes.queued[place], lanes.cursor) = (input, trb, Cursor::default());
                lanes.taken += 1;
            }
        }
    }

    /// False if every page is still on its way: the frame is lost, as on any
    /// wire that is busy.
    fn send_frame(&mut self, slot: u8, frame: &[u8]) -> Done<bool> {
        let Some(lanes) = &mut self.net.lanes else { return Ok(false) };
        let Some(place) = lanes.sending.iter().position(Option::is_none) else { return Ok(false) };
        lanes.sequence = lanes.sequence.wrapping_add(1);
        let page = self.frames.page(FIRST_OUT + place);
        let length = model::pack(lanes.packing, lanes.max_packet, lanes.sequence, frame, page).ok_or(Why::Device("network_frame_not_packed"))?;
        fence(Ordering::SeqCst);
        let mut output = lanes.output;
        let buffer = self.caps.reachable(self.frames.dma[FIRST_OUT + place])?;
        let trb = self.queue(slot, &mut output, buffer, length as u16)?;
        if let Some(lanes) = &mut self.net.lanes {
            (lanes.output, lanes.sending[place]) = (output, Some(trb));
        }
        Ok(true)
    }

    /// `work` with the network; a failure ends it.
    fn at_network<T>(&mut self, work: impl FnOnce(&mut Self, u8) -> Done<T>) -> Option<T> {
        let index = self.networking().filter(|_| self.net.lanes.is_some())?;
        let slot = self.slot(index).ok()?.0;
        match work(self, slot) {
            Ok(done) => return Some(done),
            Err(Why::Device(why)) => self.trouble(index, why),
            Err(Why::Controller(why)) => self.restart(why),
        }
        None
    }
}

/// The network that is plugged in, if one is.
pub(crate) fn plugged() -> Option<Plugged> {
    with(|host| {
        let lanes = host.net.lanes.as_ref().filter(|_| host.stopped.is_none())?;
        Some(Plugged { count: host.net.count, address: lanes.address, cable: lanes.cable })
    })
    .flatten()
}

pub(crate) fn receive(frame: &mut [u8]) -> Option<usize> {
    with(|host| host.at_network(|host, slot| host.next_frame(slot, frame))).flatten().flatten()
}

pub(crate) fn send(frame: &[u8]) -> bool {
    with(|host| host.at_network(|host, slot| host.send_frame(slot, frame))).flatten().unwrap_or(false)
}

/// Frames on their way out.
pub(crate) fn in_flight() -> usize {
    with(|host| host.net.lanes.as_ref().map_or(0, |lanes| lanes.sending.iter().flatten().count())).unwrap_or(0)
}

/// Whether the controller tells when something comes, and nothing waits.
pub(crate) fn tells() -> bool {
    with(|host| host.watch.trusted() && host.listening && !host.net.waits()).unwrap_or(false)
}
