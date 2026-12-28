//! USB Audio Class 1 and 2 devices behind the WolfAudio mixer (ADR-0426).
//!
//! Isochronous transfers run ahead of the bus: about 32 ms of playback
//! packets are always queued, silence when nobody plays, and as many
//! capture buffers. An asynchronous sink's feedback sets how many frames a
//! packet carries. A device that is unplugged ends every stream and gives
//! its slot back; one plugged in is enumerated and offered anew.
//!
//! This is the xHCI proof's controller: nothing here admits USB audio on a
//! normal boot. `xhci_iommu_smoke` runs the same behind a remapping unit.
use super::*;
use crate::xhci_layout::TRB_BYTES;
use wolfos_model::audio_mixer::{Fifo, Mixer, Queues};
use wolfos_model::audio_service::*;
use wolfos_model::usb_audio::{self as usb, Clock, FRAME, Feature, Function, Pace, Request, Speed, Stream};

const AUDIO: usize = 4 + MAX_RESET_PORTS * DEVICE_FRAMES;
const PLAY: usize = Direction::Output as usize;
const RECORD: usize = Direction::Input as usize;
const FEEDBACK: usize = 2;
const LANES: usize = 3;
/// Each lane's transfer ring, then its packets' pages: first and count.
const RINGS: [usize; LANES] = [AUDIO, AUDIO + 1, AUDIO + 2];
const PACKETS: [(usize, usize); LANES] = [(AUDIO + 4, 4), (AUDIO + 8, 4), (AUDIO + 3, 1)];
/// The pages only the device writes: the capture's and the feedback's.
#[cfg(xhci_translated)]
pub(super) const fn written(role: usize) -> bool {
    let (capture, count) = PACKETS[RECORD];
    role >= capture && role < capture + count || role == PACKETS[FEEDBACK].0
}
/// Transfers queued ahead: 32 ms, or what fits a ring of one page.
const AHEAD_MS: usize = 32;
const MOST: usize = 248;
/// The TRBs of a lap: all but the Link TRB.
const LAP: u64 = TRANSFER_ENTRIES as u64 - 1;
/// About 85 ms of sound queued at most, as for the HDA device.
const TARGET: usize = 16 * 1024;
/// Failed transfers in a row that end a device that is still plugged in.
const FAILURES: u32 = 500;
const CC_RING_UNDERRUN: u8 = 14;
const CC_RING_OVERRUN: u8 = 15;
const CC_CONTEXT_STATE: u8 = 19;
/// Where Stop Endpoint found the endpoint (xHCI 4.6.9).
const CC_STOPPED: core::ops::RangeInclusive<u8> = 26..=28;
/// USB 2.0 7.1.7.3: a connection is stable after 100 ms.
const DEBOUNCE_MS: u64 = 100;

/// One endpoint's transfers, numbered from 0: transfer n is TRB n mod LAP
/// and packet buffer n mod `window`.
struct Lane {
    endpoint: device::Isoch,
    dci: u8,
    ring: TransferRing,
    stride: usize,
    window: usize,
    /// An event at least every this many transfers.
    events: u64,
    submitted: u64,
    completed: u64,
    /// Bytes of sound, not silence, in each packet.
    sounds: [u16; MOST],
    failures: u32,
}

impl Lane {
    /// `per_ms` is a sound endpoint's; feedback comes seldom, and only the
    /// newest counts: four transfers do.
    fn new(lane: usize, endpoint: usb::Endpoint, per_ms: u8) -> Result<Self, &'static str> {
        let per_ms = usize::from(per_ms);
        let ahead = if lane == FEEDBACK { 4 } else { (AHEAD_MS * per_ms).min(MOST) };
        let stride = endpoint.payload().next_power_of_two().max(16);
        let window = (PACKETS[lane].1 * PAGE_BYTES / stride.min(PAGE_BYTES)).min(ahead);
        if stride > PAGE_BYTES || window < (8 * per_ms).min(ahead) {
            return Err("usb_audio_packets_too_large");
        }
        let endpoint = device::Isoch {
            address: endpoint.address, max_packet: endpoint.max_packet, burst: endpoint.burst, interval: endpoint.interval,
        };
        Ok(Self {
            dci: device::endpoint_dci(endpoint.address).map_err(|error| error.reason())?,
            endpoint, ring: TransferRing::new(TRANSFER_ENTRIES), stride, window,
            events: if lane == PLAY { per_ms as u64 } else { 1 },
            submitted: 0, completed: 0, sounds: [0; MOST], failures: 0,
        })
    }

    fn outstanding(&self) -> usize { (self.submitted - self.completed) as usize }
    fn slot(&self, transfer: u64) -> usize { (transfer % self.window as u64) as usize }

    fn packet(&self, frames: &Frames, lane: usize, transfer: u64) -> &'static mut [u8] {
        let slot = self.slot(transfer);
        let each = PAGE_BYTES / self.stride;
        let at = slot % each * self.stride;
        &mut frames.page(PACKETS[lane].0 + slot / each)[at..at + self.stride]
    }

    /// Hand transfer `submitted`'s packet, already filled, to the ring.
    fn submit(&mut self, frames: &Frames, caps: &Capabilities, lane: usize, length: usize) -> Result<(), &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let dma = |role: usize| caps.reachable(frames.dma[role]).map_err(|error| error.reason());
        let slot = self.slot(self.submitted);
        let each = PAGE_BYTES / self.stride;
        let buffer = dma(PACKETS[lane].0 + slot / each)? + (slot % each * self.stride) as u64;
        let event = self.submitted % self.events == self.events - 1;
        let (at, link) = self.ring.next_wrapping().map_err(reason)?;
        let trb = device::isoch_trb(&self.endpoint, buffer, length as u16, event, self.ring.cycle).map_err(reason)?;
        frames.write_words(RINGS[lane], at, trb);
        if let Some((link_at, cycle)) = link {
            frames.write_trb(RINGS[lane], link_at, layout::link(dma(RINGS[lane])?, cycle).map_err(|error| error.reason())?);
        }
        self.submitted += 1;
        Ok(())
    }

    /// The transfers an event for the TRB at `address` finishes: it and all
    /// before it.
    fn finish(&mut self, base: u64, address: u64) -> Result<core::ops::Range<u64>, &'static str> {
        let at = address.wrapping_sub(base);
        if at % TRB_BYTES as u64 != 0 || at / TRB_BYTES as u64 >= LAP { return Err("usb_audio_event_outside_ring"); }
        let done = (at / TRB_BYTES as u64 + LAP - self.completed % LAP) % LAP + 1;
        if done > self.outstanding() as u64 { return Err("usb_audio_event_not_queued"); }
        let range = self.completed..self.completed + done;
        self.completed = range.end;
        Ok(range)
    }
}

