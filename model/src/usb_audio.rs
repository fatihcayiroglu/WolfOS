//! USB Audio Class 1.0 and 2.0: what a device's configuration offers, the
//! class requests that set it up, and the samples its packets carry.
//!
//! Pure functions only. A configuration is bytes from an untrusted device:
//! every length is checked, unknown descriptors are skipped, and a format
//! WolfAudio cannot carry exactly is not offered at all. References are to
//! the USB Audio 1.0 and 2.0 specifications ("UAC1", "UAC2"), their data
//! format documents, and USB 2.0 chapters 5 and 9.

pub const CLASS: u8 = 1;
const SUBCLASS_CONTROL: u8 = 1;
const SUBCLASS_STREAMING: u8 = 2;
const PROTOCOL_2: u8 = 0x20;
const PROTOCOL_3: u8 = 0x30;

const INTERFACE: u8 = 4;
const ENDPOINT: u8 = 5;
const CS_INTERFACE: u8 = 0x24;
const CS_ENDPOINT: u8 = 0x25;

const AC_HEADER: u8 = 1;
const AC_INPUT_TERMINAL: u8 = 2;
const AC_OUTPUT_TERMINAL: u8 = 3;
const AC_SELECTOR: u8 = 5;
const AC_FEATURE: u8 = 6;
const AC_CLOCK_SOURCE: u8 = 0x0a;
const AC_CLOCK_SELECTOR: u8 = 0x0b;
const AC_CLOCK_MULTIPLIER: u8 = 0x0c;
const AS_GENERAL: u8 = 1;
const AS_FORMAT: u8 = 2;

/// WolfAudio's one rate, and the bytes of its one frame (S16 stereo).
pub const RATE: u32 = 48_000;
pub const FRAME: usize = 4;
/// Units and terminals of one function, and hops between two of them.
const MAX_UNITS: usize = 32;

const SET_CUR: u8 = 1;
const RANGE: u8 = 2;
const GET_CUR_1: u8 = 0x81;
const GET_MAX_1: u8 = 0x83;
const SET_INTERFACE: u8 = 11;
const MUTE: u16 = 1;
const VOLUME: u16 = 2;
const SAMPLING_FREQUENCY: u16 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// A descriptor is cut short, or runs past the configuration.
    Malformed,
    /// No audio control interface.
    NotAudio,
    /// Another class version, such as 3.0.
    Version,
    /// Nothing in it plays or records what WolfAudio carries.
    NoFormat,
}

impl Error {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Malformed => "usb_audio_descriptor_malformed",
            Self::NotAudio => "usb_audio_no_control_interface",
            Self::Version => "usb_audio_class_version_unsupported",
            Self::NoFormat => "usb_audio_no_supported_format",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Version { V1, V2 }

/// The bus a device runs on: how long a service interval is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Speed { Full, High }

impl Speed {
    /// Service intervals of an isochronous endpoint in a millisecond, for
    /// intervals of up to one (USB 2.0 9.6.6).
    fn per_ms(self, interval: u8) -> Option<u8> {
        match (self, interval) {
            (Self::Full, 1) => Some(1),
            (Self::High, 1..=4) => Some(8 >> (interval - 1)),
            _ => None,
        }
    }
}

/// Who sets the pace of an isochronous data endpoint (USB 2.0 5.12.4.1).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sync { None, Asynchronous, Adaptive, Synchronous }

/// How a stream is told its sampling rate.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Clock {
    /// It has one rate, and it is ours.
    Fixed,
    /// UAC1: a control of the data endpoint.
    Endpoint,
    /// UAC2: a clock source entity; it can be set, or only read.
    Source { id: u8, settable: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Endpoint {
    pub address: u8,
    pub max_packet: u16,
    /// Additional transactions in a microframe.
    pub burst: u8,
    pub interval: u8,
}

impl Endpoint {
    pub fn payload(&self) -> usize { usize::from(self.max_packet) * (usize::from(self.burst) + 1) }
}

/// One alternate setting that carries 48 kHz PCM.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stream {
    pub interface: u8,
    pub alternate: u8,
    pub data: Endpoint,
    pub sync: Sync,
    /// The endpoint on which an asynchronous sink says how fast it plays.
    pub feedback: Option<Endpoint>,
    pub channels: u8,
    /// Bytes of one sample of one channel, and the bits used, high first.
    pub subslot: u8,
    pub bits: u8,
    pub clock: Clock,
    /// Service intervals in a millisecond.
    pub per_ms: u8,
    /// The terminal the interface is linked to.
    terminal: u8,
}

impl Stream {
    pub fn is_input(&self) -> bool { self.data.address & 0x80 != 0 }
    pub fn frame_bytes(&self) -> usize { usize::from(self.channels) * usize::from(self.subslot) }
}

/// A feature unit on a stream's way: channel 0 is the master channel, and
/// bit n of a mask is channel n's control.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Feature { pub unit: u8, pub mute: u32, pub volume: u32 }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Function {
    pub version: Version,
    pub control: u8,
    pub playback: Option<Stream>,
    pub capture: Option<Stream>,
    pub playback_feature: Option<Feature>,
    pub capture_feature: Option<Feature>,
}

