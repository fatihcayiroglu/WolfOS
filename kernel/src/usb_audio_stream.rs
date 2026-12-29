//! What a USB Audio Class device plays and records, whichever xHCI driver
//! serves it: the class proof (ADR-0426) or the desktop's host (ADR-0476).
//!
//! Isochronous transfers run ahead of the bus: about 32 ms of playback
//! packets are always queued, silence when nobody plays, and as many
//! capture buffers. An asynchronous sink's feedback sets how many frames a
//! packet carries. The driver gives its frames, its commands and endpoint 0
//! through `Driver` and hands every transfer event of the device over.

use core::sync::atomic::{Ordering, fence};

use wolfos_model::audio_mixer::{FIFO_BYTES, Fifo};
use wolfos_model::audio_service::{Direction, Error, StreamStats};
use wolfos_model::usb_audio::{self as usb, Clock, FRAME, Feature, Function, Pace, Request, Speed, Stream};

use crate::serial;
use crate::xhci_device::{self as device, DeviceError, Isoch, TransferRing};
use crate::xhci_layout::{self as layout, Capabilities, PAGE_BYTES, TRB_BYTES};
use crate::xhci_regs::Frames;

pub(crate) const PLAY: usize = Direction::Output as usize;
pub(crate) const RECORD: usize = Direction::Input as usize;
pub(crate) const FEEDBACK: usize = 2;
pub(crate) const LANES: usize = 3;
/// Pages of packets of each lane. With a ring each, that is all it needs.
pub(crate) const PACKET_PAGES: [usize; LANES] = [4, 4, 1];
pub(crate) const FRAMES: usize = LANES + PACKET_PAGES[PLAY] + PACKET_PAGES[RECORD] + PACKET_PAGES[FEEDBACK];

/// Which of a driver's frames are the lanes' rings, and the first of each
/// lane's packets.
#[derive(Clone, Copy)]
pub(crate) struct Roles {
    rings: usize,
    packets: [usize; LANES],
}

impl Roles {
    /// `FRAMES` frames from `first` on: rings, feedback, playback, capture.
    pub(crate) const fn from(first: usize) -> Self {
        let feedback = first + LANES;
        let play = feedback + PACKET_PAGES[FEEDBACK];
        Self { rings: first, packets: [play, play + PACKET_PAGES[PLAY], feedback] }
    }

    /// Whether only the device writes this frame.
    #[cfg(any(xhci_translated, protected_desktop))]
    pub(crate) const fn written(&self, role: usize) -> bool {
        let capture = self.packets[RECORD];
        role >= capture && role < capture + PACKET_PAGES[RECORD] || role == self.packets[FEEDBACK]
    }
}

/// Transfers queued ahead: 32 ms, or what fits a ring of one page.
const AHEAD_MS: usize = 32;
const MOST: usize = 248;
const RING_ENTRIES: u16 = (PAGE_BYTES / TRB_BYTES) as u16;
/// The TRBs of a lap: all but the Link TRB.
const LAP: u64 = RING_ENTRIES as u64 - 1;
/// About 85 ms of sound queued at most, as for the HDA device.
const TARGET: usize = 16 * 1024;
/// Failed transfers in a row that end a device that is still plugged in.
const FAILURES: u32 = 500;
const CC_RING_UNDERRUN: u8 = 14;
const CC_RING_OVERRUN: u8 = 15;
const CC_CONTEXT_STATE: u8 = 19;
/// Where Stop Endpoint found the endpoint (xHCI 4.6.9).
const CC_STOPPED: core::ops::RangeInclusive<u8> = 26..=28;

/// The frames the lanes are in, as the CPU and the controller find them.
#[derive(Clone, Copy)]
pub(crate) struct Place<'f, const N: usize> {
    pub(crate) frames: &'f Frames<N>,
    pub(crate) caps: Capabilities,
    pub(crate) roles: Roles,
}