/// A device addressed, configured and ready to stream.
struct Attached {
    port: PortEvidence,
    slot: u8,
    ep0: TransferRing,
    speed: Speed,
    function: Function,
    lanes: [Option<Lane>; LANES],
    /// Requests it stalled that it may.
    refused: u32,
}

struct Buffers { play: Fifo, record: Fifo }

struct Usb<'a, 'b> {
    controller: &'a mut Controller<'b>,
    buffers: &'a mut Buffers,
    /// The device's frames, and the port it is or was on.
    index: usize,
    port: u8,
    major: u8,
    max_slots: u32,
    attached: Option<Attached>,
    port_changed: bool,
    generation: u64,
    pace: Pace,
    /// Sound bytes in packets not played yet; sound is being played.
    flying: usize,
    sounding: bool,
    /// By direction: sound ran out, or input was dropped; the CPU was away
    /// until a ring ran dry.
    xruns: [u32; 2],
    restarts: [u32; 2],
    /// Transfers the controller or device failed.
    lost: u32,
    feedbacks: u32,
    /// Microframes since the proof began.
    clock: u64,
    last: u16,
}

impl<'a, 'b> Usb<'a, 'b> {
    fn now_ms(&mut self) -> u64 {
        let now = self.controller.regs.mfindex();
        self.clock += u64::from(now.wrapping_sub(self.last) & 0x3fff);
        self.last = now;
        self.clock / 8
    }