#[derive(Clone, Copy)]
struct Unit { id: u8, kind: u8, source: u8, clock: u8, settable: bool, mute: u32, volume: u32 }

struct Units { list: [Option<Unit>; MAX_UNITS], count: usize }

impl Units {
    fn add(&mut self, unit: Unit) -> Result<(), Error> {
        *self.list.get_mut(self.count).ok_or(Error::Malformed)? = Some(unit);
        self.count += 1;
        Ok(())
    }
    fn find(&self, id: u8) -> Option<&Unit> { self.list.iter().flatten().find(|u| u.id == id) }

    /// The feature unit on the way back from `from` to `to` (or, without
    /// one, to any input terminal).
    fn feature(&self, from: u8, to: Option<u8>) -> Option<Feature> {
        let (mut at, mut found) = (from, None);
        for _ in 0..MAX_UNITS {
            let unit = self.find(at)?;
            if unit.kind == AC_FEATURE && found.is_none() {
                found = Some(Feature { unit: unit.id, mute: unit.mute, volume: unit.volume });
            }
            if unit.kind == AC_INPUT_TERMINAL {
                return found.filter(|_| to.is_none_or(|to| to == unit.id));
            }
            at = unit.source;
        }
        None
    }

    /// Follow a clock through selectors and multipliers to its source.
    fn clock(&self, from: u8) -> Option<Clock> {
        let mut at = from;
        for _ in 0..MAX_UNITS {
            let unit = self.find(at)?;
            match unit.kind {
                AC_CLOCK_SOURCE => return Some(Clock::Source { id: unit.id, settable: unit.settable }),
                AC_CLOCK_SELECTOR => at = unit.source,
                _ => return None, // a multiplier's output is not its source's rate
            }
        }
        None
    }
}

fn le16(bytes: &[u8], at: usize) -> Result<u16, Error> {
    Ok(u16::from_le_bytes([byte(bytes, at)?, byte(bytes, at + 1)?]))
}
fn le32(bytes: &[u8], at: usize) -> Result<u32, Error> {
    Ok(u32::from(le16(bytes, at)?) | u32::from(le16(bytes, at + 2)?) << 16)
}
fn le24(bytes: &[u8], at: usize) -> Result<u32, Error> {
    Ok(u32::from(le16(bytes, at)?) | u32::from(byte(bytes, at + 2)?) << 16)
}
fn byte(bytes: &[u8], at: usize) -> Result<u8, Error> { bytes.get(at).copied().ok_or(Error::Malformed) }

fn control_unit(d: &[u8], version: Version) -> Result<Option<Unit>, Error> {
    let kind = byte(d, 2)?;
    if kind == AC_HEADER { return Ok(None); }
    let v2 = version == Version::V2;
    let mut unit = Unit { id: byte(d, 3)?, kind, source: 0, clock: 0, settable: false, mute: 0, volume: 0 };
    match kind {
        AC_INPUT_TERMINAL => if v2 { unit.clock = byte(d, 7)?; },
        AC_OUTPUT_TERMINAL => {
            unit.source = byte(d, 7)?;
            if v2 { unit.clock = byte(d, 8)?; }
        }
        // Of a selector's inputs the first is followed.
        AC_SELECTOR => unit.source = if byte(d, 4)? == 0 { 0 } else { byte(d, 5)? },
        AC_FEATURE => {
            unit.source = byte(d, 4)?;
            // UAC1 4.3.2.5: bControlSize, then one map of that size for the
            // master and each channel; UAC2 4.7.2.8: four-byte maps of two
            // bits a control, 0b11 for one the host may set.
            let (size, first) = if v2 { (4, 5) } else { (usize::from(byte(d, 5)?), 6) };
            if size == 0 || d.len() < first + size + 1 { return Err(Error::Malformed); }
            for (channel, map) in d[first..d.len() - 1].chunks_exact(size).enumerate().take(32) {
                let (mute, volume) = if v2 { (map[0] & 3 == 3, map[0] >> 2 & 3 == 3) } else { (map[0] & 1 != 0, map[0] & 2 != 0) };
                unit.mute |= u32::from(mute) << channel;
                unit.volume |= u32::from(volume) << channel;
            }
        }
        AC_CLOCK_SOURCE if v2 => unit.settable = byte(d, 5)? & 3 == 3,
        AC_CLOCK_SELECTOR if v2 => unit.source = if byte(d, 4)? == 0 { 0 } else { byte(d, 5)? },
        AC_CLOCK_MULTIPLIER if v2 => {}
        // Mixer, processing and other units: the sound is not followed
        // through them.
        _ => {}
    }
    Ok(Some(unit))
}

