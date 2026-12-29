//! USB Audio Class 1 and 2 devices behind the WolfAudio mixer (ADR-0426).
//!
//! The streams are `usb_audio_stream`'s, as on the desktop. A device that is
//! unplugged ends every stream and gives its slot back; one plugged in is
//! enumerated and offered anew.
//!
//! This is the xHCI proof's controller: nothing here admits USB audio on a
//! normal boot. `xhci_iommu_smoke` runs the same behind a remapping unit.
use super::*;
use crate::usb_audio_stream::{Driver, Engine, LANES, PLAY, Place, RECORD, Roles};
use wolfos_model::audio_mixer::{Mixer, Queues};
use wolfos_model::audio_service::*;
use wolfos_model::usb_audio::{self as usb, Clock, FRAME, Request, Speed};

const ROLES: Roles = Roles::from(4 + MAX_RESET_PORTS * DEVICE_FRAMES);
/// The pages only the device writes: the capture's and the feedback's.
#[cfg(xhci_translated)]
pub(super) const fn written(role: usize) -> bool { ROLES.written(role) }
/// USB 2.0 7.1.7.3: a connection is stable after 100 ms.
const DEBOUNCE_MS: u64 = 100;

/// A device addressed, configured and ready to stream.
struct Attached {
    port: PortEvidence,
    slot: u8,
    ep0: TransferRing,
    /// Requests it stalled that it may.
    refused: u32,
}

struct Usb<'a, 'b> {
    controller: &'a mut Controller<'b>,
    engine: &'a mut Engine,
    /// The device's frames, and the port it is or was on.
    index: usize,
    port: u8,
    major: u8,
    max_slots: u32,
    attached: Option<Attached>,
    port_changed: bool,
    generation: u64,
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
            if self.attached.as_ref().is_none_or(|attached| attached.slot != event.slot) { return Ok(()); }
            return self.engine.take(self.place(), &event);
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
            port, slot: new.slot, ep0: new.ring, refused: 0 });
        let function = match parsed {
            Ok(function) => function,
            Err(error) => {
                self.attached = None;
                self.disable(new.slot)?;
                return Err(error.reason());
            }
        };
        self.generation += 1;
        let configure = Request { request_type: 0, request: device::REQUEST_SET_CONFIGURATION, value: new.config.value.into(), index: 0, data: [0; 4], length: 0 };
        self.control(configure)?.ok_or("set_configuration_refused")?;
        self.set_up(function, speed)?;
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
        self.engine.forget();
        self.disable(attached.slot)?;
        let place = self.place();
        for lane in 0..LANES { self.engine.wipe(place, lane); }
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

    fn refill(&mut self) -> Result<(), &'static str> {
        let Some(slot) = self.attached.as_ref().map(|attached| attached.slot) else { return Ok(()) };
        let regs = self.controller.regs;
        self.engine.refill(self.place(), |dci| regs.ring_doorbell(slot, dci))
    }

    fn ended(&mut self, why: &'static str) {
        serial::write_fmt(format_args!("WOLFOS_AUDIO_DEVICE_FAILED reason={why}\n"));
        if let Err(why) = self.detach() { serial::write_fmt(format_args!("WOLFOS_AUDIO_DEVICE_FAILED reason={why}\n")); }
    }

    fn running(&self, lane: usize) -> bool { self.engine.running(lane) }
}

impl<'b> Driver<'b, FRAMES> for Usb<'_, 'b> {
    type Fault = &'static str;
    fn place(&self) -> Place<'b, FRAMES> { Place { frames: self.controller.frames, caps: self.controller.caps, roles: ROLES } }
    fn engine(&mut self) -> &mut Engine { self.engine }
    fn control(&mut self, request: Request) -> Result<Option<&'b [u8]>, &'static str> {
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
    fn stop_endpoint(&mut self, dci: u8) -> Result<u8, &'static str> {
        let slot = self.attached.as_ref().ok_or("usb_audio_detached")?.slot;
        self.command(|cycle| device::stop_endpoint(slot, dci, cycle))
    }
    fn configure(&mut self, drop: u32, add: &[(device::Isoch, u64)], last: u8) -> Result<(), &'static str> {
        let Some(Attached { port, slot, .. }) = self.attached else { return Err("usb_audio_detached") };
        let input_role = device_role(self.index, INPUT);
        let input = self.controller.caps.reachable(self.controller.frames.dma[input_role]).map_err(|error| error.reason())?;
        let context = device::configure_isoch_input(port.port, port.speed, port.route, drop, add, last).map_err(|error| error.reason())?;
        self.controller.frames.write_u32s(input_role, &context);
        match self.command(|cycle| device::configure_endpoint(input, slot, cycle))? {
            layout::CC_SUCCESS => Ok(()),
            _ => Err("configure_endpoint_failed"),
        }
    }
}

impl Backend for Usb<'_, '_> {
    fn generation(&self) -> u64 { self.generation }
    fn available(&self, direction: Direction) -> bool { self.engine.available(direction) }
    fn poll(&mut self) { if let Err(why) = self.follow() { self.ended(why); } }
    fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
        if !self.available(direction) { return Err(Error::NoDevice); }
        if self.running(direction as usize) { return Err(Error::Busy); }
        self.open_stream(direction).and_then(|()| self.refill()).map_err(|why| { self.ended(why); Error::Io })
    }
    fn close(&mut self, _: usize, direction: Direction) {
        if self.running(direction as usize) && let Err(why) = self.close_stream(direction) { self.ended(why); }
    }
    fn demand(&self) -> usize { self.engine.demand() }
    fn low(&self) -> usize { Engine::LOW }
    fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> { self.engine.write(pcm) }
    fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> { self.engine.peek(pcm) }
    fn consume(&mut self, _: usize, bytes: usize) { self.engine.consume(bytes); }
    fn stats(&self, _: usize, direction: Direction) -> StreamStats { self.engine.stats(direction) }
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
static mut ENGINE: Engine = Engine::new();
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
    let (queues, service, engine, heard) =
        unsafe { (&mut *(&raw mut QUEUES), &mut *(&raw mut SERVICE), &mut *(&raw mut ENGINE), &mut *(&raw mut HEARD)) };
    let device = Usb {
        controller, engine, index, port: port.port, major: port.major, max_slots, attached: None, port_changed: false,
        generation: 0, clock: 0, last,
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
            failed = s.device.engine.lost;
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
    if !s.device.place().wiped() { return Err("usb_audio_leftovers"); }
    heard.fill(0);
    serial::write_fmt(format_args!(
        "WOLFOS_USB_AUDIO_OK programs=2 first={FIRST} second={SECOND} recorded={} unplugged=1 replugged=1 again={AGAIN} feedback={} restarts={}/{} dropped={} failed={failed} purged=1\n",
        heard_bytes / FRAME, s.device.engine.feedbacks, s.device.engine.restarts[PLAY], s.device.engine.restarts[RECORD], s.device.engine.xruns[RECORD],
    ));
    Ok(())
}