    /// Anything the driver was not waiting for.
    fn take(&mut self, trb: &Trb) -> Result<(), &'static str> {
        if let Some(event) = device::parse_transfer_event(trb.words()) {
            let Some(attached) = self.attached.as_mut().filter(|a| a.slot == event.slot) else { return Ok(()) };
            // `refill` notices a dry ring, and `stop` wipes a stopped one.
            if matches!(event.code, CC_RING_UNDERRUN | CC_RING_OVERRUN) || CC_STOPPED.contains(&event.code) { return Ok(()); }
            let Some(at) = attached.lanes.iter().position(|l| l.as_ref().is_some_and(|l| l.dci == event.endpoint)) else {
                return Ok(()); // finished while its endpoint was being stopped
            };
            return self.transferred(at, event);
        }
        match layout::parse_event(trb) {
            Event::PortStatusChange { port, .. } => {
                self.port_changed |= port == self.port;
                Ok(())
            }
            Event::CommandCompletion { .. } => Err("completion_for_other_command"),
            Event::Other { .. } => Err("unexpected_event"),
        }
    }

    fn transferred(&mut self, at: usize, event: device::TransferEvent) -> Result<(), &'static str> {
        let frames = self.controller.frames;
        let Some(attached) = &mut self.attached else { return Ok(()) };
        let Some(lane) = &mut attached.lanes[at] else { return Ok(()) };
        let done = lane.finish(frames.dma[RINGS[at]], event.trb)?;
        let good = matches!(event.code, device::CC_SUCCESS | device::CC_SHORT_PACKET);
        if good { lane.failures = 0; } else {
            lane.failures += 1;
            self.lost = self.lost.saturating_add(1);
            if lane.failures > FAILURES { return Err("usb_audio_transfers_fail"); }
        }
        if at == PLAY {
            for transfer in done { self.flying -= usize::from(core::mem::take(&mut lane.sounds[lane.slot(transfer)])); }
            return Ok(());
        }
        let most = lane.endpoint.max_packet as usize * (usize::from(lane.endpoint.burst) + 1);
        let got = if good { most.saturating_sub(event.residual as usize) } else { 0 };
        fence(Ordering::Acquire);
        let packet = &lane.packet(frames, at, done.end - 1)[..got];
        if at == FEEDBACK {
            if got != 0 && self.pace.feedback(packet, attached.speed) { self.feedbacks += 1; }
            return Ok(());
        }
        let Some(stream) = attached.function.capture else { return Ok(()) };
        for part in packet.chunks(64 * stream.frame_bytes()) {
            let mut pcm = [0u8; 64 * FRAME];
            let n = usb::decode(part, stream.channels, stream.subslot, &mut pcm);
            if !self.buffers.record.push(&pcm[..n]) {
                self.buffers.record.drop_oldest(wolfos_model::audio_mixer::FIFO_BYTES / 2);
                self.xruns[RECORD] += 1;
                self.buffers.record.push(&pcm[..n]);
            }
        }
        Ok(())
    }

    /// Give every open lane its packets back, playback's with sound.
    fn refill(&mut self) -> Result<(), &'static str> {
        let (frames, caps, regs) = (self.controller.frames, self.controller.caps, self.controller.regs);
        let Some(attached) = &mut self.attached else { return Ok(()) };
        for (at, lane) in attached.lanes.iter_mut().enumerate() {
            let Some(lane) = lane else { continue };
            if lane.outstanding() == lane.window { continue; }
            if at != FEEDBACK && lane.submitted != 0 && lane.outstanding() == 0 {
                self.restarts[at] += 1;
                serial::write_fmt(format_args!(
                    "WOLFOS_AUDIO_LANE_RESTART direction={} device=usb\n", if at == PLAY { "play" } else { "record" },
                ));
            }
            while lane.outstanding() < lane.window {
                let mut length = usize::from(lane.endpoint.max_packet) * (usize::from(lane.endpoint.burst) + 1);
                if at == PLAY {
                    let Some(stream) = attached.function.playback else { break };
                    let mut pcm = [0u8; 64 * FRAME];
                    let want = self.pace.next() * FRAME;
                    let have = self.buffers.play.peek(&mut pcm[..want]);
                    self.buffers.play.drop_oldest(have);
                    if have < want && self.sounding { self.xruns[PLAY] += 1; }
                    self.sounding = have == want;
                    lane.sounds[lane.slot(lane.submitted)] = have as u16;
                    self.flying += have;
                    length = usb::encode(&pcm[..want], stream.subslot, lane.packet(frames, at, lane.submitted));
                }
                lane.submit(frames, &caps, at, length)?;
            }
            regs.ring_doorbell(attached.slot, lane.dci);
        }
        Ok(())
    }

    fn command(&mut self, build: impl FnOnce(bool) -> Result<[u32; 4], device::DeviceError>) -> Result<u8, &'static str> {
        let address = self.controller.place(|cycle| build(cycle).map(Trb::from_words).map_err(|error| error.reason()))?;
        loop {
            let trb = self.controller.next_trb()?;
            match layout::parse_event(&trb) {
                Event::CommandCompletion { command, code, .. } if command == address => return Ok(code),
                _ => self.take(&trb)?,
            }
        }
    }

    /// One control transfer on endpoint 0 while the streams go on. `None` is
    /// a request the device stalled; endpoint 0 is then running again.
    fn control(&mut self, request: Request) -> Result<Option<&'static [u8]>, &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let frames = self.controller.frames;
        let (role, buffer_role) = (device_role(self.index, RING), device_role(self.index, BUFFER));
        let caps = self.controller.caps;
        let base = caps.reachable(frames.dma[role]).map_err(|error| error.reason())?;
        let buffer = caps.reachable(frames.dma[buffer_role]).map_err(|error| error.reason())?;
        let Some(attached) = &mut self.attached else { return Err("usb_audio_detached") };
        let (slot, ring) = (attached.slot, &mut attached.ep0);
        let put = |ring: &mut TransferRing, trb: &dyn Fn(bool) -> Result<[u32; 4], device::DeviceError>| {
            let (at, link) = ring.next_wrapping().map_err(reason)?;
            frames.write_words(role, at, trb(ring.cycle).map_err(reason)?);
            if let Some((link_at, cycle)) = link {
                frames.write_trb(role, link_at, layout::link(base, cycle).map_err(|error| error.reason())?);
            }
            Ok::<u64, &'static str>(frames.trb_address(role, at))
        };
        // A transfer never crosses the Link TRB: fill the rest of the lap.
        while ring.enqueue + 3 > ring.entries - 1 { put(ring, &|cycle| Ok(device::noop_transfer(cycle)))?; }
        let packet = device::SetupPacket {
            request_type: request.request_type, request: request.request, value: request.value, index: request.index, length: request.length,
        };
        let length = usize::from(request.length);
        if length > PAGE_BYTES || (length > request.data.len() && !packet.device_to_host()) {
            return Err("unsupported_control_transfer");
        }
        let page = frames.page(buffer_role);
        page.fill(0);
        if !packet.device_to_host() { page[..length].copy_from_slice(&request.data[..length]); }
        let setup = put(ring, &|cycle| Ok(device::setup_stage(&packet, cycle)))?;
        let inbound = (length != 0).then(|| packet.device_to_host());
        if let Some(inbound) = inbound { put(ring, &|cycle| device::data_stage(buffer, request.length, inbound, cycle))?; }
        let status = put(ring, &|cycle| Ok(device::status_stage(inbound, cycle)))?;
        self.controller.regs.ring_doorbell(slot, device::EP0_DCI);
        loop {
            let trb = self.controller.next_trb()?;
            let Some(event) = device::parse_transfer_event(trb.words())
                .filter(|event| (event.slot, event.endpoint) == (slot, device::EP0_DCI)) else { self.take(&trb)?; continue };
            if event.trb < setup || event.trb > status { return Err("transfer_event_mismatch"); }
            match event.code {
                device::CC_SUCCESS if event.trb == status => {
                    fence(Ordering::Acquire);
                    return Ok(Some(&frames.page(buffer_role)[..length]));
                }
                device::CC_STALL => break,
                // An answer shorter than asked: the status stage follows.
                device::CC_SHORT_PACKET => return Err("short_descriptor"),
                _ => return Err("control_transfer_failed"),
            }
        }
        // xHCI 4.8.3: a halted endpoint is reset and goes on after the
        // transfer it stopped at; the device clears its side with the next
        // SETUP (USB 2.0 8.5.3.4).
        let (next, cycle) = match &self.attached {
            Some(attached) => (frames.trb_address(role, attached.ep0.enqueue), attached.ep0.cycle),
            None => return Err("usb_audio_detached"),
        };
        if self.command(|c| device::reset_endpoint(slot, device::EP0_DCI, c))? != layout::CC_SUCCESS
            || self.command(|c| device::set_dequeue(slot, device::EP0_DCI, next, cycle, c))? != layout::CC_SUCCESS
        {
            return Err("endpoint0_not_recovered");
        }
        if let Some(attached) = &mut self.attached { attached.refused += 1; }
        Ok(None)
    }

    /// Unmute, and leave the volume to WolfAudio: the device's own is set to
    /// its largest. A device may refuse either.
    fn loudness(&mut self, function: &Function, feature: Feature) -> Result<(), &'static str> {
        for channel in 0..32u8 {
            if feature.mute >> channel & 1 != 0 { self.control(function.unmute(feature.unit, channel))?; }
            if feature.volume >> channel & 1 != 0
                && let Some(volume) = self.control(function.volume_range(feature.unit, channel))?.and_then(|a| function.loudest(a))
            {
                self.control(function.set_volume(feature.unit, channel, volume))?;
            }
        }
        Ok(())
    }

    fn attach(&mut self, port: PortEvidence) -> Result<(), &'static str> {
        for frame in 0..DEVICE_FRAMES { self.controller.frames.page(device_role(self.index, frame)).fill(0); }
        fence(Ordering::SeqCst);
        self.controller.port_event_count = 0;
        let speed = match port.speed {
            layout::SPEED_FULL => Speed::Full,
            layout::SPEED_HIGH => Speed::High,
            _ => return Err("usb_audio_speed_unsupported"),
        };
        let new = introduce(self.controller, self.index, &port, self.max_slots)?;
        let parsed = usb::parse(new.whole, speed);
        self.attached = Some(Attached {
            port, slot: new.slot, ep0: new.ring, speed, lanes: [None, None, None], refused: 0,
            function: match parsed {
                Ok(function) => function,
                Err(error) => {
                    self.disable(new.slot)?;
                    return Err(error.reason());
                }
            },
        });
        self.generation += 1;
        let configure = Request { request_type: 0, request: device::REQUEST_SET_CONFIGURATION, value: new.config.value.into(), index: 0, data: [0; 4], length: 0 };
        self.control(configure)?.ok_or("set_configuration_refused")?;
        let Some(Attached { function, .. }) = self.attached else { return Err("usb_audio_detached") };
        for feature in [function.playback_feature, function.capture_feature].into_iter().flatten() {
            self.loudness(&function, feature)?;
        }
        let refused = self.attached.as_ref().map_or(0, |a| a.refused);
        serial::write_fmt(format_args!(
            "WOLFOS_USB_AUDIO_DEVICE port={} slot={} speed={} class={} vendor={:#06x} product={:#06x} refused={refused}\n",
            port.port, new.slot, layout::speed_name(port.speed),
            if function.version == usb::Version::V1 { 1 } else { 2 }, new.descriptor.vendor, new.descriptor.product,
        ));
        for (name, stream) in [("play", function.playback), ("record", function.capture)] {
            let Some(s) = stream else { continue };
            serial::write_fmt(format_args!(
                "WOLFOS_USB_AUDIO_FORMAT direction={name} interface={} alternate={} endpoint={:#04x} channels={} bits={} subslot={} packets_per_ms={} sync={:?} feedback={} clock={}\n",
                s.interface, s.alternate, s.data.address, s.channels, s.bits, s.subslot, s.per_ms, s.sync,
                u8::from(s.feedback.is_some()),
                match s.clock { Clock::Fixed => "fixed", Clock::Endpoint => "endpoint", Clock::Source { .. } => "source" },
            ));
        }
        Ok(())
    }

    fn disable(&mut self, slot: u8) -> Result<(), &'static str> {
        let code = self.command(|cycle| Ok(layout::disable_slot(slot, cycle).map_err(|_| device::DeviceError::SlotOutOfRange)?.words()))?;
        self.controller.frames.write_u64(DCBAA, 8 * usize::from(slot), 0);
        if code == layout::CC_SUCCESS { Ok(()) } else { Err("disable_device_slot_failed") }
    }

    /// The device is gone, or unusable: its slot goes back, and the service
    /// learns from the generation that every stream ended.
    fn detach(&mut self) -> Result<(), &'static str> {
        let Some(attached) = self.attached.take() else { return Ok(()) };
        self.generation += 1;
        self.disable(attached.slot)?;
        for lane in 0..LANES { self.wipe(lane); }
        Ok(())
    }

    /// The controller no longer uses this lane's memory.
    fn wipe(&mut self, lane: usize) {
        self.controller.frames.page(RINGS[lane]).fill(0);
        for page in 0..PACKETS[lane].1 { self.controller.frames.page(PACKETS[lane].0 + page).fill(0); }
        fence(Ordering::SeqCst);
        match lane {
            PLAY => { self.buffers.play.wipe(); (self.flying, self.sounding) = (0, false); }
            RECORD => self.buffers.record.wipe(),
            _ => {}
        }
    }

    /// Configure Endpoint: drop and add these lanes.
    fn configure(&mut self, drop: u32, add: &[usize]) -> Result<(), &'static str> {
        let reason = |error: device::DeviceError| error.reason();
        let (frames, caps) = (self.controller.frames, self.controller.caps);
        let dma = |role: usize| caps.reachable(frames.dma[role]).map_err(|error| error.reason());
        let input_role = device_role(self.index, INPUT);
        let input = dma(input_role)?;
        let Some(attached) = &self.attached else { return Err("usb_audio_detached") };
        let mut list = [(device::Isoch { address: 1, max_packet: 1, burst: 0, interval: 1 }, 0); LANES];
        for (item, &lane) in list.iter_mut().zip(add) {
            *item = (attached.lanes[lane].as_ref().ok_or("usb_audio_lane_closed")?.endpoint, dma(RINGS[lane])?);
        }
        let last = attached.lanes.iter().flatten().map(|l| l.dci).filter(|dci| drop >> dci & 1 == 0).max().unwrap_or(device::EP0_DCI);
        let (port, slot) = (attached.port, attached.slot);
        let context = device::configure_isoch_input(port.port, port.speed, port.route, drop, &list[..add.len()], last).map_err(reason)?;
        frames.write_u32s(input_role, &context);
        if self.command(|cycle| device::configure_endpoint(input, slot, cycle))? != layout::CC_SUCCESS {
            return Err("configure_endpoint_failed");
        }
        Ok(())
    }

    /// The rate the stream runs at, if the device has one to tell.
    fn rate(&mut self, function: &Function, stream: &Stream) -> Result<Option<u32>, &'static str> {
        let Some(request) = usb::get_rate(function, stream) else { return Ok(None) };
        Ok(self.control(request)?.and_then(usb::rate))
    }

    fn start(&mut self, direction: Direction) -> Result<(), &'static str> {
        let Some(Attached { function, .. }) = self.attached else { return Err("usb_audio_detached") };
        let output = direction == Direction::Output;
        let stream = if output { function.playback } else { function.capture }.ok_or("usb_audio_direction_missing")?;
        let set_rate = |device: &mut Self| -> Result<(), &'static str> {
            if device.rate(&function, &stream)? == Some(usb::RATE) { return Ok(()); }
            if let Some(request) = usb::set_rate(&function, &stream) {
                device.control(request)?.ok_or("usb_audio_rate_refused")?;
            }
            match device.rate(&function, &stream)? {
                Some(rate) if rate != usb::RATE => Err("usb_audio_rate_wrong"),
                None if matches!(stream.clock, Clock::Source { .. }) => Err("usb_audio_rate_unknown"),
                _ => Ok(()), // a UAC1 device need not answer
            }
        };
        // A clock entity is set before the stream that uses it exists; an
        // endpoint's rate only once the endpoint does.
        if matches!(stream.clock, Clock::Source { .. }) { set_rate(self)?; }
        let main = Lane::new(direction as usize, stream.data, stream.per_ms)?;
        let feedback = match stream.feedback.filter(|_| output) {
            Some(endpoint) => Some(Lane::new(FEEDBACK, endpoint, 1)?),
            None => None,
        };
        self.wipe(direction as usize);
        if output { self.wipe(FEEDBACK); self.pace = Pace::new(stream.per_ms); }
        let lanes: &[usize] = if feedback.is_some() { &[PLAY, FEEDBACK] } else { &[direction as usize] };
        if let Some(attached) = &mut self.attached {
            attached.lanes[direction as usize] = Some(main);
            if let Some(feedback) = feedback { attached.lanes[FEEDBACK] = Some(feedback); }
        }
        let started = (|| {
            self.configure(0, lanes)?;
            self.control(usb::set_interface(stream.interface, stream.alternate))?.ok_or("usb_audio_setting_refused")?;
            if stream.clock == Clock::Endpoint { set_rate(self)?; }
            Ok(())
        })();
        if started.is_err() { self.stop(direction)?; return started; }
        self.refill()
    }

    /// Take the endpoints from the controller, then wipe: capture must not
    /// outlive its last reader.
    fn stop(&mut self, direction: Direction) -> Result<(), &'static str> {
        let Some(attached) = &self.attached else { return Ok(()) };
        let (slot, function) = (attached.slot, attached.function);
        let output = direction == Direction::Output;
        let lanes: &[usize] = if output { &[PLAY, FEEDBACK] } else { &[RECORD] };
        let dcis = lanes.iter().map(|&l| attached.lanes[l].as_ref().map(|l| l.dci));
        let mut mask = 0u32;
        let mut list = [None; 2];
        for (item, dci) in list.iter_mut().zip(dcis) { *item = dci; mask |= dci.map_or(0, |d| 1 << d); }
        for dci in list.into_iter().flatten() {
            // Refused for an endpoint that never ran or was not added.
            let code = self.command(|cycle| device::stop_endpoint(slot, dci, cycle))?;
            if code != layout::CC_SUCCESS && code != CC_CONTEXT_STATE { return Err("stop_endpoint_failed"); }
        }
        self.configure(mask, &[])?;
        if let Some(stream) = if output { function.playback } else { function.capture } {
            self.control(usb::set_interface(stream.interface, 0))?;
        }
        for &lane in lanes {
            if let Some(attached) = &mut self.attached { attached.lanes[lane] = None; }
            self.wipe(lane);
        }
        Ok(())
    }

    /// The device's port changed: it left, came, or both.
    fn follow_port(&mut self) -> Result<(), &'static str> {
        let (caps, regs, port) = (self.controller.caps, self.controller.regs, self.port);
        let status = layout::port_status(regs.portsc(&caps, port));
        regs.portsc_write(&caps, port, layout::port_write(regs.portsc(&caps, port), status.changes));
        if status.changes & layout::PORTSC_CSC == 0 && status.connected { return Ok(()); }
        self.detach()?;
        if !status.connected { return Ok(()); }
        let since = self.now_ms();
        while self.now_ms() < since + DEBOUNCE_MS { core::hint::spin_loop(); }
        if self.major == 2 {
            regs.portsc_write(&caps, port, layout::port_write(regs.portsc(&caps, port), layout::PORTSC_PR));
            port_change(self.controller, port)?;
        }
        let after = layout::port_status(regs.portsc(&caps, port));
        if !after.connected || !after.enabled || after.link_state != layout::PLS_U0 { return Err("port_not_enabled_after_attach"); }
        self.attach(PortEvidence {
            port, major: self.major, speed: after.speed, enabled_before: false, enabled_after: true,
            link_after: after.link_state, event_port: port, route: 0,
        })
    }

    fn follow(&mut self) -> Result<(), &'static str> {
        self.now_ms();
        loop {
            let events = self.controller.events;
            if !events.is_new(&self.controller.frames.read_trb(EVENTS, events.dequeue)) { break; }
            let trb = self.controller.next_trb()?;
            self.take(&trb)?;
        }
        if core::mem::take(&mut self.port_changed) { self.follow_port()?; }
        self.refill()
    }

    fn ended(&mut self, why: &'static str) {
        serial::write_fmt(format_args!("WOLFOS_AUDIO_DEVICE_FAILED reason={why}\n"));
        if let Err(why) = self.detach() { serial::write_fmt(format_args!("WOLFOS_AUDIO_DEVICE_FAILED reason={why}\n")); }
    }

    fn running(&self, lane: usize) -> bool { self.attached.as_ref().is_some_and(|a| a.lanes[lane].is_some()) }
    fn queued(&self) -> usize { self.buffers.play.len() + self.flying }
}