/// What an alternate setting has said so far.
#[derive(Clone, Copy, Default)]
struct Setting {
    interface: u8,
    alternate: u8,
    terminal: u8,
    pcm: bool,
    channels: u8,
    subslot: u8,
    bits: u8,
    /// UAC1: 48 kHz is among the rates; there is a choice of them.
    rate: bool,
    choice: bool,
    rate_control: bool,
    data: Option<(Endpoint, u8)>,
    feedback: Option<Endpoint>,
}

impl Setting {
    fn general(&mut self, d: &[u8], version: Version) -> Result<(), Error> {
        self.terminal = byte(d, 3)?;
        match version {
            Version::V1 => self.pcm = le16(d, 5)? == 1,
            Version::V2 => {
                self.pcm = byte(d, 5)? == 1 && le32(d, 6)? & 1 != 0;
                self.channels = byte(d, 10)?;
            }
        }
        Ok(())
    }

    fn format(&mut self, d: &[u8], version: Version) -> Result<(), Error> {
        if byte(d, 3)? != 1 { self.pcm = false; return Ok(()); }
        if version == Version::V2 {
            (self.subslot, self.bits) = (byte(d, 4)?, byte(d, 5)?);
            self.rate = true; // its clock source is asked
            return Ok(());
        }
        (self.channels, self.subslot, self.bits) = (byte(d, 4)?, byte(d, 5)?, byte(d, 6)?);
        let rates = usize::from(byte(d, 7)?);
        if rates == 0 {
            self.rate = (le24(d, 8)?..=le24(d, 11)?).contains(&RATE);
            self.choice = true;
        }
        for i in 0..rates { self.rate |= le24(d, 8 + 3 * i)? == RATE; }
        self.choice |= rates > 1;
        Ok(())
    }

    fn endpoint(&mut self, d: &[u8]) -> Result<(), Error> {
        let attributes = byte(d, 3)?;
        let packet = le16(d, 4)?;
        let endpoint = Endpoint {
            address: byte(d, 2)?, max_packet: packet & 0x7ff, burst: (packet >> 11 & 3) as u8, interval: byte(d, 6)?,
        };
        if attributes & 3 != 1 || endpoint.address & 0xf == 0 || endpoint.max_packet == 0 || endpoint.burst == 3 {
            return Ok(());
        }
        // Usage: 0 is data, 1 explicit feedback, 2 data that is feedback for
        // another stream. UAC1 devices may leave a feedback endpoint's
        // usage 0: it is then the second endpoint and the opposite way.
        match (attributes >> 4 & 3, self.data) {
            (1, _) => self.feedback = Some(endpoint),
            (_, Some((data, _))) if (data.address ^ endpoint.address) & 0x80 != 0 => self.feedback = Some(endpoint),
            (_, None) => self.data = Some((endpoint, attributes >> 2 & 3)),
            _ => {}
        }
        Ok(())
    }

    fn stream(&self, version: Version, speed: Speed, units: &Units) -> Option<Stream> {
        let (data, sync) = self.data?;
        let input = data.address & 0x80 != 0;
        let sync = [Sync::None, Sync::Asynchronous, Sync::Adaptive, Sync::Synchronous][usize::from(sync)];
        let per_ms = speed.per_ms(data.interval)?;
        let channels = self.channels == 2 || (input && self.channels == 1);
        let sample = (2..=4).contains(&self.subslot) && self.bits >= 16 && self.bits <= 8 * self.subslot;
        if !self.pcm || !channels || !sample || !self.rate || (speed == Speed::Full && data.burst != 0) { return None; }
        let clock = match version {
            Version::V1 if self.choice && !self.rate_control => return None,
            Version::V1 if self.rate_control => Clock::Endpoint,
            Version::V1 => Clock::Fixed,
            Version::V2 => units.clock(units.find(self.terminal).filter(|u| u.clock != 0)?.clock)?,
        };
        let stream = Stream {
            interface: self.interface, alternate: self.alternate, data, sync,
            feedback: self.feedback.filter(|f| sync == Sync::Asynchronous && !input
                && f.address & 0x80 != 0 && f.burst == 0 && f.max_packet >= 3 && (1..=16).contains(&f.interval)),
            channels: self.channels, subslot: self.subslot, bits: self.bits, clock, per_ms, terminal: self.terminal,
        };
        // Room for a packet a frame longer than the nominal one.
        let frames = usize::from(48 / per_ms) + usize::from(sync == Sync::Asynchronous);
        (data.payload() >= frames * stream.frame_bytes()).then_some(stream)
    }
}

/// Stereo first, then the sample nearest to ours.
fn better(new: &Stream, old: &Option<Stream>) -> bool {
    let cost = |s: &Stream| (s.channels != 2, s.subslot);
    old.as_ref().is_none_or(|old| cost(new) < cost(old))
}