impl<const N: usize> Place<'_, N> {
    fn dma(&self, role: usize) -> Result<u64, &'static str> {
        self.caps.reachable(self.frames.dma[role]).map_err(|error| error.reason())
    }
    fn ring(&self, lane: usize) -> usize { self.roles.rings + lane }
    fn roles(&self, lane: usize) -> impl Iterator<Item = usize> {
        let first = self.roles.packets[lane];
        core::iter::once(self.ring(lane)).chain(first..first + PACKET_PAGES[lane])
    }
    /// Whether nothing of what was played or recorded is left in memory.
    #[cfg(feature = "usb-audio-smoke")]
    pub(crate) fn wiped(&self) -> bool {
        (0..LANES).all(|lane| self.roles(lane).all(|role| self.frames.page(role).iter().all(|&byte| byte == 0)))
    }
}

/// One endpoint's transfers, numbered from 0: transfer n is TRB n mod LAP
/// and packet buffer n mod `window`.
struct Lane {
    endpoint: Isoch,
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
        let window = (PACKET_PAGES[lane] * PAGE_BYTES / stride.min(PAGE_BYTES)).min(ahead);
        if stride > PAGE_BYTES || window < (8 * per_ms).min(ahead) {
            return Err("usb_audio_packets_too_large");
        }
        let endpoint = Isoch {
            address: endpoint.address, max_packet: endpoint.max_packet, burst: endpoint.burst, interval: endpoint.interval,
        };
        Ok(Self {
            dci: device::endpoint_dci(endpoint.address).map_err(|error| error.reason())?,
            endpoint, ring: TransferRing::new(RING_ENTRIES), stride, window,
            events: if lane == PLAY { per_ms as u64 } else { 1 },
            submitted: 0, completed: 0, sounds: [0; MOST], failures: 0,
        })
    }

    fn outstanding(&self) -> usize { (self.submitted - self.completed) as usize }
    fn slot(&self, transfer: u64) -> usize { (transfer % self.window as u64) as usize }

    fn packet<const N: usize>(&self, place: Place<'_, N>, lane: usize, transfer: u64) -> &'static mut [u8] {
        let slot = self.slot(transfer);
        let each = PAGE_BYTES / self.stride;
        let at = slot % each * self.stride;
        &mut place.frames.page(place.roles.packets[lane] + slot / each)[at..at + self.stride]
    }

    /// Hand transfer `submitted`'s packet, already filled, to the ring.
    fn submit<const N: usize>(&mut self, place: Place<'_, N>, lane: usize, length: usize) -> Result<(), &'static str> {
        let reason = |error: DeviceError| error.reason();
        let slot = self.slot(self.submitted);
        let each = PAGE_BYTES / self.stride;
        let buffer = place.dma(place.roles.packets[lane] + slot / each)? + (slot % each * self.stride) as u64;
        let event = self.submitted % self.events == self.events - 1;
        let (at, link) = self.ring.next_wrapping().map_err(reason)?;
        let trb = device::isoch_trb(&self.endpoint, buffer, length as u16, event, self.ring.cycle).map_err(reason)?;
        place.frames.write_words(place.ring(lane), at, trb);
        if let Some((link_at, cycle)) = link {
            place.frames.write_trb(place.ring(lane), link_at, layout::link(place.dma(place.ring(lane))?, cycle).map_err(|error| error.reason())?);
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

/// What one device has queued. Too large for a kernel stack: keep it static.
pub(crate) struct Engine {
    /// The device that is ready to stream.
    pub(crate) device: Option<(Function, Speed)>,
    lanes: [Option<Lane>; LANES],
    play: Fifo,
    record: Fifo,
    pace: Pace,
    /// Sound bytes in packets not played yet; sound is being played.
    flying: usize,
    sounding: bool,
    /// By direction: sound ran out, or input was dropped; the CPU was away
    /// until a ring ran dry.
    pub(crate) xruns: [u32; 2],
    pub(crate) restarts: [u32; 2],
    /// Transfers the controller or device failed.
    pub(crate) lost: u32,
    pub(crate) feedbacks: u32,
}

impl Engine {
    pub(crate) const fn new() -> Self {
        Self {
            device: None, lanes: [const { None }; LANES], play: Fifo::EMPTY, record: Fifo::EMPTY, pace: Pace::new(1),
            flying: 0, sounding: false, xruns: [0; 2], restarts: [0; 2], lost: 0, feedbacks: 0,
        }
    }

    pub(crate) fn available(&self, direction: Direction) -> bool {
        self.device.is_some_and(|(function, _)| stream(&function, direction).is_some())
    }
    pub(crate) fn running(&self, lane: usize) -> bool { self.lanes[lane].is_some() }
    fn queued(&self) -> usize { self.play.len() + self.flying }

    /// The device is not to be streamed to any more; its memory may still
    /// be the controller's.
    pub(crate) fn forget(&mut self) {
        self.device = None;
        self.lanes = [const { None }; LANES];
    }

    /// The controller no longer uses this lane's memory.
    pub(crate) fn wipe<const N: usize>(&mut self, place: Place<'_, N>, lane: usize) {
        for role in place.roles(lane) { place.frames.page(role).fill(0); }
        fence(Ordering::SeqCst);
        match lane {
            PLAY => { self.play.wipe(); (self.flying, self.sounding) = (0, false); }
            RECORD => self.record.wipe(),
            _ => {}
        }
    }

    /// The highest endpoint in use without those of `drop`.
    pub(crate) fn last(&self, drop: u32) -> u8 {
        self.lanes.iter().flatten().map(|lane| lane.dci).filter(|dci| drop >> dci & 1 == 0).max().unwrap_or(device::EP0_DCI)
    }

    /// An event of the device's that is not endpoint 0's.
    pub(crate) fn take<const N: usize>(&mut self, place: Place<'_, N>, event: &device::TransferEvent) -> Result<(), &'static str> {
        // `refill` notices a dry ring, and `stop` wipes a stopped one.
        if matches!(event.code, CC_RING_UNDERRUN | CC_RING_OVERRUN) || CC_STOPPED.contains(&event.code) { return Ok(()); }
        match self.lanes.iter().position(|lane| lane.as_ref().is_some_and(|lane| lane.dci == event.endpoint)) {
            Some(lane) => self.transferred(place, lane, event),
            None => Ok(()), // finished while its endpoint was being stopped
        }
    }

    fn transferred<const N: usize>(&mut self, place: Place<'_, N>, at: usize, event: &device::TransferEvent) -> Result<(), &'static str> {
        let Some((function, speed)) = self.device else { return Ok(()) };
        let Some(lane) = &mut self.lanes[at] else { return Ok(()) };
        let done = lane.finish(place.frames.dma[place.ring(at)], event.trb)?;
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
        let packet = &lane.packet(place, at, done.end - 1)[..got];
        if at == FEEDBACK {
            if got != 0 && self.pace.feedback(packet, speed) { self.feedbacks += 1; }
            return Ok(());
        }
        let Some(stream) = function.capture else { return Ok(()) };
        for part in packet.chunks(64 * stream.frame_bytes()) {
            let mut pcm = [0u8; 64 * FRAME];
            let n = usb::decode(part, stream.channels, stream.subslot, &mut pcm);
            if !self.record.push(&pcm[..n]) {
                self.record.drop_oldest(FIFO_BYTES / 2);
                self.xruns[RECORD] += 1;
                self.record.push(&pcm[..n]);
            }
        }
        Ok(())
    }

    /// Give every open lane its packets back, playback's with sound, and
    /// `ring` its endpoint's doorbell.
    pub(crate) fn refill<const N: usize>(&mut self, place: Place<'_, N>, ring: impl Fn(u8)) -> Result<(), &'static str> {
        let Some((function, _)) = self.device else { return Ok(()) };
        for (at, lane) in self.lanes.iter_mut().enumerate() {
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
                    let Some(stream) = function.playback else { break };
                    let mut pcm = [0u8; 64 * FRAME];
                    let want = self.pace.next() * FRAME;
                    let have = self.play.peek(&mut pcm[..want]);
                    self.play.drop_oldest(have);
                    if have < want && self.sounding { self.xruns[PLAY] += 1; }
                    self.sounding = have == want;
                    lane.sounds[lane.slot(lane.submitted)] = have as u16;
                    self.flying += have;
                    length = usb::encode(&pcm[..want], stream.subslot, lane.packet(place, at, lane.submitted));
                }
                lane.submit(place, at, length)?;
            }
            ring(lane.dci);
        }
        Ok(())
    }

    /// Output bytes it should be given now to go on playing.
    pub(crate) fn demand(&self) -> usize { if self.running(PLAY) { TARGET.saturating_sub(self.queued()) } else { 0 } }
    /// A packet's sound is fixed when it is queued, a window ahead.
    pub(crate) const LOW: usize = (AHEAD_MS + 24) * 48 * FRAME;
    pub(crate) fn write(&mut self, pcm: &[u8]) -> Result<(), Error> {
        if !self.running(PLAY) { return Err(Error::NoDevice); }
        if self.queued() + pcm.len() <= TARGET && self.play.push(pcm) { Ok(()) } else { Err(Error::Again) }
    }
    pub(crate) fn peek(&self, pcm: &mut [u8]) -> Result<usize, Error> {
        if !self.running(RECORD) { return Err(Error::NoDevice); }
        match self.record.peek(pcm) { 0 => Err(Error::Again), n => Ok(n) }
    }
    pub(crate) fn consume(&mut self, bytes: usize) { self.record.drop_oldest(bytes); }
    pub(crate) fn stats(&self, direction: Direction) -> StreamStats {
        let queued = if direction == Direction::Output { self.queued() } else { self.record.len() };
        StreamStats { queued, xruns: self.xruns[direction as usize].wrapping_add(self.restarts[direction as usize]) }
    }
}

fn stream(function: &Function, direction: Direction) -> Option<Stream> {
    if direction == Direction::Output { function.playback } else { function.capture }
}

/// What the class needs of an xHCI driver, and the class's own sequences.
/// An error ends the device.
pub(crate) trait Driver<'f, const N: usize> {
    type Fault: From<&'static str>;
    fn place(&self) -> Place<'f, N>;
    fn engine(&mut self) -> &mut Engine;
    /// One request on endpoint 0 while the streams go on. `None` is one the
    /// device stalled; endpoint 0 is then running again.
    fn control(&mut self, request: Request) -> Result<Option<&'f [u8]>, Self::Fault>;
    /// Stop Endpoint: its completion code.
    fn stop_endpoint(&mut self, dci: u8) -> Result<u8, Self::Fault>;
    /// Configure Endpoint: drop and add these; `last` is then the highest.
    fn configure(&mut self, drop: u32, add: &[(Isoch, u64)], last: u8) -> Result<(), Self::Fault>;

    /// The configured device becomes ready to stream.
    #[inline(never)]
    fn set_up(&mut self, function: Function, speed: Speed) -> Result<(), Self::Fault> {
        for feature in [function.playback_feature, function.capture_feature].into_iter().flatten() {
            self.loudness(&function, feature)?;
        }
        self.engine().device = Some((function, speed));
        Ok(())
    }

    /// Unmute, and leave the volume to WolfAudio: the device's own is set to
    /// its largest. A device may refuse either.
    fn loudness(&mut self, function: &Function, feature: Feature) -> Result<(), Self::Fault> {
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

    /// The rate the stream runs at, if the device has one to tell.
    fn rate(&mut self, function: &Function, stream: &Stream) -> Result<Option<u32>, Self::Fault> {
        let Some(request) = usb::get_rate(function, stream) else { return Ok(None) };
        Ok(self.control(request)?.and_then(usb::rate))
    }

    #[inline(never)]
    fn open_stream(&mut self, direction: Direction) -> Result<(), Self::Fault> {
        let Some((function, _)) = self.engine().device else { return Err("usb_audio_detached".into()) };
        let output = direction == Direction::Output;
        let stream = stream(&function, direction).ok_or("usb_audio_direction_missing")?;
        // A clock entity is set before the stream that uses it exists; an
        // endpoint's rate only once the endpoint does.
        if matches!(stream.clock, Clock::Source { .. }) { self.set_rate(&function, &stream)?; }
        let main = Lane::new(direction as usize, stream.data, stream.per_ms)?;
        let feedback = match stream.feedback.filter(|_| output) {
            Some(endpoint) => Some(Lane::new(FEEDBACK, endpoint, 1)?),
            None => None,
        };
        let place = self.place();
        let engine = self.engine();
        engine.wipe(place, direction as usize);
        if output { engine.wipe(place, FEEDBACK); engine.pace = Pace::new(stream.per_ms); }
        let mut add = [(main.endpoint, place.dma(place.ring(direction as usize))?); 2];
        let mut added = 1;
        engine.lanes[direction as usize] = Some(main);
        if let Some(feedback) = feedback {
            add[1] = (feedback.endpoint, place.dma(place.ring(FEEDBACK))?);
            added = 2;
            engine.lanes[FEEDBACK] = Some(feedback);
        }
        let last = engine.last(0);
        let mut begin = || {
            self.configure(0, &add[..added], last)?;
            self.control(usb::set_interface(stream.interface, stream.alternate))?.ok_or("usb_audio_setting_refused")?;
            if stream.clock == Clock::Endpoint { self.set_rate(&function, &stream)?; }
            Ok(())
        };
        begin().or_else(|why| self.close_stream(direction).and(Err(why)))
    }

    fn set_rate(&mut self, function: &Function, stream: &Stream) -> Result<(), Self::Fault> {
        if self.rate(function, stream)? == Some(usb::RATE) { return Ok(()); }
        if let Some(request) = usb::set_rate(function, stream) {
            self.control(request)?.ok_or("usb_audio_rate_refused")?;
        }
        match self.rate(function, stream)? {
            Some(rate) if rate != usb::RATE => Err("usb_audio_rate_wrong".into()),
            None if matches!(stream.clock, Clock::Source { .. }) => Err("usb_audio_rate_unknown".into()),
            _ => Ok(()), // a UAC1 device need not answer
        }
    }

    /// Take the endpoints from the controller, then wipe: capture must not
    /// outlive its last reader.
    #[inline(never)]
    fn close_stream(&mut self, direction: Direction) -> Result<(), Self::Fault> {
        let Some((function, _)) = self.engine().device else { return Ok(()) };
        let output = direction == Direction::Output;
        let lanes: &[usize] = if output { &[PLAY, FEEDBACK] } else { &[RECORD] };
        let mut mask = 0u32;
        for &lane in lanes {
            let Some(dci) = self.engine().lanes[lane].as_ref().map(|lane| lane.dci) else { continue };
            mask |= 1 << dci;
            // Refused for an endpoint that never ran or was not added.
            let code = self.stop_endpoint(dci)?;
            if code != layout::CC_SUCCESS && code != CC_CONTEXT_STATE { return Err("stop_endpoint_failed".into()); }
        }
        let last = self.engine().last(mask);
        self.configure(mask, &[], last)?;
        if let Some(stream) = stream(&function, direction) {
            self.control(usb::set_interface(stream.interface, 0))?;
        }
        let place = self.place();
        for &lane in lanes {
            self.engine().lanes[lane] = None;
            self.engine().wipe(place, lane);
        }
        Ok(())
    }
}