impl Backend for Usb<'_, '_> {
    fn generation(&self) -> u64 { self.generation }
    fn available(&self, direction: Direction) -> bool {
        self.attached.as_ref().is_some_and(|a| match direction {
            Direction::Output => a.function.playback.is_some(),
            Direction::Input => a.function.capture.is_some(),
        })
    }
    fn poll(&mut self) { if let Err(why) = self.follow() { self.ended(why); } }
    fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
        if !self.available(direction) { return Err(Error::NoDevice); }
        if self.running(direction as usize) { return Err(Error::Busy); }
        self.start(direction).map_err(|why| { self.ended(why); Error::Io })
    }
    fn close(&mut self, _: usize, direction: Direction) {
        if self.running(direction as usize) && let Err(why) = self.stop(direction) { self.ended(why); }
    }
    fn demand(&self) -> usize { if self.running(PLAY) { TARGET.saturating_sub(self.queued()) } else { 0 } }
    /// A packet's sound is fixed when it is queued, a window ahead.
    fn low(&self) -> usize { (AHEAD_MS + 24) * 48 * FRAME }
    fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> {
        if !self.running(PLAY) { return Err(Error::NoDevice); }
        if self.queued() + pcm.len() <= TARGET && self.buffers.play.push(pcm) { Ok(()) } else { Err(Error::Again) }
    }
    fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> {
        if !self.running(RECORD) { return Err(Error::NoDevice); }
        match self.buffers.record.peek(pcm) { 0 => Err(Error::Again), n => Ok(n) }
    }
    fn consume(&mut self, _: usize, bytes: usize) { self.buffers.record.drop_oldest(bytes); }
    fn stats(&self, _: usize, direction: Direction) -> StreamStats {
        let queued = if direction == Direction::Output { self.queued() } else { self.buffers.record.len() };
        StreamStats { queued, xruns: self.xruns[direction as usize] + self.restarts[direction as usize] }
    }
}