/// Read a whole configuration: the first audio function's control
/// interface and, among its streaming interfaces' alternate settings, the
/// best one each way that carries 48 kHz PCM.
pub fn parse(configuration: &[u8], speed: Speed) -> Result<Function, Error> {
    #[derive(Clone, Copy, PartialEq)]
    enum Within { Other, Control, Streaming }
    let each = |visit: &mut dyn FnMut(&[u8]) -> Result<(), Error>| {
        let mut rest = configuration;
        while !rest.is_empty() {
            let length = usize::from(rest[0]);
            if length < 2 || length > rest.len() { return Err(Error::Malformed); }
            visit(&rest[..length])?;
            rest = &rest[length..];
        }
        Ok(())
    };
    // The control interface first: streams refer to its units.
    let mut units = Units { list: [None; MAX_UNITS], count: 0 };
    let mut control = None;
    let mut within = Within::Other;
    each(&mut |d| {
        match d[1] {
            INTERFACE => {
                let (class, subclass, protocol) = (byte(d, 5)?, byte(d, 6)?, byte(d, 7)?);
                within = Within::Other;
                if class == CLASS && subclass == SUBCLASS_CONTROL && control.is_none() {
                    let version = match protocol {
                        PROTOCOL_2 => Version::V2,
                        PROTOCOL_3 => return Err(Error::Version),
                        // UAC1 gives it no meaning, and QEMU's device says 4.
                        _ => Version::V1,
                    };
                    control = Some((byte(d, 2)?, version));
                    within = Within::Control;
                }
            }
            CS_INTERFACE if within == Within::Control => {
                if let Some((_, version)) = control && let Some(unit) = control_unit(d, version)? { units.add(unit)?; }
            }
            _ => {}
        }
        Ok(())
    })?;
    let (control, version) = control.ok_or(Error::NotAudio)?;
    let (mut playback, mut capture) = (None, None);
    let mut setting = Setting::default();
    let mut within = Within::Other;
    let mut keep = |setting: &Setting| {
        if let Some(stream) = setting.stream(version, speed, &units) {
            let best = if stream.is_input() { &mut capture } else { &mut playback };
            if better(&stream, best) { *best = Some(stream); }
        }
    };
    each(&mut |d| {
        match d[1] {
            INTERFACE => {
                keep(&setting);
                setting = Setting { interface: byte(d, 2)?, alternate: byte(d, 3)?, ..Setting::default() };
                let same = (byte(d, 7)? == PROTOCOL_2) == (version == Version::V2);
                within = if same && (byte(d, 5)?, byte(d, 6)?) == (CLASS, SUBCLASS_STREAMING) {
                    Within::Streaming
                } else { Within::Other };
            }
            CS_INTERFACE if within == Within::Streaming => match byte(d, 2)? {
                AS_GENERAL => setting.general(d, version)?,
                AS_FORMAT => setting.format(d, version)?,
                _ => {}
            },
            ENDPOINT if within == Within::Streaming => setting.endpoint(d)?,
            CS_ENDPOINT if within == Within::Streaming && version == Version::V1 && byte(d, 2)? == AS_GENERAL => {
                setting.rate_control = byte(d, 3)? & 1 != 0;
            }
            _ => {}
        }
        Ok(())
    })?;
    keep(&setting);
    if playback.is_none() && capture.is_none() { return Err(Error::NoFormat); }
    // A played stream enters at the input terminal it is linked to and
    // leaves at some output terminal; a captured one leaves at its own.
    let playback_feature = playback.and_then(|p: Stream| {
        units.list.iter().flatten().filter(|u| u.kind == AC_OUTPUT_TERMINAL).find_map(|u| units.feature(u.id, Some(p.terminal)))
    });
    let capture_feature = capture.and_then(|c: Stream| units.feature(c.terminal, None));
    Ok(Function { version, control, playback, capture, playback_feature, capture_feature })
}

/// A control request; the data stage is `length` bytes, of which the first
/// four are here when the host sends them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    pub request_type: u8,
    pub request: u8,
    pub value: u16,
    pub index: u16,
    pub data: [u8; 4],
    pub length: u16,
}

pub fn set_interface(interface: u8, alternate: u8) -> Request {
    Request { request_type: 0x01, request: SET_INTERFACE, value: alternate.into(), index: interface.into(), data: [0; 4], length: 0 }
}

fn rate_target(function: &Function, stream: &Stream) -> Option<(u8, u16, u16)> {
    match stream.clock {
        Clock::Fixed => None,
        Clock::Endpoint => Some((0x02, stream.data.address.into(), 3)),
        Clock::Source { id, .. } => Some((0x01, u16::from(id) << 8 | u16::from(function.control), 4)),
    }
}

/// Set the stream's rate to 48 kHz, where the device lets the host.
pub fn set_rate(function: &Function, stream: &Stream) -> Option<Request> {
    if matches!(stream.clock, Clock::Source { settable: false, .. }) { return None; }
    let (recipient, index, length) = rate_target(function, stream)?;
    Some(Request { request_type: 0x20 | recipient, request: SET_CUR, value: SAMPLING_FREQUENCY << 8, index, data: RATE.to_le_bytes(), length })
}

/// Ask what rate the stream runs at; `rate` reads the answer.
pub fn get_rate(function: &Function, stream: &Stream) -> Option<Request> {
    let (recipient, index, length) = rate_target(function, stream)?;
    let request = if function.version == Version::V1 { GET_CUR_1 } else { SET_CUR };
    Some(Request { request_type: 0xa0 | recipient, request, value: SAMPLING_FREQUENCY << 8, index, data: [0; 4], length })
}

pub fn rate(answer: &[u8]) -> Option<u32> {
    match answer.len() { 3 => le24(answer, 0).ok(), 4 => le32(answer, 0).ok(), _ => None }
}

impl Function {
    fn feature_request(&self, unit: u8, control: u16, channel: u8) -> Request {
        Request { request_type: 0x21, request: SET_CUR, value: control << 8 | u16::from(channel),
            index: u16::from(unit) << 8 | u16::from(self.control), data: [0; 4], length: 0 }
    }
    pub fn unmute(&self, unit: u8, channel: u8) -> Request {
        Request { length: 1, ..self.feature_request(unit, MUTE, channel) }
    }
    /// Ask how loud a channel can be; `loudest` reads the answer.
    pub fn volume_range(&self, unit: u8, channel: u8) -> Request {
        let (request, length) = if self.version == Version::V1 { (GET_MAX_1, 2) } else { (RANGE, 8) };
        Request { request_type: 0xa1, request, length, ..self.feature_request(unit, VOLUME, channel) }
    }
    /// The largest setting in 1/256 dB; UAC2 answers with ranges of
    /// (lowest, highest, step), of which the first is read.
    pub fn loudest(&self, answer: &[u8]) -> Option<i16> {
        let at = match self.version {
            Version::V1 => 0,
            Version::V2 if le16(answer, 0).ok()? == 0 => return None,
            Version::V2 => 4,
        };
        le16(answer, at).ok().map(|v| v as i16)
    }
    pub fn set_volume(&self, unit: u8, channel: u8, volume: i16) -> Request {
        let [low, high] = volume.to_le_bytes();
        Request { data: [low, high, 0, 0], length: 2, ..self.feature_request(unit, VOLUME, channel) }
    }
}

/// How many frames each packet carries: 48 kHz spread over the service
/// intervals, or the pace an asynchronous sink asks for. Q16.16.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pace { nominal: u32, now: u32, part: u32 }

impl Pace {
    pub const fn new(per_ms: u8) -> Self {
        let nominal = (48 << 16) / if per_ms == 0 { 1 } else { per_ms as u32 };
        Self { nominal, now: nominal, part: 0 }
    }

    /// The frames of the next packet: at most one more than nominal.
    pub fn next(&mut self) -> usize {
        let sum = self.part + self.now;
        self.part = sum & 0xffff;
        (sum >> 16) as usize
    }

    /// Take a feedback packet: frames a (micro)frame, Q10.14 in three bytes
    /// at full speed and Q16.16 in four at high speed (USB 2.0 5.12.4.2). A
    /// value that is no speed near 48 kHz, as a device sends before it
    /// has measured one, is ignored.
    pub fn feedback(&mut self, packet: &[u8], speed: Speed) -> bool {
        let value = match (speed, packet.len()) {
            (Speed::Full, 3) => u64::from(le24(packet, 0).unwrap_or(0)) << 2,
            // Some full-speed devices send the high-speed format.
            (_, 4) => u64::from(le32(packet, 0).unwrap_or(0)),
            _ => return false,
        };
        let units = match speed { Speed::Full => 48u64 << 16, Speed::High => 6 << 16 };
        let now = value * u64::from(self.nominal) / units;
        // One frame a packet is all the room there is.
        if now.abs_diff(u64::from(self.nominal)) > u64::from((self.nominal / 8).min(1 << 16)) { return false; }
        self.now = now as u32;
        true
    }
    pub fn per_interval(&self) -> u32 { self.now }
}

/// S16 stereo to the stream's packed samples; both hold whole frames.
pub fn encode(pcm: &[u8], subslot: u8, packet: &mut [u8]) -> usize {
    let subslot = usize::from(subslot);
    let mut n = 0;
    for (sample, slot) in pcm.chunks_exact(2).zip(packet.chunks_exact_mut(subslot)) {
        slot.fill(0);
        slot[subslot - 2..].copy_from_slice(sample);
        n += subslot;
    }
    n
}