/// Frames of the first sound alone, of the second over it at half volume,
/// recorded and played back, and played after the device came back.
const FIRST: usize = 36_000;
const SECOND: usize = 12_000;
const ECHO: usize = 12_000;
const AGAIN: usize = 9_600;
/// Frames written of the sound that the unplugging cuts short.
const UNPLUG: usize = 19_200;
const BLOCK: usize = MAX_BYTES / FRAME;
const LIMIT_MS: u64 = 20_000;

/// What program `p` plays at frame `i`; the host script has the same table.
fn tone(p: usize, i: usize) -> [u8; FRAME] {
    let ramp = |step: usize, period: usize, scale: i16| ((i * step % period) as i16 - (period / 2) as i16) * scale;
    let (l, r) = match p {
        0 => (ramp(7, 12289, 1), ramp(1, 8191, 1)),
        1 => (ramp(3, 4099, 1), ramp(5, 6007, 1)),
        _ => (ramp(1, 977, 8), ramp(11, 1999, 1)),
    };
    let ([a, b], [c, d]) = (l.to_le_bytes(), r.to_le_bytes());
    [a, b, c, d]
}

struct Memory { data: [u8; MAX_BYTES] }
impl UserMemory for Memory {
    fn read(&mut self, _: u64, dst: &mut [u8]) -> bool { dst.copy_from_slice(&self.data[..dst.len()]); true }
    fn write(&mut self, _: u64, src: &[u8]) -> bool { self.data[..src.len()].copy_from_slice(src); true }
}