/// Packed samples to S16 stereo: the upper 16 bits, and one microphone on
/// both sides. Bytes that are no whole frame are dropped.
pub fn decode(packet: &[u8], channels: u8, subslot: u8, pcm: &mut [u8]) -> usize {
    let subslot = usize::from(subslot);
    let mut n = 0;
    for (frame, out) in packet.chunks_exact(usize::from(channels) * subslot).zip(pcm.chunks_exact_mut(FRAME)) {
        let (left, right) = (&frame[subslot - 2..subslot], &frame[frame.len() - 2..]);
        out[..2].copy_from_slice(left);
        out[2..].copy_from_slice(right);
        n += FRAME;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut v = vec![body.len() as u8 + 2, kind];
        v.extend(body);
        v
    }
    fn whole(parts: &[Vec<u8>]) -> Vec<u8> {
        let body = parts.concat();
        let total = (body.len() + 9) as u16;
        let mut v = d(2, &[total as u8, (total >> 8) as u8, 2, 1, 0, 0xc0, 50]);
        v.extend(body);
        v
    }
    fn interface(n: u8, alt: u8, endpoints: u8, sub: u8, protocol: u8) -> Vec<u8> { d(4, &[n, alt, endpoints, 1, sub, protocol, 0]) }

    /// As QEMU 8.2's usb-audio describes itself.
    fn qemu() -> Vec<Vec<u8>> {
        vec![
            interface(0, 0, 0, 1, 4),
            d(0x24, &[1, 0, 1, 43, 0, 1, 1]),
            d(0x24, &[2, 1, 1, 1, 0, 2, 3, 0, 0, 0]),
            d(0x24, &[6, 2, 1, 1, 1, 2, 2, 0]),
            d(0x24, &[3, 3, 1, 3, 0, 2, 0]),
            interface(1, 0, 0, 2, 0),
            interface(1, 1, 1, 2, 0),
            d(0x24, &[1, 1, 0, 1, 0]),
            d(0x24, &[2, 1, 2, 2, 16, 1, 0x80, 0xbb, 0]),
            d(5, &[1, 0x0d, 192, 0, 1, 0, 0]),
            d(0x25, &[1, 0, 0, 0, 0]),
        ]
    }

    /// A UAC2 headset: an asynchronous sink with feedback, 24 and 16 bits,
    /// and a one-channel microphone.
    fn headset() -> Vec<Vec<u8>> {
        vec![
            d(0x0b, &[0, 3, 1, 0, 0x20, 0]),
            interface(0, 0, 0, 1, 0x20),
            d(0x24, &[1, 0, 2, 4, 0, 0, 0]),
            d(0x24, &[0x0a, 9, 1, 3, 0, 0]),
            d(0x24, &[0x0b, 10, 1, 9, 0, 0]),
            d(0x24, &[2, 1, 1, 1, 0, 10, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
            d(0x24, &[6, 2, 1, 0xf, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            d(0x24, &[3, 3, 1, 3, 0, 2, 10, 0, 0, 0]),
            d(0x24, &[2, 4, 1, 2, 0, 9, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
            d(0x24, &[6, 5, 4, 0, 0, 0, 0, 0xc, 0, 0, 0, 0]),
            d(0x24, &[3, 6, 1, 1, 0, 5, 9, 0, 0, 0]),
            interface(1, 0, 0, 2, 0x20),
            interface(1, 1, 2, 2, 0x20),
            d(0x24, &[1, 1, 0, 1, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0]),
            d(0x24, &[2, 1, 4, 24]),
            d(5, &[1, 5, 56, 0, 1]),
            d(5, &[0x81, 0x11, 4, 0, 4]),
            interface(1, 2, 2, 2, 0x20),
            d(0x24, &[1, 1, 0, 1, 1, 0, 0, 0, 2, 0, 0, 0, 0, 0]),
            d(0x24, &[2, 1, 2, 16]),
            d(5, &[1, 5, 28, 0, 1]),
            d(0x25, &[1, 0, 0, 0, 0, 0]),
            d(5, &[0x81, 0x11, 4, 0, 4]),
            interface(2, 0, 0, 2, 0x20),
            interface(2, 1, 1, 2, 0x20),
            d(0x24, &[1, 6, 0, 1, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0]),
            d(0x24, &[2, 1, 3, 24]),
            d(5, &[0x82, 5, 21, 0, 1]),
        ]
    }

    #[test]
    fn the_qemu_device_plays_through_its_feature_unit() {
        let f = parse(&whole(&qemu()), Speed::Full).unwrap();
        let p = f.playback.unwrap();
        assert_eq!((f.version, f.control, f.capture), (Version::V1, 0, None));
        assert_eq!((p.interface, p.alternate, p.data.address, p.data.payload(), p.per_ms), (1, 1, 1, 192, 1));
        assert_eq!((p.sync, p.clock, p.frame_bytes(), p.feedback), (Sync::Synchronous, Clock::Fixed, 4, None));
        assert_eq!(f.playback_feature, Some(Feature { unit: 2, mute: 1, volume: 0b110 }));
        assert_eq!(set_rate(&f, &p), None);
        assert_eq!(f.unmute(2, 0), Request { request_type: 0x21, request: 1, value: 0x100, index: 0x200, data: [0; 4], length: 1 });
        assert_eq!(f.volume_range(2, 1), Request { request_type: 0xa1, request: 0x83, value: 0x201, index: 0x200, data: [0; 4], length: 2 });
        assert_eq!(f.loudest(&[0, 8]), Some(0x800));
        assert_eq!(f.set_volume(2, 1, -2).data, [0xfe, 0xff, 0, 0]);
    }

    #[test]
    fn a_version_two_headset_offers_both_ways() {
        let f = parse(&whole(&headset()), Speed::High).unwrap();
        let (p, c) = (f.playback.unwrap(), f.capture.unwrap());
        // 16 bits is chosen over 24: it is exactly what WolfAudio has.
        assert_eq!((p.alternate, p.subslot, p.per_ms, p.sync), (2, 2, 8, Sync::Asynchronous));
        assert_eq!(p.feedback, Some(Endpoint { address: 0x81, max_packet: 4, burst: 0, interval: 4 }));
        assert_eq!((c.interface, c.channels, c.subslot, c.data.address, c.is_input()), (2, 1, 3, 0x82, true));
        assert_eq!((p.clock, c.clock), (Clock::Source { id: 9, settable: true }, Clock::Source { id: 9, settable: true }));
        assert_eq!(f.playback_feature, Some(Feature { unit: 2, mute: 1, volume: 1 }));
        assert_eq!(f.capture_feature, Some(Feature { unit: 5, mute: 0, volume: 2 }));
        assert_eq!(set_rate(&f, &p), Some(Request { request_type: 0x21, request: 1, value: 0x100, index: 0x900, data: [0x80, 0xbb, 0, 0], length: 4 }));
        assert_eq!(get_rate(&f, &p).map(|r| (r.request_type, r.request, r.length)), Some((0xa1, 1, 4)));
        assert_eq!(rate(&[0x80, 0xbb, 0, 0]), Some(RATE));
        assert_eq!(f.loudest(&[1, 0, 0, 0x81, 0, 6, 1, 0]), Some(0x600));
        assert_eq!(f.loudest(&[0, 0, 0, 0x81, 0, 6, 1, 0]), None);
        // The same descriptors on a full-speed bus: a packet a millisecond
        // would have to hold 48 frames, and these do not.
        assert_eq!(parse(&whole(&headset()), Speed::Full), Err(Error::NoFormat));
    }

    #[test]
    fn a_clock_that_only_reads_is_not_set() {
        let mut parts = headset();
        parts[3] = d(0x24, &[0x0a, 9, 1, 1, 0, 0]);
        let f = parse(&whole(&parts), Speed::High).unwrap();
        assert_eq!(set_rate(&f, &f.playback.unwrap()), None);
        assert!(get_rate(&f, &f.playback.unwrap()).is_some());
        // A clock selector that names itself ends the search.
        parts[4] = d(0x24, &[0x0b, 10, 1, 10, 0, 0]);
        let f = parse(&whole(&parts), Speed::High).unwrap();
        assert_eq!((f.playback, f.capture.is_some()), (None, true));
    }

    #[test]
    fn a_rate_or_format_we_lack_is_not_offered() {
        let with = |at: usize, part: Vec<u8>| { let mut q = qemu(); q[at] = part; parse(&whole(&q), Speed::Full) };
        let format = |body: &[u8]| with(8, d(0x24, body));
        assert_eq!(format(&[2, 1, 2, 2, 16, 1, 0x44, 0xac, 0]), Err(Error::NoFormat)); // 44.1 kHz only
        assert_eq!(format(&[2, 1, 1, 2, 16, 1, 0x80, 0xbb, 0]), Err(Error::NoFormat)); // mono speaker
        assert_eq!(format(&[2, 1, 2, 1, 8, 1, 0x80, 0xbb, 0]), Err(Error::NoFormat));
        assert_eq!(format(&[2, 1, 2, 3, 24, 1, 0x80, 0xbb, 0]), Err(Error::NoFormat)); // 288 bytes in 192
        assert_eq!(format(&[2, 2, 2, 2, 16, 1, 0x80, 0xbb, 0]), Err(Error::NoFormat));
        assert_eq!(with(7, d(0x24, &[1, 1, 0, 3, 0])), Err(Error::NoFormat)); // IEEE float
        assert_eq!(with(9, d(5, &[1, 0x0d, 192, 0, 2, 0, 0])), Err(Error::NoFormat));
        assert_eq!(with(9, d(5, &[1, 2, 192, 0, 1, 0, 0])), Err(Error::NoFormat)); // bulk
        // A choice of rates needs a way to choose.
        let choice = [2, 1, 2, 2, 16, 2, 0x44, 0xac, 0, 0x80, 0xbb, 0];
        assert_eq!(format(&choice), Err(Error::NoFormat));
        let mut q = qemu();
        q[8] = d(0x24, &choice);
        q[10] = d(0x25, &[1, 1, 0, 0, 0]);
        let f = parse(&whole(&q), Speed::Full).unwrap();
        assert_eq!(set_rate(&f, &f.playback.unwrap()), Some(Request {
            request_type: 0x22, request: 1, value: 0x100, index: 1, data: [0x80, 0xbb, 0, 0], length: 3 }));
        q[8] = d(0x24, &[2, 1, 2, 2, 16, 0, 0x40, 0x1f, 0, 0x80, 0xbb, 0]); // 8-48 kHz
        assert!(parse(&whole(&q), Speed::Full).is_ok());
    }

    #[test]
    fn broken_descriptors_are_refused_without_a_panic() {
        assert_eq!(parse(&whole(&[]), Speed::Full), Err(Error::NotAudio));
        assert_eq!(parse(&whole(&[interface(0, 0, 0, 1, 0x30)]), Speed::High), Err(Error::Version));
        let mut looped = qemu();
        looped[3] = d(0x24, &[6, 2, 2, 1, 1, 2, 2, 0]);
        assert_eq!(parse(&whole(&looped), Speed::Full).unwrap().playback_feature, None);
        for (config, speed) in [(whole(&qemu()), Speed::Full), (whole(&headset()), Speed::High)] {
            for cut in 0..config.len() { let _ = parse(&config[..cut], speed); }
            for at in 0..config.len() {
                for value in 0..=255 {
                    let mut c = config.clone();
                    c[at] = value;
                    if let Ok(f) = parse(&c, speed) {
                        for s in [f.playback, f.capture].into_iter().flatten() {
                            assert!(s.data.payload() >= s.frame_bytes() * 48 / usize::from(s.per_ms));
                        }
                    }
                }
            }
        }
        let full = vec![d(0x24, &[2, 1, 1, 1, 0, 2, 3, 0, 0, 0]); MAX_UNITS + 1];
        assert_eq!(parse(&whole(&[vec![interface(0, 0, 0, 1, 0)], full].concat()), Speed::Full), Err(Error::Malformed));
    }

    #[test]
    fn packets_follow_the_clock() {
        for per_ms in [1u8, 2, 4, 8] {
            let mut pace = Pace::new(per_ms);
            assert_eq!((0..1000 * usize::from(per_ms)).map(|_| pace.next()).sum::<usize>(), 48_000);
        }
        // 48.5 frames a millisecond, in either format, and at each interval.
        let mut pace = Pace::new(1);
        assert!(pace.feedback(&(48u32 << 14 | 1 << 13).to_le_bytes()[..3], Speed::Full));
        assert_eq!((0..1000).map(|_| pace.next()).sum::<usize>(), 48_500);
        for per_ms in [1u8, 8] {
            let mut pace = Pace::new(per_ms);
            assert!(pace.feedback(&(6u32 << 16 | 1 << 12).to_le_bytes(), Speed::High));
            let sent: Vec<usize> = (0..1000 * usize::from(per_ms)).map(|_| pace.next()).collect();
            assert_eq!(sent.iter().sum::<usize>(), 48_500);
            assert!(sent.iter().all(|&n| n <= 48 / usize::from(per_ms) + 1));
        }
        let before = pace;
        for bad in [&[0, 0, 0][..], &[0xff; 3], &[], &[1, 2], &[0; 4]] { assert!(!pace.feedback(bad, Speed::Full)); }
        assert_eq!(pace, before);
    }

    #[test]
    fn samples_keep_their_value_in_every_slot_size() {
        let pcm: Vec<u8> = [1i16, -2, i16::MAX, i16::MIN].iter().flat_map(|v| v.to_le_bytes()).collect();
        for subslot in 2..=4u8 {
            let mut packet = [0xaa; 64];
            let n = encode(&pcm, subslot, &mut packet);
            assert_eq!(n, 4 * usize::from(subslot));
            let mut back = [0u8; 16];
            assert_eq!(decode(&packet[..n], 2, subslot, &mut back), 8);
            assert_eq!(back[..8], pcm);
        }
        assert_eq!(encode(&pcm[..4], 4, &mut [0; 8]), 8);
        let mut out = [0u8; 8];
        assert_eq!(decode(&[9, 1, 2, 9, 3, 4, 9], 1, 3, &mut out), 8);
        assert_eq!(out, [1, 2, 1, 2, 3, 4, 3, 4]);
    }
}