static mut QUEUES: Queues = Queues::new();
static mut SERVICE: Service<4> = Service::new();
static mut BUFFERS: Buffers = Buffers { play: Fifo::EMPTY, record: Fifo::EMPTY };
static mut HEARD: [u8; ECHO * FRAME] = [0; ECHO * FRAME];

struct Stage<'a, 'b> { device: Usb<'a, 'b>, queues: &'a mut Queues, service: &'a mut Service<4>, memory: Memory, until: u64 }

fn err(error: Error) -> u64 { (-(error as i64)) as u64 }

impl Stage<'_, '_> {
    fn call(&mut self, pid: u64, number: u64, args: [u64; 3]) -> u64 {
        self.service.call(pid, number, args, Controls::new(),
            &mut Mixer { queues: &mut *self.queues, device: &mut self.device }, &mut self.memory)
    }
    fn open(&mut self, pid: u64, direction: Direction) -> Result<u64, &'static str> {
        let handle = self.call(pid, SYS_AUDIO_OPEN, [direction as u64, FORMAT_PCM16_STEREO_48K, 0]);
        if handle as i64 > 0 { Ok(handle) } else { Err("usb_audio_open") }
    }
    fn pump(&mut self) -> Result<(), &'static str> {
        Mixer { queues: &mut *self.queues, device: &mut self.device }.pump();
        if self.device.now_ms() < self.until { Ok(()) } else { Err("usb_audio_stalled") }
    }
    /// Write as much of a sound as is taken now, from frame `at` on.
    fn write(&mut self, pid: u64, handle: u64, at: &mut usize, end: usize, frame: impl Fn(usize) -> [u8; FRAME]) -> Result<(), &'static str> {
        while *at < end {
            let n = (end - *at).min(BLOCK);
            for (i, out) in self.memory.data.chunks_exact_mut(FRAME).take(n).enumerate() { out.copy_from_slice(&frame(*at + i)); }
            match self.call(pid, SYS_AUDIO_WRITE, [handle, 4096, (n * FRAME) as u64]) {
                taken if taken == (n * FRAME) as u64 => *at += n,
                taken if taken == err(Error::Again) => return Ok(()),
                _ => return Err("usb_audio_write"),
            }
        }
        Ok(())
    }
    /// Close a program's streams and let what it played be heard.
    fn finish(&mut self, pid: u64, handle: u64) -> Result<(), &'static str> {
        if self.call(pid, SYS_AUDIO_STATUS, [STATUS_XRUNS, handle, 0]) != 0 { return Err("usb_audio_underrun"); }
        while self.call(pid, SYS_AUDIO_STATUS, [STATUS_QUEUED, handle, 0]) != 0 { self.pump()?; }
        if self.call(pid, SYS_AUDIO_CLOSE, [handle, 0, 0]) != 0 { return Err("usb_audio_close"); }
        while self.device.running(PLAY) { self.pump()?; }
        Ok(())
    }
}

/// Two programs play together, one records if the device can and plays back
/// what it heard, the device is unplugged in the middle of a sound and
/// plugged in again, and a program plays on it once more.
pub(super) fn prove(
    controller: &mut Controller<'_>,
    ports: &[Option<PortEvidence>; MAX_RESET_PORTS],
    devices: &[Option<DeviceEvidence>; MAX_RESET_PORTS],
    max_slots: u32,
) -> Result<(), &'static str> {
    let (index, port) = devices.iter().zip(ports).enumerate().find_map(|(i, (device, port))| {
        device.as_ref().filter(|d| d.config.interface_class == device::AUDIO_CLASS && d.route == 0)?;
        Some((i, (*port)?))
    }).ok_or("usb_audio_no_device")?;
    if page_of(controller.regs.runtime) != page_of(controller.regs.runtime + layout::RT_INTERRUPTER0) {
        return Err("registers_span_pages");
    }
    let last = controller.regs.mfindex();
    // SAFETY: this proof runs once, on the boot CPU, before any scheduler;
    // nothing else names these statics.
    let (queues, service, buffers, heard) =
        unsafe { (&mut *(&raw mut QUEUES), &mut *(&raw mut SERVICE), &mut *(&raw mut BUFFERS), &mut *(&raw mut HEARD)) };
    let device = Usb {
        controller, buffers, index, port: port.port, major: port.major, max_slots, attached: None, port_changed: false,
        generation: 0, pace: Pace::new(1), flying: 0, sounding: false, xruns: [0; 2], restarts: [0; 2], lost: 0,
        feedbacks: 0, clock: 0, last,
    };
    let mut s = Stage { device, queues, service, memory: Memory { data: [0; MAX_BYTES] }, until: LIMIT_MS };
    const IMAGE: &[u8] = b"usb-audio-fixture";
    for pid in 1..=2 { s.service.enroll(pid, IMAGE, Some(IMAGE)).map_err(|_| "usb_audio_enroll")?; }
    // No device yet: the service answers, and nothing waits.
    if s.call(1, SYS_AUDIO_OPEN, [0, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::NoDevice) { return Err("usb_audio_device_too_early"); }
    s.device.attach(port)?;
    let mut half = Controls::new();
    half.set_volume(50);
    s.service.set_volume(2, half).map_err(|_| "usb_audio_volume")?;

    // One plays, and a third of the way another joins it.
    let first = s.open(1, Direction::Output)?;
    let captures = s.device.available(Direction::Input);
    let mut mic = 0;
    if captures {
        if s.call(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::Denied) || s.device.running(RECORD) {
            return Err("usb_audio_capture_without_consent");
        }
        s.service.microphone(1, true, &mut Mixer { queues: &mut *s.queues, device: &mut s.device }).map_err(|_| "usb_audio_grant")?;
        mic = s.open(1, Direction::Input)?;
    }
    let (mut at, mut heard_bytes) = ([0usize; 2], 0);
    let mut second = None;
    while at != [FIRST, SECOND] || (captures && heard_bytes < heard.len()) {
        // Keep playing silence, if need be, for as long as it records.
        s.write(1, first, &mut at[0], FIRST, |i| tone(0, i))?;
        if at[0] >= FIRST / 3 && second.is_none() { second = Some(s.open(2, Direction::Output)?); }
        if let Some(handle) = second.filter(|_| at[1] < SECOND) {
            // Its sound must not have a gap before its last frame.
            if s.call(2, SYS_AUDIO_STATUS, [STATUS_XRUNS, handle, 0]) != 0 { return Err("usb_audio_second_underrun"); }
            s.write(2, handle, &mut at[1], SECOND, |i| tone(1, i))?;
        }
        s.pump()?;
        // Go on reading after enough is heard: a reader that keeps up
        // must lose nothing.
        while captures {
            let n = s.call(1, SYS_AUDIO_READ, [mic, 4096, MAX_BYTES as u64]);
            if n == err(Error::Again) { break; }
            if n > MAX_BYTES as u64 { return Err("usb_audio_capture"); }
            let n = (n as usize).min(heard.len() - heard_bytes);
            heard[heard_bytes..heard_bytes + n].copy_from_slice(&s.memory.data[..n]);
            heard_bytes += n;
        }
    }
    if captures {
        if s.call(1, SYS_AUDIO_STATUS, [STATUS_XRUNS, mic, 0]) != 0 { return Err("usb_audio_capture_lost"); }
        s.service.microphone(1, false, &mut Mixer { queues: &mut *s.queues, device: &mut s.device }).map_err(|_| "usb_audio_revoke")?;
        if s.device.running(RECORD) || !s.device.running(PLAY) { return Err("usb_audio_capture_after_revoke"); }
    }
    s.service.retire(2, &mut Mixer { queues: &mut *s.queues, device: &mut s.device });
    while s.call(1, SYS_AUDIO_STATUS, [STATUS_QUEUED, first, 0]) != 0 { s.pump()?; }
    if s.call(1, SYS_AUDIO_CLOSE, [first, 0, 0]) != 0 { return Err("usb_audio_close"); }
    while s.device.running(PLAY) { s.pump()?; }
    if captures {
        let handle = s.open(1, Direction::Output)?;
        let mut at = 0;
        while at < ECHO {
            s.write(1, handle, &mut at, ECHO, |i| [heard[4 * i], heard[4 * i + 1], heard[4 * i + 2], heard[4 * i + 3]])?;
            s.pump()?;
        }
        s.finish(1, handle)?;
    }

    // It is unplugged while a sound plays.
    let old = s.open(1, Direction::Output)?;
    let before = s.device.generation;
    let (mut at, mut told, mut failed) = (0, false, 0);
    s.until = s.device.now_ms() + LIMIT_MS;
    while s.device.generation == before {
        if !told && at > UNPLUG {
            serial::write_fmt(format_args!("WOLFOS_USB_AUDIO stage=detach port={}\n", port.port));
            told = true;
            failed = s.device.lost;
        }
        s.write(1, old, &mut at, usize::MAX, |i| tone(0, i))?;
        s.pump()?;
    }
    if s.call(1, SYS_AUDIO_WRITE, [old, 4096, 4]) != err(Error::BadHandle)
        || s.call(1, SYS_AUDIO_OPEN, [0, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::NoDevice)
        || s.device.attached.is_some()
    {
        return Err("usb_audio_survived_unplug");
    }
    serial::write_fmt(format_args!("WOLFOS_USB_AUDIO stage=attach port={}\n", port.port));
    while !s.device.available(Direction::Output) { s.pump()?; }
    let handle = s.open(1, Direction::Output)?;
    if handle == old { return Err("usb_audio_handle_reused"); }
    let mut at = 0;
    while at < AGAIN {
        s.write(1, handle, &mut at, AGAIN, |i| tone(2, i))?;
        s.pump()?;
    }
    s.finish(1, handle)?;
    s.service.retire(1, &mut Mixer { queues: &mut *s.queues, device: &mut s.device });

    // Nothing is left behind, on the event ring either.
    s.device.detach()?;
    let since = s.device.now_ms();
    while s.device.now_ms() < since + 5 { s.pump()?; }
    s.device.controller.port_event_count = 0;
    let frames = s.device.controller.frames;
    let kept = RINGS.into_iter().chain(PACKETS.into_iter().flat_map(|(first, count)| first..first + count));
    if kept.into_iter().any(|role| frames.page(role).iter().any(|&b| b != 0)) { return Err("usb_audio_leftovers"); }
    heard.fill(0);
    serial::write_fmt(format_args!(
        "WOLFOS_USB_AUDIO_OK programs=2 first={FIRST} second={SECOND} recorded={} unplugged=1 replugged=1 again={AGAIN} feedback={} restarts={}/{} dropped={} failed={failed} purged=1\n",
        heard_bytes / FRAME, s.device.feedbacks, s.device.restarts[PLAY], s.device.restarts[RECORD], s.device.xruns[RECORD],
    ));
    Ok(())
}
